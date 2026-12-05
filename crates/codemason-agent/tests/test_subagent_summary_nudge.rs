//! Regression test for sub-agent premature-termination (the "narration
//! without findings" truncation pattern).
//!
//! When a sub-agent that was actively calling tools produces a SHORT text-only
//! response (narration like "Now let me check ...") without a tool call, the
//! agent loop used to treat that as the final answer - silently accepting a
//! fragment as the deliverable. The fix injects a one-shot "summary nudge"
//! that asks the model to produce its complete findings report, then
//! continues the loop. The next text-only response (the actual findings)
//! terminates the loop normally.
//!
//! This test uses a mock LLM client that returns different responses based
//! on the call number:
//! - Call 1: a `think` tool call + `Finish(ToolUse)` - step 1 does tool work
//! - Call 2: a short text-only narration + `Finish(Stop)` - triggers the nudge
//! - Call 3: a long text findings report + `Finish(Stop)` - the deliverable

use std::collections::HashMap;
use std::pin::Pin;
use std::sync::Arc;
use std::sync::Mutex;
use std::sync::atomic::AtomicBool;
use std::sync::atomic::AtomicUsize;
use std::sync::atomic::Ordering;

use anyhow::Result;
use codemason_agent::agent::{AgentInfo, AgentMode, ModelRef};
use codemason_agent::event::EventBus;
use codemason_agent::llm::{ChatRequest, LlmClient, LlmFinishReason, StreamEvent};
use codemason_agent::permission::PermissionChecker;
use codemason_agent::provider::{ModelInfo, Provider, ProviderRegistry};
use codemason_agent::session::{SessionManager, processor::SessionProcessor};
use codemason_agent::storage::Storage;
use codemason_agent::tool;
use codemason_config::{Capabilities, Cost};
use codemason_types::{ThinkingConfig, ThinkingLevel};
use futures::stream;

/// Mock client that returns different event sequences based on the call
/// number, simulating the premature-termination pattern.
struct NarrationMockClient {
    call_count: Arc<AtomicUsize>,
    captured_requests: Arc<Mutex<Vec<ChatRequest>>>,
}

#[async_trait::async_trait]
impl LlmClient for NarrationMockClient {
    async fn chat(
        &self,
        request: ChatRequest,
    ) -> Result<Pin<Box<dyn futures::Stream<Item = StreamEvent> + Send>>> {
        self.captured_requests
            .lock()
            .expect("captured requests lock")
            .push(request);
        let call = self.call_count.fetch_add(1, Ordering::Relaxed);
        let events = match call {
            // Call 0: a `think` tool call - step 1 does real tool work.
            0 => vec![
                StreamEvent::ToolCallStart {
                    id: "toolu_narr_001".to_string(),
                    name: "think".to_string(),
                },
                StreamEvent::ToolCallDelta {
                    id: "toolu_narr_001".to_string(),
                    args_json: r#"{"thought":"analyzing codebase"}"#.to_string(),
                },
                StreamEvent::ToolCallEnd {
                    id: "toolu_narr_001".to_string(),
                },
                StreamEvent::Finish {
                    reason: LlmFinishReason::ToolUse,
                },
            ],
            // Call 1: short text-only narration - triggers the summary nudge.
            1 => vec![
                StreamEvent::TextDelta {
                    text: "Now let me check the remaining spots: next_task_id \
                           usage and member lookup patterns."
                        .to_string(),
                },
                StreamEvent::Finish {
                    reason: LlmFinishReason::Stop,
                },
            ],
            // Call 2 (after nudge): the actual findings report - the deliverable.
            _ => vec![
                StreamEvent::TextDelta {
                    text: "## Findings\n\n### H1. Blocking I/O on async path\n\
                           File: src/foo.rs:42\nIssue: std::fs call in async fn\n\
                           Fix: use spawn_blocking\n\n### H2. Unnecessary clone\n\
                           File: src/bar.rs:88\nIssue: clones Vec every iteration\n\
                           Fix: borrow instead"
                        .to_string(),
                },
                StreamEvent::Finish {
                    reason: LlmFinishReason::Stop,
                },
            ],
        };
        Ok(Box::pin(stream::iter(events)))
    }
}

#[derive(Clone)]
struct NarrationMockProvider {
    call_count: Arc<AtomicUsize>,
    captured_requests: Arc<Mutex<Vec<ChatRequest>>>,
}

#[async_trait::async_trait]
impl Provider for NarrationMockProvider {
    fn id(&self) -> &'static str {
        "ollama"
    }

    fn name(&self) -> &'static str {
        "Narration Mock"
    }

    fn default_models(&self) -> Vec<ModelInfo> {
        vec![ModelInfo {
            id: "qwen3:latest".to_string(),
            provider_id: "ollama".to_string(),
            name: "Qwen3".to_string(),
            cost: Cost {
                input: 0.0,
                output: 0.0,
            },
            capabilities: Capabilities {
                reasoning: true,
                streaming: true,
                vision: false,
                tool_use: true,
                thinking_levels: vec![ThinkingLevel::Auto, ThinkingLevel::Off],
            },
            context_window: 128_000,
            max_output: Some(8_192),
            request_multiplier: None,
            thinking_config: Some(ThinkingConfig::new(ThinkingLevel::Auto)),
        }]
    }

    fn as_any_static(&self) -> &(dyn std::any::Any + 'static) {
        self
    }

    async fn create_client(
        &self,
        _api_key: &str,
        _base_url: Option<&str>,
        _options: &HashMap<String, serde_json::Value>,
    ) -> Result<Box<dyn LlmClient>> {
        Ok(Box::new(NarrationMockClient {
            call_count: Arc::clone(&self.call_count),
            captured_requests: Arc::clone(&self.captured_requests),
        }))
    }
}

/// Build a SessionProcessor wired with the narration mock provider.
fn make_processor(
    event_bus: Arc<EventBus>,
) -> (
    SessionProcessor,
    std::path::PathBuf,
    Arc<AtomicUsize>,
    Arc<Mutex<Vec<ChatRequest>>>,
) {
    let call_count = Arc::new(AtomicUsize::new(0));
    let captured_requests = Arc::new(Mutex::new(Vec::new()));
    let storage = Arc::new(Storage::open_in_memory().expect("in-memory storage"));
    let session_manager = Arc::new(SessionManager::new(storage.clone(), event_bus.clone()));
    let mut provider_registry = ProviderRegistry::new();
    provider_registry.register(Box::new(NarrationMockProvider {
        call_count: Arc::clone(&call_count),
        captured_requests: Arc::clone(&captured_requests),
    }));

    let processor = SessionProcessor {
        session_manager,
        provider_registry: Arc::new(provider_registry),
        tool_registry: Arc::new(tool::create_default_registry()),
        permission_checker: Arc::new(parking_lot::RwLock::new(PermissionChecker::new(vec![]))),
        event_bus,
        agent_manager: std::sync::OnceLock::new(),
        team_managers: Default::default(),
        mcp_client: std::sync::OnceLock::new(),
        connector_session: tokio::sync::RwLock::new(None),
        connector_statuses: tokio::sync::RwLock::new(None),
        code_index: std::sync::OnceLock::new(),
        project_code_indexes: Default::default(),
        project_tool_registries: Default::default(),
        active_spec: tokio::sync::RwLock::new(None),
        spec_manager: std::sync::OnceLock::new(),
        cached_tool_definitions: parking_lot::RwLock::new(None),
        cached_tool_names: parking_lot::RwLock::new(None),
        cached_tool_definition_bytes: parking_lot::RwLock::new(None),
        llm_client_cache: parking_lot::RwLock::new(std::collections::HashMap::new()),
        cached_config: parking_lot::Mutex::new(None),
        team_context_cache: Arc::new(parking_lot::RwLock::new(HashMap::new())),
        tool_repeat_guard: std::sync::Arc::new(parking_lot::Mutex::new(
            std::collections::HashMap::new(),
        )),
        extraction_engine: std::sync::OnceLock::new(),
        stream_config: codemason_agent::StreamConfig::default(),
        // Auto-approve so the `think` tool call in step 1 executes without a
        // permission prompt (which would hang in a test with no TUI).
        auto_approve: true,
        system_prompt_cache: parking_lot::RwLock::new(None),
        skill_body_cache: Arc::new(std::sync::RwLock::new(HashMap::new())),
        read_timestamps: Arc::new(std::sync::RwLock::new(HashMap::new())),
        telemetry: Arc::new(codemason_agent::telemetry::TelemetrySubsystem::disabled()),
        bg_service: std::sync::OnceLock::new(),
        activity_log: std::sync::OnceLock::new(),
        activity_log_tx: tokio::sync::Mutex::new(None),
        skill_registry_cache: parking_lot::Mutex::new(None),
        active_loops: tokio::sync::RwLock::new(std::collections::HashMap::new()),
        active_loop_specs: tokio::sync::RwLock::new(std::collections::HashMap::new()),
        loop_telemetry_recorded: std::sync::atomic::AtomicBool::new(false),
        active_loop_interrupts: parking_lot::RwLock::new(std::collections::HashMap::new()),
        active_loop_captures: tokio::sync::RwLock::new(std::collections::HashMap::new()),
        last_message_end_reason: std::sync::RwLock::new(std::collections::HashMap::new()),
        pending_verdicts: codemason_agent::session::pending::PendingVerdicts::new(),
    };

    let tmp = crate::test_temp_dir().expect("tempdir");
    (
        processor,
        tmp.path().to_path_buf(),
        call_count,
        captured_requests,
    )
}

/// Sub-agent that produces narration without findings should be nudged to
/// produce its report. The final output must contain the findings, not just
/// the narration fragment.
#[tokio::test]
async fn test_subagent_narration_nudge_produces_findings() {
    let _loop_telemetry = crate::loop_telemetry_shared();
    let event_bus = Arc::new(EventBus::new(64));
    let (processor, working_dir, call_count, _captured) = make_processor(event_bus.clone());
    let session_manager = processor.session_manager.clone();
    let session = session_manager
        .create_session(working_dir)
        .expect("session should be created");

    let mut agent = AgentInfo::new("explore", "Exploration agent");
    agent.mode = AgentMode::Subagent;
    agent.model = Some(ModelRef {
        provider_id: "ollama".to_string(),
        model_id: "qwen3:latest".to_string(),
    });

    let reply = processor
        .process_message(
            &session.id,
            "Review the code for optimization opportunities.",
            &agent,
            Arc::new(AtomicBool::new(false)),
        )
        .await
        .expect("process_message should succeed");

    let output = reply.text_content();

    // The model was called 3 times: tool call -> narration -> findings.
    assert_eq!(
        call_count.load(Ordering::Relaxed),
        3,
        "expected 3 LLM calls (tool call, narration, findings), got {}: \
         output was: {output}",
        call_count.load(Ordering::Relaxed)
    );

    // The findings report must be present in the final output.
    assert!(
        output.contains("## Findings"),
        "final output should contain the findings report, got: {output}"
    );
    assert!(
        output.contains("H1. Blocking I/O"),
        "final output should contain finding H1, got: {output}"
    );

    // The narration is deliberately removed from the final saved message so
    // the deliverable contains only the actual findings report.
    assert!(
        !output.contains("Now let me check"),
        "final output should NOT contain the premature narration fragment, got: {output}"
    );
}

/// A primary (non-subagent) agent whose short text-only response after tool
/// work announces its next step ("Now let me check ...") has stalled mid-task.
/// It must not receive the sub-agent findings nudge, but the stall guard must
/// feed it the continue nudge so the turn keeps going instead of ending.
#[tokio::test]
async fn test_primary_agent_announced_step_gets_stall_nudge() {
    let _loop_telemetry = crate::loop_telemetry_shared();
    // Large enough that no notice is dropped by broadcast lag.
    let event_bus = Arc::new(EventBus::new(4096));
    let mut events = event_bus.subscribe();
    let (processor, working_dir, call_count, captured) = make_processor(event_bus.clone());
    let session_manager = processor.session_manager.clone();
    let session = session_manager
        .create_session(working_dir)
        .expect("session should be created");

    let mut agent = AgentInfo::new("general", "General");
    agent.mode = AgentMode::Primary;
    agent.model = Some(ModelRef {
        provider_id: "ollama".to_string(),
        model_id: "qwen3:latest".to_string(),
    });

    let reply = processor
        .process_message(
            &session.id,
            "Review the code for optimization opportunities.",
            &agent,
            Arc::new(AtomicBool::new(false)),
        )
        .await
        .expect("process_message should succeed");

    let output = reply.text_content();

    // tool call -> stalled narration -> continued work.
    assert_eq!(
        call_count.load(Ordering::Relaxed),
        3,
        "stalled primary agent should be continued; expected 3 LLM calls, got {}: \
         output was: {output}",
        call_count.load(Ordering::Relaxed)
    );

    // The primary agent's narration stays visible to the user, followed by
    // the work it continued with.
    assert!(
        output.contains("Now let me check"),
        "output should keep the narration, got: {output}"
    );
    assert!(
        output.contains("## Findings"),
        "output should contain the continued work, got: {output}"
    );

    // The continue request carried the stall nudge, not the sub-agent nudge.
    let requests = captured.lock().expect("captured requests lock");
    let last = format!("{:?}", requests[2].messages.last());
    assert!(
        last.contains("ended without a tool call"),
        "third request should end with the stall nudge, got: {last}"
    );
    drop(requests);

    // The stalled step shows its diagnostic in the transcript; the final
    // findings reply is a normal finish after tool work and shows none.
    let mut stall_notices = Vec::new();
    while let Ok(event) = events.try_recv() {
        if let codemason_agent::event::Event::AgentNotice { message, .. } = event
            && message.starts_with("Stall detected.")
        {
            stall_notices.push(message);
        }
    }
    assert_eq!(
        stall_notices.len(),
        1,
        "expected exactly one stall notice, got: {stall_notices:?}"
    );
    assert!(
        stall_notices[0].contains("finish=stop"),
        "got: {}",
        stall_notices[0]
    );
}

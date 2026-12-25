//! Deep-path integration coverage for `SessionProcessor::process_message` /
//! `process_user_message` and the extracted loop steps in
//! `session::loop_steps` (coverage campaign: `processor.rs` + `loop_steps.rs`).
//!
//! This file copies the scripted-provider harness pattern from
//! `test_loop_steps_harness.rs` / `test_processor_more_paths.rs` (an external
//! `tests/` crate cannot call the `pub(crate)` loop-step methods, so every path
//! is driven through the public `process_message` / `process_user_message` /
//! `announce_instruction_files` entry points) and targets branches the existing suites
//! (`test_processor_loop_paths.rs`, `test_processor_more_paths.rs`,
//! `test_loop_*`) do not reach:
//!
//! - the `max_steps <= 1` empty tool surface and the `step > max_steps`
//!   "Reached maximum steps" guard;
//! - `prepare_client` provider-not-found inside an active loop;
//! - `announce_instruction_files` with no instruction files;
//! - a blocking `on_session_end` Stop hook feeding guidance back to the model,
//!   bounded by `MAX_STOP_CONTINUATIONS`;
//! - automatic `in_progress` -> `completed` spec task completion after a write
//!   inside the active spec's own directory;
//! - a silent end-of-stream recorded as `Truncation` with the interactive
//!   "response may be incomplete" notice;
//! - emergency overflow compaction triggered by a pre-stream `chat()` error
//!   (the sibling of the already-covered mid-stream overflow path).

#![allow(unsafe_code)]

#[path = "support/processor_fixture.rs"]
mod processor_fixture;

use std::collections::HashMap;
use std::pin::Pin;
use std::sync::Arc;
use std::sync::Mutex;
use std::sync::atomic::{AtomicBool, AtomicU32, Ordering};

use anyhow::Result;
use codemason_agent::agent::{AgentInfo, ModelRef};
use codemason_agent::event::{Event, EventBus, FinishReason};
use codemason_agent::llm::{ChatRequest, LlmClient, StreamEvent};
use codemason_agent::message::{Message, MessagePart, Role};
use codemason_agent::permission::PermissionChecker;
use codemason_agent::provider::{ModelInfo, Provider, ProviderRegistry};
use codemason_agent::session::SessionManager;
use codemason_agent::session::loop_state::LoopSpec;
use codemason_agent::session::processor::SessionProcessor;
use codemason_agent::storage::Storage;
use codemason_agent::tool;
use codemason_config::{Capabilities, Config as CodemasonConfig, Cost, StreamConfig};
use futures::stream;

const MODEL_ID: &str = "qwen3:latest";
const PROVIDER_ID: &str = "ollama";

// ---------------------------------------------------------------------------
// Scripted provider / client
// ---------------------------------------------------------------------------

#[derive(Clone, Debug)]
enum ScriptedReply {
    /// Text-only response ending with `Finish { Stop }`.
    Text(String),
    /// One named tool call followed by `Finish { ToolUse }`.
    ToolCall { name: String, args: String },
    /// A single provider-level failure (the `chat()` call returns `Err`).
    Error(String),
    /// An arbitrary scripted event sequence.
    Events(Vec<StreamEvent>),
}

#[derive(Clone)]
struct ScriptedProvider {
    replies: Arc<Mutex<Vec<ScriptedReply>>>,
    call_count: Arc<AtomicU32>,
    captured: Arc<Mutex<Vec<ChatRequest>>>,
    context_window: usize,
}

struct ScriptedClient {
    replies: Arc<Mutex<Vec<ScriptedReply>>>,
    call_count: Arc<AtomicU32>,
    captured: Arc<Mutex<Vec<ChatRequest>>>,
}

fn tool_call_events(id: &str, name: &str, args: &str) -> [StreamEvent; 3] {
    [
        StreamEvent::ToolCallStart {
            id: id.to_string(),
            name: name.to_string(),
        },
        StreamEvent::ToolCallDelta {
            id: id.to_string(),
            args_json: args.to_string(),
        },
        StreamEvent::ToolCallEnd { id: id.to_string() },
    ]
}

#[async_trait::async_trait]
impl LlmClient for ScriptedClient {
    async fn chat(
        &self,
        request: ChatRequest,
    ) -> Result<Pin<Box<dyn futures::Stream<Item = StreamEvent> + Send>>> {
        self.captured
            .lock()
            .expect("captured requests lock")
            .push(request);
        self.call_count.fetch_add(1, Ordering::SeqCst);

        // Strict in-order consumption; the last entry repeats once exhausted.
        let reply = {
            let mut replies = self.replies.lock().expect("replies lock");
            if replies.len() > 1 {
                replies.remove(0)
            } else {
                replies
                    .last()
                    .cloned()
                    .unwrap_or(ScriptedReply::Text("done".to_string()))
            }
        };

        let events: Vec<StreamEvent> = match reply {
            ScriptedReply::Error(message) => return Err(anyhow::anyhow!("{message}")),
            ScriptedReply::Text(text) => vec![
                StreamEvent::TextDelta { text },
                StreamEvent::Usage {
                    input_tokens: 10,
                    output_tokens: 5,
                },
                StreamEvent::Finish {
                    reason: FinishReason::Stop,
                },
            ],
            ScriptedReply::ToolCall { name, args } => {
                let mut events: Vec<StreamEvent> = tool_call_events("call_1", &name, &args)
                    .into_iter()
                    .collect();
                events.push(StreamEvent::Usage {
                    input_tokens: 10,
                    output_tokens: 5,
                });
                events.push(StreamEvent::Finish {
                    reason: FinishReason::ToolUse,
                });
                events
            }
            ScriptedReply::Events(events) => events,
        };
        Ok(Box::pin(stream::iter(events)))
    }
}

#[async_trait::async_trait]
impl Provider for ScriptedProvider {
    fn id(&self) -> &'static str {
        PROVIDER_ID
    }

    fn name(&self) -> &'static str {
        "Scripted Mock Ollama"
    }

    fn default_models(&self) -> Vec<ModelInfo> {
        vec![ModelInfo {
            id: MODEL_ID.to_string(),
            provider_id: PROVIDER_ID.to_string(),
            name: "Qwen3".to_string(),
            cost: Cost {
                input: 0.0,
                output: 0.0,
            },
            capabilities: Capabilities {
                vision: true,
                tool_use: true,
                thinking_levels: vec![],
                reasoning: false,
                streaming: true,
            },
            context_window: self.context_window,
            max_output: Some(8_192),
            request_multiplier: None,
            thinking_config: None,
            max_context_window: None,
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
        Ok(Box::new(ScriptedClient {
            replies: Arc::clone(&self.replies),
            call_count: Arc::clone(&self.call_count),
            captured: Arc::clone(&self.captured),
        }))
    }
}

type Harness = (
    SessionProcessor,
    std::path::PathBuf,
    Arc<Mutex<Vec<ChatRequest>>>,
    tempfile::TempDir,
);

fn default_config() -> CodemasonConfig {
    serde_json::from_str("{}").expect("valid default config JSON")
}

fn make_processor(
    event_bus: Arc<EventBus>,
    replies: Vec<ScriptedReply>,
    auto_approve: bool,
    stream_config: StreamConfig,
    context_window: usize,
    config: CodemasonConfig,
) -> Result<Harness> {
    let captured = Arc::new(Mutex::new(Vec::new()));
    let mut provider_registry = ProviderRegistry::new();
    provider_registry.register(Box::new(ScriptedProvider {
        replies: Arc::new(Mutex::new(replies)),
        call_count: Arc::new(AtomicU32::new(0)),
        captured: Arc::clone(&captured),
        context_window,
    }));

    let storage = Arc::new(Storage::open_in_memory().expect("in-memory storage"));
    let session_manager = Arc::new(SessionManager::new(storage, event_bus.clone()));

    let processor = {
        let mut processor = processor_fixture::processor(
            session_manager,
            Arc::new(provider_registry),
            Arc::new(tool::create_default_registry()),
            Arc::new(parking_lot::RwLock::new(PermissionChecker::new(vec![]))),
            event_bus,
            Some(config),
        );
        processor.stream_config = stream_config;
        processor.auto_approve = auto_approve;
        processor
    };
    let tmp = crate::test_temp_dir().expect("tempdir");
    Ok((processor, tmp.path().to_path_buf(), captured, tmp))
}

/// Default harness: no rules, interactive (auto-approve off), no retries, the
/// standard 128k context window, and the default config.
fn make_plain(event_bus: Arc<EventBus>, replies: Vec<ScriptedReply>) -> Result<Harness> {
    make_processor(
        event_bus,
        replies,
        false,
        StreamConfig {
            max_retries: 0,
            retry_backoff_secs: 0,
            ..Default::default()
        },
        128_000,
        default_config(),
    )
}

fn make_agent() -> AgentInfo {
    let mut agent = AgentInfo::new("general", "General");
    agent.model = Some(ModelRef {
        provider_id: PROVIDER_ID.to_string(),
        model_id: MODEL_ID.to_string(),
    });
    agent
}

// ---------------------------------------------------------------------------
// Event observation
// ---------------------------------------------------------------------------

#[derive(Default)]
struct SeenEvents {
    message_end_stop: bool,
    tools_sent: bool,
    agent_error: bool,
    agent_notice: bool,
    tool_result: bool,
    tool_call_end: bool,
}

fn collect_events(rx: &mut tokio::sync::broadcast::Receiver<Event>) -> SeenEvents {
    let mut seen = SeenEvents::default();
    while let Ok(event) = rx.try_recv() {
        match event {
            Event::MessageEnd {
                reason: FinishReason::Stop,
                ..
            } => seen.message_end_stop = true,
            Event::ToolsSent { .. } => seen.tools_sent = true,
            Event::AgentError { .. } => seen.agent_error = true,
            Event::AgentNotice { .. } => seen.agent_notice = true,
            Event::ToolResult { .. } => seen.tool_result = true,
            Event::ToolCallEnd { .. } => seen.tool_call_end = true,
            _ => {}
        }
    }
    seen
}

fn captured_count(captured: &Arc<Mutex<Vec<ChatRequest>>>) -> usize {
    captured.lock().expect("captured lock").len()
}

fn captured_requests(captured: &Arc<Mutex<Vec<ChatRequest>>>) -> Vec<ChatRequest> {
    captured.lock().expect("captured lock").clone()
}

fn no_retry() -> StreamConfig {
    StreamConfig {
        max_retries: 0,
        retry_backoff_secs: 0,
        ..Default::default()
    }
}

/// Seed a session with a long alternating user/assistant history so compaction
/// has a non-empty head to summarise.
fn seed_long_history(storage: &Storage, session_id: &str) {
    let pad = "x".repeat(4_000);
    for i in 0..10 {
        let role = if i % 2 == 0 {
            Role::User
        } else {
            Role::Assistant
        };
        let part = Message::user_text(session_id, format!("message {i} {pad}")).parts[0].clone();
        let msg = Message::new(session_id, role, vec![part]);
        storage.create_message(&msg).expect("seed message");
    }
}

// ---------------------------------------------------------------------------
// max_steps == 1: empty wire surface + Reached-maximum-steps guard
// ---------------------------------------------------------------------------

/// An agent whose `max_steps` is 1 gets an EMPTY tool surface on the wire (the
/// `max_steps <= 1` branch) and no `ToolsSent` event.
#[tokio::test]
async fn test_max_steps_one_sends_no_tools() -> Result<()> {
    let event_bus = Arc::new(EventBus::new(4096));
    let mut rx = event_bus.subscribe();
    let (processor, working_dir, captured, _dir) =
        make_plain(event_bus.clone(), vec![ScriptedReply::Text("short".into())])?;
    let session = processor
        .session_manager
        .create_session(working_dir)
        .expect("session created");

    let mut agent = make_agent();
    agent.max_steps = Some(1);

    let reply = processor
        .process_message(&session.id, "go", &agent, Arc::new(AtomicBool::new(false)))
        .await
        .expect("single-step turn succeeds");
    assert_eq!(reply.text_content(), "short");

    let requests = captured_requests(&captured);
    assert_eq!(requests.len(), 1);
    assert!(
        requests[0].tools.is_empty(),
        "max_steps == 1 suppresses the wire tool surface"
    );
    assert!(
        !collect_events(&mut rx).tools_sent,
        "no ToolsSent when the surface is empty"
    );
    Ok(())
}

/// With `max_steps == 1` a tool-call reply dispatches once, then the next
/// iteration trips the `step > max_steps` guard and publishes `AgentError`.
#[tokio::test]
async fn test_max_steps_one_reached_maximum_steps_error() -> Result<()> {
    let event_bus = Arc::new(EventBus::new(4096));
    let mut rx = event_bus.subscribe();
    let (processor, working_dir, captured, _dir) = make_plain(
        event_bus.clone(),
        vec![ScriptedReply::ToolCall {
            name: "think".into(),
            args: r#"{"thought": "one"}"#.into(),
        }],
    )?;
    let session = processor
        .session_manager
        .create_session(working_dir)
        .expect("session created");

    let mut agent = make_agent();
    agent.max_steps = Some(1);

    let reply = processor
        .process_message(&session.id, "go", &agent, Arc::new(AtomicBool::new(false)))
        .await
        .expect("turn returns normally after the step cap");
    // Only one LLM call: the second iteration breaks before its request.
    assert_eq!(captured_count(&captured), 1);
    assert!(
        matches!(
            reply.parts.iter().find_map(|p| match p {
                MessagePart::ToolCall { tool, .. } if tool == "think" => Some(()),
                _ => None,
            }),
            Some(())
        ),
        "the executed tool call is recorded"
    );

    let seen = collect_events(&mut rx);
    assert!(
        seen.agent_error,
        "the step cap publishes an AgentError observation"
    );
    Ok(())
}

// ---------------------------------------------------------------------------
// prepare_client: provider not found (inside an active loop -> fatal)
// ---------------------------------------------------------------------------

/// A model that names an unregistered provider fails `prepare_client`; with an
/// active loop the failure terminates it with status `error`.
#[tokio::test]
async fn test_provider_not_found_fails_turn_and_loop() -> Result<()> {
    let event_bus = Arc::new(EventBus::new(4096));
    let mut rx = event_bus.subscribe();
    let (processor, working_dir, captured, _dir) = make_plain(
        event_bus.clone(),
        vec![ScriptedReply::Text("unused".into())],
    )?;
    let session = processor
        .session_manager
        .create_session(working_dir)
        .expect("session created");

    processor
        .start_loop(&session.id, LoopSpec::new("general", "goal"))
        .await;

    let mut agent = make_agent();
    agent.model = Some(ModelRef {
        provider_id: "not-a-provider".to_string(),
        model_id: "whatever".to_string(),
    });

    let outcome = processor
        .process_message(&session.id, "go", &agent, Arc::new(AtomicBool::new(false)))
        .await;
    assert!(
        outcome.is_err(),
        "an unknown provider fails the provider stage"
    );
    assert_eq!(
        captured_count(&captured),
        0,
        "no request without a provider"
    );
    assert!(collect_events(&mut rx).agent_error);
    assert!(
        !processor.loop_active(&session.id).await,
        "the fatal provider stage terminates the loop"
    );
    Ok(())
}

// ---------------------------------------------------------------------------
// Instruction-file announcement
// ---------------------------------------------------------------------------

/// `announce_instruction_files` publishes the discovery summary and makes no
/// model request when no instruction files are discovered.
#[tokio::test]
async fn test_announce_instruction_files_no_instruction_files() -> Result<()> {
    let event_bus = Arc::new(EventBus::new(4096));
    let mut rx = event_bus.subscribe();
    let (processor, working_dir, captured, _dir) = make_plain(
        event_bus.clone(),
        vec![ScriptedReply::Text("unused".into())],
    )?;
    // No AGENTS.md in the session directory.
    let session = processor
        .session_manager
        .create_session(working_dir)
        .expect("session created");

    processor
        .announce_instruction_files(&session.id)
        .expect("announcement succeeds");
    assert_eq!(captured_count(&captured), 0, "no model request");
    assert!(
        collect_events(&mut rx).agent_notice,
        "the discovery summary is published"
    );
    Ok(())
}

// ---------------------------------------------------------------------------
// Blocking Stop hook feeds guidance back
// ---------------------------------------------------------------------------

/// A blocking `on_session_end` Stop hook returns guidance that is fed back to
/// the model as a synthetic user turn; the feedback is bounded by
/// `MAX_STOP_CONTINUATIONS` (3), so a model that always replies with text runs
/// four LLM requests before the turn finally ends.
#[tokio::test]
async fn test_blocking_stop_hook_feeds_guidance_back() -> Result<()> {
    let event_bus = Arc::new(EventBus::new(4096));
    let mut rx = event_bus.subscribe();
    let config: CodemasonConfig = serde_json::from_value(serde_json::json!({
        "hooks": [{
            "trigger": "on_session_end",
            "command": r#"printf '{"hookSpecificOutput":{"additionalContext":"please fix the issue"}}'"#
        }]
    }))
    .expect("config with a Stop hook");
    let (processor, working_dir, captured, _dir) = make_processor(
        event_bus.clone(),
        vec![ScriptedReply::Text("reply".into())],
        false,
        no_retry(),
        128_000,
        config,
    )?;
    let session = processor
        .session_manager
        .create_session(working_dir)
        .expect("session created");

    let reply = processor
        .process_message(
            &session.id,
            "go",
            &make_agent(),
            Arc::new(AtomicBool::new(false)),
        )
        .await
        .expect("the hook loop still ends normally");
    // The reply accumulates one text part per continuation step, so it is the
    // scripted text repeated once per LLM request.
    assert!(
        reply.text_content().contains("reply"),
        "the final reply carries the model output: {:?}",
        reply.text_content()
    );

    // The model only ever replies with text; each no-tool response triggers the
    // Stop hook, whose guidance is fed back until the continuation bound stops
    // it. The last entry of the script repeats, so 1 + 3 continuations run.
    assert_eq!(
        captured_count(&captured),
        4,
        "1 initial + 3 bounded Stop-hook continuations"
    );

    let seen = collect_events(&mut rx);
    assert!(
        seen.agent_notice,
        "feeding findings back publishes an AgentNotice"
    );
    assert!(seen.message_end_stop);
    Ok(())
}

/// A goal-driven loop that ends a step without a tool call terminates as
/// `GoalAchieved` exactly once, even when a blocking Stop hook then continues
/// the turn. Before the fix the turn's own copy of the tracker was persisted
/// back into `active_loops` by the next step, so every continuation
/// re-terminated the loop and published another `LoopTerminated`.
#[tokio::test]
async fn test_stop_hook_continuation_does_not_resurrect_terminated_loop() -> Result<()> {
    let event_bus = Arc::new(EventBus::new(4096));
    let mut rx = event_bus.subscribe();
    let config: CodemasonConfig = serde_json::from_value(serde_json::json!({
        "hooks": [{
            "trigger": "on_session_end",
            "command": r#"printf '{"hookSpecificOutput":{"additionalContext":"please fix the issue"}}'"#
        }]
    }))
    .expect("config with a Stop hook");
    let (processor, working_dir, captured, _dir) = make_processor(
        event_bus.clone(),
        vec![ScriptedReply::Text("done".into())],
        false,
        no_retry(),
        128_000,
        config,
    )?;
    let session = processor
        .session_manager
        .create_session(working_dir)
        .expect("session created");
    processor
        .start_loop(&session.id, LoopSpec::new("coder", "finish the task"))
        .await;

    processor
        .process_message(
            &session.id,
            "go",
            &make_agent(),
            Arc::new(AtomicBool::new(false)),
        )
        .await
        .expect("the turn ends normally");
    assert_eq!(
        captured_count(&captured),
        4,
        "the Stop hook still feeds its findings back"
    );
    assert!(
        !processor.loop_active(&session.id).await,
        "the terminated loop stays inactive"
    );

    let mut terminations = Vec::new();
    while let Ok(event) = rx.try_recv() {
        if let Event::LoopTerminated { status, .. } = event {
            terminations.push(status);
        }
    }
    assert_eq!(
        terminations,
        vec!["completed".to_string()],
        "the loop terminates exactly once"
    );
    Ok(())
}

// ---------------------------------------------------------------------------
// Automatic spec-task completion after a spec-dir write
// ---------------------------------------------------------------------------

/// A write inside the active spec's own directory reaches the auto-complete
/// branch (the `writes_in_spec_dir` guard passes) and rewrites the spec
/// (`write_spec` normalises the SPEC.md frontmatter). The spec is seeded with
/// no frontmatter, so the rewrite is observable: `SPEC.md` gains a frontmatter
/// block only if the branch ran. The `in_progress` -> `completed` transition is
/// applied to the in-memory task list only, so the PLAN.md task table itself is
/// not rewritten by this path.
#[tokio::test]
async fn test_spec_task_auto_completed_after_spec_dir_write() -> Result<()> {
    use codemason_specs::{SpecIo, SpecManager};

    let event_bus = Arc::new(EventBus::new(4096));
    let (processor, working_dir, captured, _dir) = make_processor(
        event_bus.clone(),
        vec![
            ScriptedReply::ToolCall {
                name: "Write".into(),
                args: r#"{"path": "specs/testspec/notes.md", "content": "note"}"#.into(),
            },
            ScriptedReply::Text("wrote a spec note".into()),
        ],
        true,
        no_retry(),
        128_000,
        default_config(),
    )?;

    // Build a spec under `<working_dir>/specs` with one `in_progress` task and
    // deliberately NO frontmatter, so the auto-update's `write_spec` rewrite is
    // observable on disk.
    let specs_root = working_dir.join("specs");
    std::fs::create_dir_all(&specs_root).expect("specs root");
    let id = codemason_specs::spec::SpecId::new("testspec").expect("valid id");
    let spec_md = "# Test Spec\n";
    let plan_md = "# Plan\n\n## Tasks\n\n\
                   | ID | Title | Requirement | Effort | Priority | Status | Dependencies |\n\
                   |----|-------|-------------|--------|----------|--------|--------------|\n\
                   | T-001 | Do X | — | S | High | in_progress | — |\n";
    SpecIo::create_spec_dir(&specs_root, &id, spec_md, plan_md)
        .await
        .expect("create spec dir");
    let spec_path = specs_root.join("testspec").join("SPEC.md");
    assert!(
        !std::fs::read_to_string(&spec_path)
            .expect("read spec")
            .starts_with("---"),
        "the seeded SPEC.md has no frontmatter"
    );

    let manager = Arc::new(SpecManager::new(&specs_root));
    processor
        .spec_manager
        .set(Arc::clone(&manager))
        .map_err(|_| anyhow::anyhow!("spec_manager already set"))?;
    *processor.active_spec.write().await = Some("testspec".to_string());

    let session = processor
        .session_manager
        .create_session(working_dir.clone())
        .expect("session created");

    let reply = processor
        .process_message(
            &session.id,
            "work the spec",
            &make_agent(),
            Arc::new(AtomicBool::new(false)),
        )
        .await
        .expect("spec-dir write turn succeeds");
    assert_eq!(reply.text_content(), "wrote a spec note");
    assert_eq!(captured_count(&captured), 2);

    // The auto-complete branch ran `write_spec`, which normalises the
    // frontmatter: SPEC.md now carries a `---\nstatus: ...\n---` block.
    let spec_after = std::fs::read_to_string(&spec_path).expect("read spec after");
    assert!(
        spec_after.starts_with("---\nstatus:"),
        "the auto-complete branch rewrote SPEC.md frontmatter: {spec_after:?}"
    );
    Ok(())
}

/// A write OUTSIDE the active spec directory must NOT reach the auto-complete
/// branch (the `writes_in_spec_dir` guard fails), so the spec's SPEC.md is left
/// untouched - a frontmatter-less SPEC.md stays frontmatter-less.
#[tokio::test]
async fn test_spec_task_not_completed_for_unrelated_write() -> Result<()> {
    use codemason_specs::{SpecIo, SpecManager};

    let event_bus = Arc::new(EventBus::new(4096));
    let (processor, working_dir, _captured, _dir) = make_processor(
        event_bus.clone(),
        vec![
            ScriptedReply::ToolCall {
                name: "Write".into(),
                args: r#"{"path": "scratch/notes.md", "content": "note"}"#.into(),
            },
            ScriptedReply::Text("wrote a scratch note".into()),
        ],
        true,
        no_retry(),
        128_000,
        default_config(),
    )?;

    let specs_root = working_dir.join("specs");
    std::fs::create_dir_all(&specs_root).expect("specs root");
    let id = codemason_specs::spec::SpecId::new("testspec").expect("valid id");
    let spec_md = "# Test Spec\n";
    let plan_md = "# Plan\n\n## Tasks\n\n\
                   | ID | Title | Requirement | Effort | Priority | Status | Dependencies |\n\
                   |----|-------|-------------|--------|----------|--------|--------------|\n\
                   | T-001 | Do X | — | S | High | in_progress | — |\n";
    SpecIo::create_spec_dir(&specs_root, &id, spec_md, plan_md)
        .await
        .expect("create spec dir");
    let spec_path = specs_root.join("testspec").join("SPEC.md");

    let manager = Arc::new(SpecManager::new(specs_root.clone()));
    processor
        .spec_manager
        .set(Arc::clone(&manager))
        .map_err(|_| anyhow::anyhow!("spec_manager already set"))?;
    *processor.active_spec.write().await = Some("testspec".to_string());

    let session = processor
        .session_manager
        .create_session(working_dir.clone())
        .expect("session created");

    processor
        .process_message(
            &session.id,
            "scratch write",
            &make_agent(),
            Arc::new(AtomicBool::new(false)),
        )
        .await
        .expect("scratch-write turn succeeds");

    let spec_after = std::fs::read_to_string(&spec_path).expect("read spec after");
    assert!(
        !spec_after.starts_with("---"),
        "an unrelated write must not trigger the auto-complete rewrite: {spec_after:?}"
    );
    Ok(())
}

/// An edit to PLAN.md alone reaches the next turn's prompt. SPEC.md keeps its
/// modification time on such an edit, so a prompt section remembered by that
/// time would go on listing the old task status.
#[tokio::test]
async fn test_active_spec_prompt_follows_a_plan_only_edit() -> Result<()> {
    use codemason_specs::{SpecIo, SpecManager};

    let (processor, working_dir, captured, _dir) = make_processor(
        Arc::new(EventBus::new(4096)),
        vec![ScriptedReply::Text("ok".into())],
        true,
        no_retry(),
        128_000,
        default_config(),
    )?;

    let specs_root = working_dir.join("specs");
    std::fs::create_dir_all(&specs_root).expect("specs root");
    let id = codemason_specs::spec::SpecId::new("testspec").expect("valid id");
    let plan_md = "# Plan\n\n## Tasks\n\n\
                   | ID | Title | Requirement | Effort | Priority | Status | Dependencies |\n\
                   |----|-------|-------------|--------|----------|--------|--------------|\n\
                   | T-001 | Do X | - | S | High | pending | - |\n";
    SpecIo::create_spec_dir(&specs_root, &id, "# Test Spec\n", plan_md)
        .await
        .expect("create spec dir");
    processor
        .spec_manager
        .set(Arc::new(SpecManager::new(&specs_root)))
        .map_err(|_| anyhow::anyhow!("spec_manager already set"))?;
    *processor.active_spec.write().await = Some("testspec".to_string());

    let session = processor
        .session_manager
        .create_session(working_dir.clone())
        .expect("session created");
    let agent = make_agent();
    processor
        .process_message(&session.id, "one", &agent, Arc::new(AtomicBool::new(false)))
        .await?;

    std::fs::write(
        specs_root.join("testspec").join("PLAN.md"),
        plan_md.replace("pending", "completed"),
    )
    .expect("edit plan");
    processor
        .process_message(&session.id, "two", &agent, Arc::new(AtomicBool::new(false)))
        .await?;

    let requests = captured.lock().expect("captured requests lock");
    let prompts: Vec<String> = requests.iter().map(|r| format!("{r:?}")).collect();
    assert_eq!(prompts.len(), 2);
    assert!(prompts[0].contains("Do X (pending)"), "{}", prompts[0]);
    assert!(
        prompts[1].contains("Do X (completed)"),
        "the edited status reaches the next turn"
    );
    assert!(!prompts[1].contains("Do X (pending)"));
    Ok(())
}

// ---------------------------------------------------------------------------
// Pre-stream provider error: retryable retry succeeds, permanent bails
// ---------------------------------------------------------------------------

/// A transient `chat()` failure (before any stream exists) is retried when the
/// retry budget allows, publishes the "will retry" notice, and the following
/// attempt succeeds.
#[tokio::test]
async fn test_pre_stream_transient_error_retries_and_succeeds() -> Result<()> {
    let event_bus = Arc::new(EventBus::new(4096));
    let mut rx = event_bus.subscribe();
    let (processor, working_dir, captured, _dir) = make_processor(
        event_bus.clone(),
        vec![
            ScriptedReply::Error("connection reset by peer".into()),
            ScriptedReply::Text("recovered".into()),
        ],
        false,
        StreamConfig {
            max_retries: 1,
            retry_backoff_secs: 0,
            ..Default::default()
        },
        128_000,
        default_config(),
    )?;
    let session = processor
        .session_manager
        .create_session(working_dir)
        .expect("session created");

    let reply = processor
        .process_message(
            &session.id,
            "go",
            &make_agent(),
            Arc::new(AtomicBool::new(false)),
        )
        .await
        .expect("the transient pre-stream error is retried to success");
    assert_eq!(reply.text_content(), "recovered");
    assert_eq!(captured_count(&captured), 2, "the error was retried once");
    assert!(
        collect_events(&mut rx).agent_notice,
        "the retry notice is published"
    );
    Ok(())
}

/// A permanent `chat()` failure (before any stream exists) is surfaced fatally
/// without retrying.
#[tokio::test]
async fn test_pre_stream_permanent_error_no_retry() -> Result<()> {
    let event_bus = Arc::new(EventBus::new(4096));
    let mut rx = event_bus.subscribe();
    let (processor, working_dir, captured, _dir) = make_processor(
        event_bus.clone(),
        vec![ScriptedReply::Error(
            "invalid_request_error: model_not_supported".into(),
        )],
        false,
        StreamConfig {
            max_retries: 2,
            retry_backoff_secs: 0,
            ..Default::default()
        },
        128_000,
        default_config(),
    )?;
    let session = processor
        .session_manager
        .create_session(working_dir)
        .expect("session created");

    let outcome = processor
        .process_message(
            &session.id,
            "go",
            &make_agent(),
            Arc::new(AtomicBool::new(false)),
        )
        .await;
    assert!(outcome.is_err(), "a permanent error fails the turn");
    assert_eq!(
        captured_count(&captured),
        1,
        "no retry for a permanent pre-stream error"
    );
    assert!(collect_events(&mut rx).agent_error);
    Ok(())
}

// ---------------------------------------------------------------------------
// Tool-repeat guard interactive prompt (primary run)
// ---------------------------------------------------------------------------

/// In an interactive (non-auto-approve) primary run, the sixth identical tool
/// call raises a `PermissionRequested` prompt; a spawned responder denies it, so
/// the guard surfaces a corrective observation and the loop continues.
#[tokio::test]
async fn test_tool_repeat_guard_prompts_and_user_denies() -> Result<()> {
    use codemason_agent::permission::PermissionDecision;

    let event_bus = Arc::new(EventBus::new(4096));
    let same_args = r#"{"thought": "same"}"#;
    // Six identical calls: the first five pass, the sixth prompts (count > 5).
    // After the denial the model sees the corrective observation and replies.
    let mut replies: Vec<ScriptedReply> = (0..6)
        .map(|_| ScriptedReply::ToolCall {
            name: "think".into(),
            args: same_args.into(),
        })
        .collect();
    replies.push(ScriptedReply::Text("guard prompted then finished".into()));

    // Interactive run: auto_approve off, no rules.
    let (processor, working_dir, captured, _dir) = make_processor(
        event_bus.clone(),
        replies,
        false,
        no_retry(),
        128_000,
        default_config(),
    )?;
    let session = processor
        .session_manager
        .create_session(working_dir)
        .expect("session created");

    // Deny the repeat-guard prompt as soon as it appears.
    let mut resp_rx = event_bus.subscribe();
    let sid = session.id.clone();
    let bus = event_bus.clone();
    tokio::spawn(async move {
        while let Ok(event) = resp_rx.recv().await {
            if let Event::PermissionRequested {
                request_id,
                session_id,
                permission,
                ..
            } = event
                && session_id == sid
                && permission == "tool:repeat"
            {
                bus.publish(Event::PermissionReplied {
                    session_id: sid.clone(),
                    request_id,
                    allowed: false,
                    decision: PermissionDecision::Deny,
                });
                // Keep answering: a denial does not reset the tracker, so a
                // further identical call would prompt again. Answering every
                // prompt keeps the run from stalling on the guard timeout.
            }
        }
    });

    let reply = processor
        .process_message(
            &session.id,
            "loop on the same call",
            &make_agent(),
            Arc::new(AtomicBool::new(false)),
        )
        .await
        .expect("the repeat-guard turn succeeds");
    assert!(
        reply
            .text_content()
            .contains("guard prompted then finished")
    );
    // Five clean calls + the denied sixth call + the final text step.
    assert_eq!(
        captured_count(&captured),
        7,
        "the loop kept running after the denial"
    );
    Ok(())
}

// ---------------------------------------------------------------------------
// A tool that returns an error observation keeps the loop running
// ---------------------------------------------------------------------------

/// A real tool failure (reading a missing file) is recorded as an `Error`
/// tool-call part and its message is fed back as a corrective observation; the
/// loop then continues to the text step and the turn completes normally.
#[tokio::test]
async fn test_tool_error_observation_recorded_and_recovers() -> Result<()> {
    let event_bus = Arc::new(EventBus::new(4096));
    let mut rx = event_bus.subscribe();
    let (processor, working_dir, captured, _dir) = make_plain(
        event_bus.clone(),
        vec![
            ScriptedReply::ToolCall {
                name: "read".into(),
                args: r#"{"path": "does-not-exist.txt"}"#.into(),
            },
            ScriptedReply::Text("recovered from the tool error".into()),
        ],
    )?;
    let session = processor
        .session_manager
        .create_session(working_dir)
        .expect("session created");

    let reply = processor
        .process_message(
            &session.id,
            "read a missing file",
            &make_agent(),
            Arc::new(AtomicBool::new(false)),
        )
        .await
        .expect("a tool error does not fail the turn");
    assert_eq!(reply.text_content(), "recovered from the tool error");
    assert_eq!(captured_count(&captured), 2);

    // The failed call is recorded as an Error status tool-call part.
    assert!(
        matches!(
            reply.parts.iter().find_map(|p| match p {
                MessagePart::ToolCall { tool, state, .. } if tool == "read" => {
                    Some(state.status.clone())
                }
                _ => None,
            }),
            Some(codemason_agent::message::ToolCallStatus::Error)
        ),
        "the failed tool call is recorded with an Error status"
    );
    let seen = collect_events(&mut rx);
    assert!(seen.tool_result, "the error ToolResult is published");
    assert!(seen.tool_call_end, "the error ToolCallEnd is published");
    Ok(())
}

// ---------------------------------------------------------------------------
// Silent end-of-stream -> Truncation notice for an interactive session
// ---------------------------------------------------------------------------

/// An interactive turn whose stream ends silently (no `Finish`, non-empty text)
/// records the terminal reason as `Truncation` and publishes the visible
/// "response may be incomplete" notice.
#[tokio::test]
async fn test_silent_end_of_stream_truncation_notice() -> Result<()> {
    let event_bus = Arc::new(EventBus::new(4096));
    let mut rx = event_bus.subscribe();
    let (processor, working_dir, _captured, _dir) = make_plain(
        event_bus.clone(),
        vec![ScriptedReply::Events(vec![
            StreamEvent::TextDelta {
                text: "a cut-off answer".into(),
            },
            StreamEvent::Usage {
                input_tokens: 10,
                output_tokens: 5,
            },
        ])],
    )?;
    let session = processor
        .session_manager
        .create_session(working_dir)
        .expect("session created");

    let reply = processor
        .process_message(
            &session.id,
            "go",
            &make_agent(),
            Arc::new(AtomicBool::new(false)),
        )
        .await
        .expect("silent-end turn succeeds");
    assert_eq!(reply.text_content(), "a cut-off answer");
    assert_eq!(
        processor.last_message_end_reason(&session.id),
        Some(FinishReason::Truncation),
        "a silent end-of-stream is recorded as Truncation"
    );
    assert!(
        collect_events(&mut rx).agent_notice,
        "the truncation notice is published for an interactive session"
    );
    Ok(())
}

// ---------------------------------------------------------------------------
// Emergency overflow compaction on a pre-stream chat() error
// ---------------------------------------------------------------------------

/// A `chat()` failure carrying a context-overflow message (before any stream is
/// established) triggers emergency overflow compaction and a single retry with
/// the compacted history. This is the pre-stream sibling of the mid-stream
/// overflow path covered by `test_compaction_integration.rs`.
#[tokio::test]
async fn test_pre_stream_overflow_error_compacts_and_retries() -> Result<()> {
    // `compaction.auto = false` so the pre-send path is skipped and the
    // emergency overflow path is exercised in isolation (FR-008).
    let config: CodemasonConfig =
        serde_json::from_str(r#"{"compaction":{"auto":false,"keep":{"tokens":0.8}}}"#)
            .expect("config");
    let event_bus = Arc::new(EventBus::new(4096));
    let (processor, working_dir, captured, _dir) = make_processor(
        event_bus.clone(),
        vec![
            // (1) real attempt: provider fails pre-stream with an overflow.
            ScriptedReply::Error(
                "This model's maximum context length is 4096 tokens. \
                 However, your message resulted in 9001 tokens."
                    .into(),
            ),
            // (2) the emergency summarisation call.
            ScriptedReply::Text("## Summary\n- prior work completed".into()),
            // (3) the retried real attempt (last entry repeats).
            ScriptedReply::Text("recovered after compaction".into()),
        ],
        false,
        StreamConfig {
            max_retries: 1,
            retry_backoff_secs: 0,
            ..Default::default()
        },
        200_000,
        config,
    )?;
    let session = processor
        .session_manager
        .create_session(working_dir)
        .expect("session created");
    // Seed a long history so the emergency compaction has a non-empty head.
    seed_long_history(processor.session_manager.storage(), &session.id);

    let reply = processor
        .process_message(
            &session.id,
            "continue",
            &make_agent(),
            Arc::new(AtomicBool::new(false)),
        )
        .await
        .expect("the overflow recovers and the turn succeeds");
    assert!(
        reply.text_content().contains("recovered after compaction"),
        "the retried request produced the final reply: {:?}",
        reply.text_content()
    );

    // Summarisation + retry: at least two provider calls were made.
    assert!(
        captured_count(&captured) >= 2,
        "expected an emergency summarisation call and a retry"
    );
    let requests = captured_requests(&captured);
    assert!(
        requests.iter().any(|r| r.tools.is_empty()),
        "the emergency summarisation request carries no tools"
    );
    Ok(())
}

/// A persistent context overflow must stop after the one compaction attempt
/// (or immediately when compaction was already tried), not spend the remaining
/// retry budget on the same deterministic 400. This reproduces the Ollama Cloud
/// review failure: the pre-send compaction on a single-message history did
/// nothing, then the same oversized request was retried five times.
#[tokio::test]
async fn test_token_overflow_after_pre_send_compaction_is_not_retried() -> Result<()> {
    let event_bus = Arc::new(EventBus::new(4096));
    let mut rx = event_bus.subscribe();
    let (processor, working_dir, captured, _dir) = make_processor(
        event_bus.clone(),
        vec![ScriptedReply::Error(
            "Ollama Cloud API error (400 Bad Request): {\"error\":\"prompt too long; \
             exceeded max context length by 84275 tokens (ref: 1)\"}"
                .into(),
        )],
        false,
        StreamConfig {
            max_retries: 5,
            retry_backoff_secs: 0,
            ..Default::default()
        },
        32_768,
        default_config(),
    )?;
    let session = processor
        .session_manager
        .create_session(working_dir)
        .expect("session created");

    let outcome = processor
        .process_message(
            &session.id,
            "review this change",
            &make_agent(),
            Arc::new(AtomicBool::new(false)),
        )
        .await;
    let error = outcome.expect_err("the deterministic context overflow must fail");
    assert!(
        error.to_string().contains("prompt too long"),
        "the original overflow is surfaced: {error}"
    );
    assert_eq!(
        captured_count(&captured),
        1,
        "the oversized request must not be retried after compaction was attempted"
    );
    let mut retry_notices = 0;
    while let Ok(event) = rx.try_recv() {
        if let Event::AgentNotice { message, .. } = event
            && message.contains("will retry")
        {
            retry_notices += 1;
        }
    }
    assert_eq!(
        retry_notices, 0,
        "a context overflow must not announce a transient retry"
    );
    Ok(())
}

// ---------------------------------------------------------------------------
// Spec auto-completion guards, loop/turn error bookkeeping and cache invalidation
// ---------------------------------------------------------------------------

/// Seed a spec with one `in_progress` task and no frontmatter, so a rewrite by
/// the auto-complete path is observable on disk.
async fn seed_spec_for_auto_complete(
    processor: &SessionProcessor,
    working_dir: &std::path::Path,
) -> Result<std::path::PathBuf> {
    use codemason_specs::{SpecIo, SpecManager};

    let specs_root = working_dir.join("specs");
    std::fs::create_dir_all(&specs_root).expect("specs root");
    let id = codemason_specs::spec::SpecId::new("testspec").expect("valid id");
    let spec_md = "# Test Spec\n";
    let plan_md = "# Plan\n\n## Tasks\n\n\
                   | ID | Title | Requirement | Effort | Priority | Status | Dependencies |\n\
                   |----|-------|-------------|--------|----------|--------|--------------|\n\
                   | T-001 | Do X | — | S | High | in_progress | — |\n";
    SpecIo::create_spec_dir(&specs_root, &id, spec_md, plan_md)
        .await
        .expect("create spec dir");
    let manager = Arc::new(SpecManager::new(&specs_root));
    processor
        .spec_manager
        .set(manager)
        .map_err(|_| anyhow::anyhow!("spec_manager already set"))?;
    *processor.active_spec.write().await = Some("testspec".to_string());
    Ok(specs_root.join("testspec").join("SPEC.md"))
}

/// A write whose `..` spelling lands outside the spec directory must not
/// auto-complete the spec's tasks.
#[tokio::test]
async fn spec_task_not_completed_for_dotdot_path_outside_spec_dir() -> Result<()> {
    let event_bus = Arc::new(EventBus::new(4096));
    // Auto-approve so the write really runs: the test is that a completed
    // write outside the spec directory does not complete its tasks.
    let (processor, working_dir, _captured, _dir) = make_processor(
        event_bus,
        vec![
            ScriptedReply::ToolCall {
                name: "Write".into(),
                args: r#"{"path": "specs/testspec/../docs/notes.md", "content": "note"}"#.into(),
            },
            ScriptedReply::Text("wrote".into()),
        ],
        true,
        no_retry(),
        128_000,
        default_config(),
    )?;
    std::fs::create_dir_all(working_dir.join("docs")).expect("docs dir");
    let spec_path = seed_spec_for_auto_complete(&processor, &working_dir).await?;
    let session = processor
        .session_manager
        .create_session(working_dir.clone())
        .expect("session created");

    processor
        .process_message(
            &session.id,
            "write notes",
            &make_agent(),
            Arc::new(AtomicBool::new(false)),
        )
        .await
        .expect("turn succeeds");

    let spec_after = std::fs::read_to_string(&spec_path).expect("read spec");
    assert!(
        !spec_after.starts_with("---"),
        "a `..` spelling outside the spec dir must not trigger auto-completion: {spec_after:?}"
    );
    Ok(())
}

/// A refused write (schema violation) never executed, so it must not
/// auto-complete the spec's tasks.
#[tokio::test]
async fn spec_task_not_completed_for_refused_write() -> Result<()> {
    let event_bus = Arc::new(EventBus::new(4096));
    let (processor, working_dir, _captured, _dir) = make_plain(
        event_bus,
        vec![
            ScriptedReply::ToolCall {
                name: "Write".into(),
                // Missing the required `content` parameter: the schema refuses it.
                args: r#"{"path": "specs/testspec/notes.md"}"#.into(),
            },
            ScriptedReply::Text("done".into()),
        ],
    )?;
    let spec_path = seed_spec_for_auto_complete(&processor, &working_dir).await?;
    let session = processor
        .session_manager
        .create_session(working_dir)
        .expect("session created");

    processor
        .process_message(
            &session.id,
            "write notes",
            &make_agent(),
            Arc::new(AtomicBool::new(false)),
        )
        .await
        .expect("turn completes after the refusal");

    let spec_after = std::fs::read_to_string(&spec_path).expect("read spec");
    assert!(
        !spec_after.starts_with("---"),
        "a refused write must not auto-complete spec tasks: {spec_after:?}"
    );
    Ok(())
}

/// An `apply_patch` call that adds a file inside the spec directory is a
/// spec-dir write and auto-completes the spec's tasks.
#[tokio::test]
async fn spec_task_auto_completed_for_apply_patch_in_spec_dir() -> Result<()> {
    let event_bus = Arc::new(EventBus::new(4096));
    let patch_args = serde_json::json!({
        "patch": "*** Begin Patch\n*** Add File: specs/testspec/notes.md\n+hello\n*** End Patch"
    })
    .to_string();
    let (processor, working_dir, _captured, _dir) = make_processor(
        event_bus,
        vec![
            ScriptedReply::ToolCall {
                name: "apply_patch".into(),
                args: patch_args,
            },
            ScriptedReply::Text("patched".into()),
        ],
        true,
        no_retry(),
        128_000,
        default_config(),
    )?;
    let spec_path = seed_spec_for_auto_complete(&processor, &working_dir).await?;
    let session = processor
        .session_manager
        .create_session(working_dir)
        .expect("session created");

    processor
        .process_message(
            &session.id,
            "work the spec",
            &make_agent(),
            Arc::new(AtomicBool::new(false)),
        )
        .await
        .expect("turn succeeds");

    let spec_after = std::fs::read_to_string(&spec_path).expect("read spec");
    assert!(
        spec_after.starts_with("---\nstatus:"),
        "an apply_patch write inside the spec dir must auto-complete: {spec_after:?}"
    );
    Ok(())
}

/// A failure preparing the turn loop publishes `AgentError` + `MessageEnd`,
/// terminates the active loop and leaves no tracker armed.
#[tokio::test]
async fn turn_setup_error_publishes_error_and_end_and_clears_loop() -> Result<()> {
    let event_bus = Arc::new(EventBus::new(4096));
    let mut rx = event_bus.subscribe();
    let (processor, working_dir, _captured, _dir) =
        make_plain(event_bus, vec![ScriptedReply::Text("unused".into())])?;
    let session = processor
        .session_manager
        .create_session(working_dir)
        .expect("session created");
    processor
        .start_loop(&session.id, LoopSpec::new("general", "finish the goal"))
        .await;

    // Poison this session's state cache so `prepare_turn_loop` fails at the
    // history build, after `prepare_client` has succeeded.
    let state = processor
        .session_manager
        .as_ref()
        .session_state_cache(&session.id);
    let _ = std::thread::spawn(move || {
        let _guard = state
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        panic!("poison session state lock");
    })
    .join();

    let error = processor
        .process_message(
            &session.id,
            "go",
            &make_agent(),
            Arc::new(AtomicBool::new(false)),
        )
        .await
        .expect_err("a poisoned session state cache fails turn setup");
    assert!(
        error.to_string().contains("poisoned"),
        "setup error is reported: {error}"
    );

    let mut seen_agent_error = false;
    let mut seen_message_end = false;
    let mut seen_loop_terminated = false;
    while let Ok(event) = rx.try_recv() {
        match event {
            Event::AgentError { .. } => seen_agent_error = true,
            Event::MessageEnd { .. } => seen_message_end = true,
            Event::LoopTerminated { .. } => seen_loop_terminated = true,
            _ => {}
        }
    }
    assert!(
        seen_agent_error,
        "AgentError must be published on setup failure"
    );
    assert!(
        seen_message_end,
        "MessageEnd must be published on setup failure"
    );
    assert!(
        seen_loop_terminated,
        "the active loop must terminate on setup failure"
    );
    assert!(
        !processor.loop_active(&session.id).await,
        "the loop tracker must not stay armed after a setup failure"
    );
    Ok(())
}

/// A skill directory created after the first load must invalidate the skill
/// registry cache instead of leaving the empty registry cached forever.
#[tokio::test]
async fn skill_registry_cache_reloads_when_a_skill_dir_appears() -> Result<()> {
    let event_bus = Arc::new(EventBus::new(16));
    let (processor, working_dir, _captured, _dir) = make_plain(event_bus, Vec::new())?;
    let first = processor
        .skill_registry(&working_dir, &[])
        .expect("first registry load");
    assert!(first.get("late-skill").is_none());

    let pack = working_dir
        .join(".agents")
        .join("skills")
        .join("late-skill");
    std::fs::create_dir_all(&pack).expect("pack dir");
    std::fs::write(
        pack.join("SKILL.md"),
        "---\nname: late-skill\ndescription: late skill\n---\n\nBody.\n",
    )
    .expect("skill file");

    let second = processor
        .skill_registry(&working_dir, &[])
        .expect("second registry load");
    assert!(
        second.get("late-skill").is_some(),
        "a skill directory created after the first load must invalidate the cache"
    );
    Ok(())
}

/// Restores the cwd and `XDG_CONFIG_HOME` when the config-cache test ends.
struct CwdXdgRestore {
    previous_xdg: Option<std::ffi::OsString>,
    previous_cwd: std::path::PathBuf,
}

impl Drop for CwdXdgRestore {
    fn drop(&mut self) {
        // SAFETY: process-global mutation, serialised by the global env lock.
        unsafe {
            match &self.previous_xdg {
                Some(value) => std::env::set_var("XDG_CONFIG_HOME", value),
                None => std::env::remove_var("XDG_CONFIG_HOME"),
            }
        }
        let _ = std::env::set_current_dir(&self.previous_cwd);
    }
}

/// A global config file created after the first load must invalidate the
/// processor's config cache: it only recorded the paths that existed.
#[test]
#[serial_test::serial]
fn config_cache_invalidates_when_a_config_file_appears() -> Result<()> {
    let _env_lock = crate::global_env_lock();
    let xdg = crate::test_temp_dir().expect("xdg dir");
    let project = crate::test_temp_dir().expect("project dir");
    let previous_xdg = std::env::var_os("XDG_CONFIG_HOME");
    let previous_cwd = std::env::current_dir()?;
    let _restore = CwdXdgRestore {
        previous_xdg,
        previous_cwd,
    };
    // SAFETY: process-global mutation, serialised by the global env lock.
    unsafe { std::env::set_var("XDG_CONFIG_HOME", xdg.path()) };
    std::env::set_current_dir(project.path())?;
    // An (empty) project config exists from the start: without one the first
    // load writes a default `.codemason/codemason.json` holding
    // `default_agent: "general"`, which would then override the global layer.
    std::fs::create_dir_all(project.path().join(".codemason"))?;
    std::fs::write(
        project.path().join(".codemason").join("codemason.json"),
        "{}",
    )?;

    let event_bus = Arc::new(EventBus::new(16));
    let (processor, _wd, _captured, _dir) = make_plain(event_bus, Vec::new())?;
    *processor.cached_config.lock() = None;
    let first = processor.load_config_cached();
    assert_ne!(first.default_agent, "coder");

    let global_dir = xdg.path().join("codemason");
    std::fs::create_dir_all(&global_dir)?;
    std::fs::write(
        global_dir.join("codemason.json"),
        r#"{"default_agent": "coder"}"#,
    )?;

    let second = processor.load_config_cached();
    assert_eq!(
        second.default_agent, "coder",
        "a newly created global config file must invalidate the processor config cache"
    );
    Ok(())
}

// ---------------------------------------------------------------------------
// ToolsSent advertises the turn's filtered tool surface
// ---------------------------------------------------------------------------

/// `ToolsSent` must advertise the tool surface the turn actually sends, not
/// the process-wide registry cache: a goal loop restricted to `tool_set:
/// ["read"]` must never tell the UI the model was offered `Bash`.
#[tokio::test]
async fn tools_sent_advertises_the_loop_filtered_tool_surface() -> Result<()> {
    let event_bus = Arc::new(EventBus::new(4096));
    let (processor, working_dir, _captured, _dir) = make_plain(
        event_bus.clone(),
        vec![
            ScriptedReply::Text("first".into()),
            ScriptedReply::Text("second".into()),
        ],
    )?;
    let session = processor
        .session_manager
        .create_session(working_dir)
        .expect("session created");

    // An unrestricted turn first: this populates the global tool-name cache
    // with the whole registry, which the loop turn must not reuse.
    processor
        .process_message(
            &session.id,
            "hello",
            &make_agent(),
            Arc::new(AtomicBool::new(false)),
        )
        .await
        .expect("the plain turn succeeds");

    let mut spec = LoopSpec::new("general", "finish the goal");
    spec.tool_set = vec!["read".to_string()];
    processor.start_loop(&session.id, spec).await;

    let mut rx = event_bus.subscribe();
    processor
        .process_message(
            &session.id,
            "go",
            &make_agent(),
            Arc::new(AtomicBool::new(false)),
        )
        .await
        .expect("the loop turn succeeds");

    let mut sent: Option<Vec<String>> = None;
    while let Ok(event) = rx.try_recv() {
        if let Event::ToolsSent { tools, .. } = event {
            sent = Some(tools);
        }
    }
    let tools = sent.expect("the loop turn publishes ToolsSent");
    assert!(
        tools.iter().any(|t| t == "read"),
        "the loop tool set must still be advertised: {tools:?}"
    );
    assert!(
        !tools.iter().any(|t| t == "Bash"),
        "ToolsSent must not advertise a tool the loop tool set filtered out: {tools:?}"
    );
    Ok(())
}

// ---------------------------------------------------------------------------
// Forge tool filtering (GitHub / GitLab)
// ---------------------------------------------------------------------------

/// `filter_forge_tools` keeps the forge family that matches the checkout and
/// drops the other one, and drops both when the checkout belongs to neither.
#[test]
fn filter_forge_tools_keeps_only_the_checkouts_forge_family() {
    use codemason_agent::llm::ToolDefinition;
    use codemason_agent::project::RemoteKind;
    use codemason_agent::tool::filter_forge_tools;

    let def = |name: &str| ToolDefinition {
        name: name.to_string(),
        description: String::new(),
        parameters: serde_json::json!({"type": "object"}),
    };
    let defs = Arc::new(vec![
        def("read"),
        def("github_list_issues"),
        def("gitlab_list_issues"),
    ]);
    let names = |kind| -> Vec<String> {
        filter_forge_tools(Arc::clone(&defs), kind, &Default::default())
            .iter()
            .map(|d| d.name.clone())
            .collect()
    };
    assert_eq!(
        names(Some(RemoteKind::GitHub)),
        vec!["read", "github_list_issues"]
    );
    assert_eq!(
        names(Some(RemoteKind::GitLab)),
        vec!["read", "gitlab_list_issues"]
    );
    assert_eq!(names(None), vec!["read"]);

    // Nothing to drop: the input allocation is shared, not copied.
    let only_read = Arc::new(vec![def("read")]);
    let kept = filter_forge_tools(
        Arc::clone(&only_read),
        Some(RemoteKind::GitHub),
        &Default::default(),
    );
    assert!(Arc::ptr_eq(&only_read, &kept));
}

/// The two review-thread reply tools take only a thread node id and need no
/// repository, so the forge filter keeps them even when the checkout belongs to
/// neither forge (or is not a checkout at all).
#[test]
fn filter_forge_tools_keeps_the_repo_independent_review_thread_tools() {
    use codemason_agent::llm::ToolDefinition;
    use codemason_agent::project::RemoteKind;
    use codemason_agent::tool::filter_forge_tools;

    let def = |name: &str| ToolDefinition {
        name: name.to_string(),
        description: String::new(),
        parameters: serde_json::json!({"type": "object"}),
    };
    let defs = Arc::new(vec![
        def("read"),
        def("github_reply_review_thread"),
        def("github_resolve_review_thread"),
        def("github_list_issues"),
        def("gitlab_list_issues"),
    ]);
    let names = |kind| -> Vec<String> {
        filter_forge_tools(Arc::clone(&defs), kind, &Default::default())
            .iter()
            .map(|d| d.name.clone())
            .collect()
    };
    assert_eq!(
        names(None),
        vec![
            "read",
            "github_reply_review_thread",
            "github_resolve_review_thread"
        ]
    );
    assert_eq!(
        names(Some(RemoteKind::GitLab)),
        vec![
            "read",
            "github_reply_review_thread",
            "github_resolve_review_thread",
            "gitlab_list_issues"
        ]
    );
    assert_eq!(
        names(Some(RemoteKind::GitHub)),
        vec![
            "read",
            "github_reply_review_thread",
            "github_resolve_review_thread",
            "github_list_issues"
        ]
    );
}

/// An alias spelling of the other forge's tool is filtered with the tool it
/// maps onto.
#[test]
fn filter_forge_tools_withholds_alias_spellings_of_the_other_forges_tools() {
    use codemason_agent::llm::ToolDefinition;
    use codemason_agent::project::RemoteKind;
    use codemason_agent::tool::alias_table::AliasTable;
    use codemason_agent::tool::filter_forge_tools;

    let def = |name: &str| ToolDefinition {
        name: name.to_string(),
        description: String::new(),
        parameters: serde_json::json!({"type": "object"}),
    };
    let aliases: codemason_config::AliasesConfig =
        serde_json::from_value(serde_json::json!({"create_issue": "github_create_issue"}))
            .expect("aliases parse");
    let table = AliasTable::from_aliases(&aliases);
    let defs = Arc::new(vec![
        def("read"),
        def("github_create_issue"),
        def("create_issue"),
        def("gitlab_list_issues"),
    ]);
    let names: Vec<String> =
        filter_forge_tools(Arc::clone(&defs), Some(RemoteKind::GitLab), &table)
            .iter()
            .map(|d| d.name.clone())
            .collect();
    assert_eq!(names, vec!["read", "gitlab_list_issues"]);
}

/// A fresh git checkout at `dir` whose `origin` remote is `url`.
fn init_repo_with_origin(dir: &std::path::Path, url: &str) {
    let run = |args: &[&str]| {
        let out = std::process::Command::new("git")
            .args(args)
            .current_dir(dir)
            .env("GIT_AUTHOR_NAME", "test")
            .env("GIT_AUTHOR_EMAIL", "test@example.invalid")
            .env("GIT_COMMITTER_NAME", "test")
            .env("GIT_COMMITTER_EMAIL", "test@example.invalid")
            .output()
            .expect("run git");
        assert!(
            out.status.success(),
            "git {args:?} failed: {}",
            String::from_utf8_lossy(&out.stderr)
        );
    };
    std::fs::create_dir_all(dir).expect("repo dir");
    run(&["init", "--quiet"]);
    run(&["remote", "add", "origin", url]);
}

/// The tool names one turn sends to the model for a session whose checkout
/// has `origin` at `url`.
async fn turn_tool_names_with_origin(url: &str) -> Result<Vec<String>> {
    let event_bus = Arc::new(EventBus::new(64));
    let (processor, working_dir, captured, _dir) =
        make_plain(event_bus, vec![ScriptedReply::Text("ok".into())])?;
    let repo = working_dir.join("checkout");
    init_repo_with_origin(&repo, url);
    let session = processor.session_manager.create_session(repo)?;
    processor
        .process_message(
            &session.id,
            "hi",
            &make_agent(),
            Arc::new(AtomicBool::new(false)),
        )
        .await?;
    let requests = captured_requests(&captured);
    assert!(!requests.is_empty(), "the turn reaches the model");
    Ok(requests[0].tools.iter().map(|t| t.name.clone()).collect())
}

/// A checkout whose `origin` is GitHub is offered the GitHub tools and none of
/// the GitLab ones.
#[tokio::test]
async fn github_checkout_offers_only_github_forge_tools() -> Result<()> {
    let names = turn_tool_names_with_origin("git@github.com:acme/app.git").await?;
    assert!(
        names.iter().any(|n| n == "github_list_issues"),
        "the GitHub tools are offered: {names:?}"
    );
    assert!(
        !names.iter().any(|n| n.starts_with("gitlab_")),
        "the GitLab tools are withheld: {names:?}"
    );
    assert!(
        names.iter().any(|n| n == "read"),
        "non-forge tools are unaffected: {names:?}"
    );
    Ok(())
}

/// A checkout whose `origin` is GitLab is offered the GitLab tools and none of
/// the repository-dependent GitHub ones.
#[tokio::test]
async fn gitlab_checkout_offers_only_gitlab_forge_tools() -> Result<()> {
    let names = turn_tool_names_with_origin("git@gitlab.com:acme/app.git").await?;
    assert!(
        names.iter().any(|n| n == "gitlab_list_issues"),
        "the GitLab tools are offered: {names:?}"
    );
    assert!(
        !names.iter().any(|n| n.starts_with("github_")
            && n != "github_reply_review_thread"
            && n != "github_resolve_review_thread"),
        "the repository-dependent GitHub tools are withheld: {names:?}"
    );
    Ok(())
}

/// A checkout on a host that is neither GitHub nor GitLab is offered neither
/// forge family; only the repository-independent review-thread tools stay.
#[tokio::test]
async fn unknown_remote_checkout_offers_neither_forge_tool() -> Result<()> {
    let names = turn_tool_names_with_origin("https://example.invalid/acme/app.git").await?;
    let repo_dependent: Vec<&String> = names
        .iter()
        .filter(|n| {
            (n.starts_with("github_") || n.starts_with("gitlab_"))
                && *n != "github_reply_review_thread"
                && *n != "github_resolve_review_thread"
        })
        .collect();
    assert!(
        repo_dependent.is_empty(),
        "neither forge family is offered: {repo_dependent:?}"
    );
    assert!(
        names.iter().any(|n| n == "github_reply_review_thread")
            && names.iter().any(|n| n == "github_resolve_review_thread"),
        "the repository-independent review-thread tools stay: {names:?}"
    );
    assert!(
        names.iter().any(|n| n == "read"),
        "non-forge tools are unaffected: {names:?}"
    );
    Ok(())
}

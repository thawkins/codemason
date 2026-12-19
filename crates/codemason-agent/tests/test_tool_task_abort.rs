//! A tool call's task is aborted with the turn that awaits it (PR #172 review).
//!
//! `stop_runtime` aborts a teammate's agent loop when its team is closed, but
//! the loop runs each tool call in a task of its own. A dropped `JoinHandle`
//! detaches its task, so the tool kept running - and changing the repository -
//! with no owner. The loop now holds an abort-on-drop guard wherever it awaits
//! the handle.

#[path = "support/processor_fixture.rs"]
mod processor_fixture;

use std::collections::HashMap;
use std::pin::Pin;
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};

use anyhow::Result;
use async_trait::async_trait;
use codemason_agent::agent::{AgentInfo, ModelRef};
use codemason_agent::event::EventBus;
use codemason_agent::llm::{ChatRequest, LlmClient, LlmFinishReason, StreamEvent};
use codemason_agent::permission::PermissionChecker;
use codemason_agent::provider::{ModelInfo, Provider, ProviderRegistry};
use codemason_agent::session::SessionManager;
use codemason_agent::session::processor::SessionProcessor;
use codemason_agent::storage::Storage;
use codemason_agent::tool::{Tool, ToolContext, ToolOutput, create_default_registry};
use codemason_config::{Capabilities, Config as CodemasonConfig, Cost, StreamConfig};
use futures::stream;
use serde_json::{Value, json};

const PROBE: &str = "slow_probe";

/// Sets its flag when dropped: the probe's future was torn down.
struct DropFlag(Arc<AtomicBool>);
impl Drop for DropFlag {
    fn drop(&mut self) {
        self.0.store(true, Ordering::SeqCst);
    }
}

/// A tool that reports it started, then waits far longer than any test.
struct SlowProbe {
    started: Arc<AtomicBool>,
    dropped: Arc<AtomicBool>,
}

#[async_trait]
impl Tool for SlowProbe {
    fn name(&self) -> &str {
        PROBE
    }

    fn description(&self) -> &'static str {
        "abort-on-drop probe"
    }

    fn parameters_schema(&self) -> Value {
        json!({ "type": "object", "properties": {} })
    }

    fn permission_category(&self) -> &'static str {
        "read"
    }

    async fn execute(&self, _input: Value, _ctx: &ToolContext) -> Result<ToolOutput> {
        let _flag = DropFlag(Arc::clone(&self.dropped));
        self.started.store(true, Ordering::SeqCst);
        tokio::time::sleep(std::time::Duration::from_secs(600)).await;
        Ok(ToolOutput {
            content: "finished".to_string(),
            metadata: None,
        })
    }
}

/// Answers the first request with one call to the probe.
struct ScriptedClient;

#[async_trait]
impl LlmClient for ScriptedClient {
    async fn chat(
        &self,
        _request: ChatRequest,
    ) -> Result<Pin<Box<dyn futures::Stream<Item = StreamEvent> + Send>>> {
        Ok(Box::pin(stream::iter(vec![
            StreamEvent::ToolCallStart {
                id: "call_1".to_string(),
                name: PROBE.to_string(),
            },
            StreamEvent::ToolCallDelta {
                id: "call_1".to_string(),
                args_json: "{}".to_string(),
            },
            StreamEvent::ToolCallEnd {
                id: "call_1".to_string(),
            },
            StreamEvent::Finish {
                reason: LlmFinishReason::ToolUse,
            },
        ])))
    }
}

struct ScriptedProvider;

#[async_trait]
impl Provider for ScriptedProvider {
    fn id(&self) -> &'static str {
        "ollama"
    }

    fn name(&self) -> &'static str {
        "abort probe provider"
    }

    fn default_models(&self) -> Vec<ModelInfo> {
        vec![ModelInfo {
            id: "abort-probe".to_string(),
            provider_id: "ollama".to_string(),
            name: "Probe".to_string(),
            cost: Cost {
                input: 0.0,
                output: 0.0,
            },
            capabilities: Capabilities {
                reasoning: false,
                streaming: true,
                vision: false,
                tool_use: true,
                thinking_levels: vec![],
            },
            context_window: 32_000,
            max_output: Some(4_096),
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
        _options: &HashMap<String, Value>,
    ) -> Result<Box<dyn LlmClient>> {
        Ok(Box::new(ScriptedClient))
    }
}

/// A processor over an in-memory store whose registry also holds `probe`.
fn make_processor(probe: SlowProbe) -> SessionProcessor {
    let mut provider_registry = ProviderRegistry::new();
    provider_registry.register(Box::new(ScriptedProvider));
    let registry = create_default_registry();
    registry.register(Arc::new(probe));

    let event_bus = Arc::new(EventBus::new(1024));
    let storage = Arc::new(Storage::open_in_memory().expect("in-memory storage"));
    storage
        .set_provider_auth("ollama", "abort-probe-key")
        .expect("provider credential stored");
    let session_manager = Arc::new(SessionManager::new(storage, event_bus.clone()));

    {
        let mut processor = processor_fixture::processor(
            session_manager,
            Arc::new(provider_registry),
            Arc::new(registry),
            Arc::new(parking_lot::RwLock::new(PermissionChecker::new(vec![]))),
            event_bus,
            Some(CodemasonConfig::default()),
        );
        processor.stream_config = StreamConfig {
            max_retries: 0,
            retry_backoff_secs: 0,
            ..Default::default()
        };
        processor.auto_approve = true;
        processor
    }
}

#[tokio::test]
async fn test_tool_task_is_aborted_with_its_turn() {
    let dir = crate::test_temp_dir().expect("session dir");
    let started = Arc::new(AtomicBool::new(false));
    let dropped = Arc::new(AtomicBool::new(false));
    let processor = Arc::new(make_processor(SlowProbe {
        started: Arc::clone(&started),
        dropped: Arc::clone(&dropped),
    }));
    let session = processor
        .session_manager
        .create_session(dir.path().to_path_buf())
        .expect("session created");
    let mut agent = AgentInfo::new("general", "General");
    agent.model = Some(ModelRef {
        provider_id: "ollama".to_string(),
        model_id: "abort-probe".to_string(),
    });

    let turn = tokio::spawn({
        let processor = Arc::clone(&processor);
        async move {
            let _ = Box::pin(processor.process_message(
                &session.id,
                "run the probe",
                &agent,
                Arc::new(AtomicBool::new(false)),
            ))
            .await;
        }
    });
    for _ in 0..500 {
        if started.load(Ordering::SeqCst) {
            break;
        }
        tokio::time::sleep(std::time::Duration::from_millis(10)).await;
    }
    assert!(started.load(Ordering::SeqCst), "the probe never ran");

    // What `stop_runtime` does to a teammate's loop.
    turn.abort();
    for _ in 0..200 {
        if dropped.load(Ordering::SeqCst) {
            break;
        }
        tokio::time::sleep(std::time::Duration::from_millis(10)).await;
    }
    assert!(
        dropped.load(Ordering::SeqCst),
        "the tool kept running after its turn was aborted"
    );
}

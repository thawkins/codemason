//! Tests for the lazy-load fail-open path (spec `metatoolspec` FR-014).
//!
//! When the lazy machinery cannot resolve a session's advertised set, the turn
//! still runs: it sends the full filtered registry (the `off` behaviour) and
//! emits exactly one notice on that session naming the failure and the
//! fallback. The notice is deduplicated per session per epoch.

#![allow(unsafe_code)]

#[path = "support/processor_fixture.rs"]
mod processor_fixture;

use std::collections::HashMap;
use std::pin::Pin;
use std::sync::Arc;
use std::sync::Mutex;
use std::sync::atomic::AtomicBool;

use anyhow::Result;
use codemason_agent::agent::{AgentInfo, ModelRef};
use codemason_agent::event::{Event, EventBus};
use codemason_agent::llm::{ChatRequest, LlmClient, LlmFinishReason, StreamEvent};
use codemason_agent::permission::PermissionChecker;
use codemason_agent::provider::{ModelInfo, Provider, ProviderRegistry};
use codemason_agent::session::SessionManager;
use codemason_agent::session::processor::SessionProcessor;
use codemason_agent::storage::Storage;
use codemason_agent::tool::create_default_registry;
use codemason_agent::tool::lazy_load::{
    self, CODEINDEX_BUNDLE_NAME, CORE_TOOLS, EpochReason, META_TOOLS, ToolCatalogue,
};
use codemason_config::{Capabilities, Config as CodemasonConfig, Cost, LazyLoadMode};
use futures::stream;

/// Puts the process-wide lazy mode where a test wants it and restores `off` on
/// drop.
struct LazyMode;

impl LazyMode {
    fn on() -> Self {
        codemason_config::tools_lazy_load::set_mode(LazyLoadMode::On);
        Self
    }
}

impl Drop for LazyMode {
    fn drop(&mut self) {
        codemason_config::tools_lazy_load::set_mode(LazyLoadMode::Off);
    }
}

/// Disarms the injected lazy-resolution failure on drop, so a panicking test
/// cannot leak the failure into another test in the same process.
struct FailGuard;

impl Drop for FailGuard {
    fn drop(&mut self) {
        lazy_load::set_resolve_failure(None);
    }
}

#[derive(Clone)]
struct ScriptedProvider {
    captured: Arc<Mutex<Vec<ChatRequest>>>,
}

struct ScriptedClient {
    captured: Arc<Mutex<Vec<ChatRequest>>>,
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
        let events: [StreamEvent; 2] = [
            StreamEvent::TextDelta {
                text: "done".to_string(),
            },
            StreamEvent::Finish {
                reason: LlmFinishReason::Stop,
            },
        ];
        Ok(Box::pin(stream::iter(events)))
    }
}

#[async_trait::async_trait]
impl Provider for ScriptedProvider {
    fn id(&self) -> &'static str {
        "ollama"
    }

    fn name(&self) -> &'static str {
        "Scripted Provider"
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
                vision: false,
                tool_use: true,
                thinking_levels: vec![],
                reasoning: false,
                streaming: true,
            },
            context_window: 128_000,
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
            captured: Arc::clone(&self.captured),
        }))
    }
}

/// A processor over the default registry whose provider records each request,
/// with the event receiver so the notice can be read.
fn make_processor() -> (
    SessionProcessor,
    tempfile::TempDir,
    Arc<Mutex<Vec<ChatRequest>>>,
    tokio::sync::broadcast::Receiver<Event>,
) {
    let captured = Arc::new(Mutex::new(Vec::new()));
    let event_bus = Arc::new(EventBus::new(256));
    let rx = event_bus.subscribe();
    let mut provider_registry = ProviderRegistry::new();
    provider_registry.register(Box::new(ScriptedProvider {
        captured: Arc::clone(&captured),
    }));
    let storage = Arc::new(Storage::open_in_memory().expect("in-memory storage"));
    let session_manager = Arc::new(SessionManager::new(storage, event_bus.clone()));
    let config: CodemasonConfig = serde_json::from_str("{}").expect("valid config JSON");
    let mut processor = processor_fixture::processor(
        session_manager,
        Arc::new(provider_registry),
        Arc::new(create_default_registry()),
        Arc::new(parking_lot::RwLock::new(PermissionChecker::new(vec![]))),
        event_bus,
        Some(config),
    );
    processor.stream_config = codemason_agent::StreamConfig {
        max_retries: 0,
        retry_backoff_secs: 0,
        ..Default::default()
    };
    let tmp = crate::test_temp_dir().expect("tempdir");
    (processor, tmp, captured, rx)
}

fn make_agent() -> AgentInfo {
    let mut agent = AgentInfo::new("general", "General");
    agent.model = Some(ModelRef {
        provider_id: "ollama".to_string(),
        model_id: "qwen3:latest".to_string(),
    });
    agent
}

/// A fresh GitHub checkout under `dir`.
fn github_checkout(dir: &std::path::Path) {
    let run = |args: &[&str]| {
        let out = std::process::Command::new("git")
            .args(args)
            .current_dir(dir)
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
    run(&["remote", "add", "origin", "git@github.com:acme/app.git"]);
}

fn base_names() -> Vec<String> {
    let registry = create_default_registry();
    let catalogue = ToolCatalogue::build(&registry);
    let mut names: Vec<String> = CORE_TOOLS.iter().map(|name| (*name).to_string()).collect();
    names.extend(META_TOOLS.iter().map(|name| (*name).to_string()));
    // `code_index.enabled` defaults to true, so the codeindex bundle is sent
    // with the base set.
    if let Some(bundle) = catalogue.get(CODEINDEX_BUNDLE_NAME) {
        names.extend(bundle.tools.iter().cloned());
    }
    names.sort();
    names
}

/// Drain every `AgentNotice` message currently on `rx`.
fn take_notices(rx: &mut tokio::sync::broadcast::Receiver<Event>) -> Vec<String> {
    let mut notices = Vec::new();
    while let Ok(event) = rx.try_recv() {
        if let Event::AgentNotice { message, .. } = event {
            notices.push(message);
        }
    }
    notices
}

fn tool_names(request: &ChatRequest) -> Vec<String> {
    request
        .tools
        .iter()
        .map(|definition| definition.name.clone())
        .collect()
}

#[tokio::test]
#[serial_test::serial]
async fn test_lazy_failure_falls_back_to_the_eager_array_with_one_warning() {
    let _mode = LazyMode::on();
    let _guard = FailGuard;
    lazy_load::set_resolve_failure(Some("the bundle catalogue could not be built"));

    let (processor, tmp, captured, mut rx) = make_processor();
    let checkout = tmp.path().join("checkout");
    github_checkout(&checkout);
    let session = processor
        .session_manager
        .create_session(checkout)
        .expect("session created");

    // The turn must not fail: it falls back to the eager array.
    processor
        .process_message(
            &session.id,
            "hello",
            &make_agent(),
            Arc::new(AtomicBool::new(false)),
        )
        .await
        .expect("a lazy-resolution failure must not abort the turn");

    let requests = captured.lock().expect("captured").clone();
    assert_eq!(requests.len(), 1);
    let expected: Vec<String> = create_default_registry()
        .list()
        .into_iter()
        .filter(|name| !name.starts_with("gitlab_"))
        .collect();
    assert_eq!(
        tool_names(&requests[0]),
        expected,
        "a resolution failure sends the full filtered registry (the off behaviour, FR-014)"
    );
    let system = requests[0].system.as_deref().unwrap_or_default();
    assert!(
        !system.contains("## Deferred Tools"),
        "the prompt falls back to the eager tool reference with no manifest"
    );

    let notices = take_notices(&mut rx);
    assert_eq!(
        notices.len(),
        1,
        "exactly one warning line names the failure and the fallback: {notices:?}"
    );
    let notice = &notices[0];
    assert!(
        notice.contains("could not resolve") && notice.contains("eager"),
        "the notice says what failed and that the session fell back to the eager tool set: {notice}"
    );
    assert!(
        notice.contains("the bundle catalogue could not be built"),
        "the notice names the failure: {notice}"
    );

    // A second turn in the same epoch still falls back, without a second notice.
    processor
        .process_message(
            &session.id,
            "again",
            &make_agent(),
            Arc::new(AtomicBool::new(false)),
        )
        .await
        .expect("the second turn succeeds");
    let requests = captured.lock().expect("captured").clone();
    assert_eq!(
        tool_names(&requests[1]),
        expected,
        "the fallback holds on the next turn while the failure persists"
    );
    let repeat_notices = take_notices(&mut rx);
    assert_eq!(
        repeat_notices.len(),
        0,
        "the notice is deduplicated per session per epoch: {repeat_notices:?}"
    );

    // Once the failure clears, a new epoch (started here by the reset) defers
    // again and its first failure would warn once more.
    lazy_load::set_resolve_failure(None);
    processor.reset_epoch(&session.id, EpochReason::Refresh);
    processor
        .process_message(
            &session.id,
            "recovered",
            &make_agent(),
            Arc::new(AtomicBool::new(false)),
        )
        .await
        .expect("the recovered turn succeeds");
    let requests = captured.lock().expect("captured").clone();
    assert_eq!(
        tool_names(&requests[2]),
        base_names(),
        "lazy loading resumes once the failure clears"
    );
    let recovered_notices = take_notices(&mut rx);
    assert_eq!(
        recovered_notices.len(),
        0,
        "a recovered turn emits no fallback notice: {recovered_notices:?}"
    );
}

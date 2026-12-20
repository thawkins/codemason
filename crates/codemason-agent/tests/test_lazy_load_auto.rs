//! Tests for the `auto` lazy-load decision (spec `metatoolspec` FR-013).
//!
//! `auto` measures the deferred definitions (`bytes / 4` tokens) against
//! `auto_threshold_percent` of the model's context window and decides once per
//! session: defer when the estimate exceeds the threshold, keep the eager array
//! otherwise. The decision is frozen for the session.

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
use codemason_agent::event::EventBus;
use codemason_agent::llm::{ChatRequest, LlmClient, LlmFinishReason, StreamEvent};
use codemason_agent::permission::PermissionChecker;
use codemason_agent::provider::{ModelInfo, Provider, ProviderRegistry};
use codemason_agent::session::SessionManager;
use codemason_agent::session::history::estimate_tool_definition_bytes;
use codemason_agent::session::processor::SessionProcessor;
use codemason_agent::storage::Storage;
use codemason_agent::tool::lazy_load::{
    AdoptedSetStore, CODEINDEX_BUNDLE_NAME, CORE_TOOLS, EpochReason, META_TOOLS, ToolCatalogue,
};
use codemason_agent::tool::{ToolRegistry, create_default_registry};
use codemason_config::{Capabilities, Config as CodemasonConfig, Cost, LazyLoadMode};
use futures::stream;

/// Puts the process-wide lazy mode where a test wants it and restores `off` on
/// drop.
struct LazyMode;

impl LazyMode {
    fn auto() -> Self {
        codemason_config::tools_lazy_load::set_mode(LazyLoadMode::Auto);
        Self
    }
}

impl Drop for LazyMode {
    fn drop(&mut self) {
        codemason_config::tools_lazy_load::set_mode(LazyLoadMode::Off);
    }
}

#[derive(Clone)]
struct ScriptedProvider {
    captured: Arc<Mutex<Vec<ChatRequest>>>,
    context_window: usize,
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
            captured: Arc::clone(&self.captured),
        }))
    }
}

/// A processor over `registry` with `config` and a provider whose model has
/// `context_window`.
fn make_processor(
    config: CodemasonConfig,
    context_window: usize,
    registry: Arc<ToolRegistry>,
) -> (
    SessionProcessor,
    tempfile::TempDir,
    Arc<Mutex<Vec<ChatRequest>>>,
) {
    let captured = Arc::new(Mutex::new(Vec::new()));
    let event_bus = Arc::new(EventBus::new(256));
    let mut provider_registry = ProviderRegistry::new();
    provider_registry.register(Box::new(ScriptedProvider {
        captured: Arc::clone(&captured),
        context_window,
    }));
    let storage = Arc::new(Storage::open_in_memory().expect("in-memory storage"));
    let session_manager = Arc::new(SessionManager::new(storage, event_bus.clone()));
    let mut processor = processor_fixture::processor(
        session_manager,
        Arc::new(provider_registry),
        registry,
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
    (processor, tmp, captured)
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

/// The base set's tool names, sorted.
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

/// The deferred-token estimate for the default registry on a GitHub checkout -
/// the same split and byte estimate the `auto` decision uses.
fn deferred_tokens_on_default_registry() -> u64 {
    let registry = create_default_registry();
    let base: std::collections::HashSet<String> = base_names().into_iter().collect();
    let deferred: Vec<_> = registry
        .definitions()
        .iter()
        .filter(|d| !d.name.starts_with("gitlab_") && !base.contains(&d.name))
        .cloned()
        .collect();
    estimate_tool_definition_bytes(&deferred) / 4
}

fn tool_names(request: &ChatRequest) -> Vec<String> {
    request
        .tools
        .iter()
        .map(|definition| definition.name.clone())
        .collect()
}

fn auto_config() -> CodemasonConfig {
    serde_json::from_str(r#"{"tools":{"lazy_load":{"mode":"auto","auto_threshold_percent":10}}}"#)
        .expect("valid config JSON")
}

#[tokio::test]
#[serial_test::serial]
async fn test_auto_defers_on_a_32k_window() {
    let _mode = LazyMode::auto();
    let deferred = deferred_tokens_on_default_registry();
    assert!(
        deferred > 3_276,
        "the default registry's deferred definitions must exceed 10% of a 32K window \
         (got {deferred} tokens)"
    );
    let (processor, tmp, captured) =
        make_processor(auto_config(), 32_768, Arc::new(create_default_registry()));
    let checkout = tmp.path().join("checkout");
    github_checkout(&checkout);
    let session = processor
        .session_manager
        .create_session(checkout)
        .expect("session created");

    processor
        .process_message(
            &session.id,
            "hello",
            &make_agent(),
            Arc::new(AtomicBool::new(false)),
        )
        .await
        .expect("the turn succeeds");

    let requests = captured.lock().expect("captured").clone();
    assert_eq!(
        tool_names(&requests[0]),
        base_names(),
        "auto defers on a 32K window: the request carries the base set only (FR-013)"
    );
    assert_eq!(
        processor.adopted_sets().auto_decision(&session.id),
        Some(true),
        "the deferral decision is recorded for the session"
    );
}

#[tokio::test]
#[serial_test::serial]
async fn test_auto_does_not_defer_at_a_100_percent_threshold() {
    let _mode = LazyMode::auto();
    let config: CodemasonConfig = serde_json::from_str(
        r#"{"tools":{"lazy_load":{"mode":"auto","auto_threshold_percent":100}}}"#,
    )
    .expect("valid config JSON");
    let (processor, tmp, captured) =
        make_processor(config, 128_000, Arc::new(create_default_registry()));
    let checkout = tmp.path().join("checkout");
    github_checkout(&checkout);
    let session = processor
        .session_manager
        .create_session(checkout)
        .expect("session created");

    processor
        .process_message(
            &session.id,
            "hello",
            &make_agent(),
            Arc::new(AtomicBool::new(false)),
        )
        .await
        .expect("the turn succeeds");

    let requests = captured.lock().expect("captured").clone();
    let expected: Vec<String> = create_default_registry()
        .list()
        .into_iter()
        .filter(|name| !name.starts_with("gitlab_"))
        .collect();
    assert_eq!(
        tool_names(&requests[0]),
        expected,
        "with a 100% threshold the deferred estimate cannot exceed the window, so the eager array is sent"
    );
    assert_eq!(
        processor.adopted_sets().auto_decision(&session.id),
        Some(false)
    );
    assert!(
        processor.adopted_sets().get(&session.id).is_none(),
        "an eager auto session keeps no adopted set"
    );
}

#[tokio::test]
#[serial_test::serial]
async fn test_auto_does_not_defer_for_a_small_catalogue_on_a_large_window() {
    let _mode = LazyMode::auto();
    // A tiny registry: the base set plus one small deferred tool.
    let registry = create_default_registry();
    let keep = ["read", "tool_search", "load_tools", "calculator"];
    let drop: Vec<String> = registry
        .list()
        .into_iter()
        .filter(|name| !keep.contains(&name.as_str()))
        .collect();
    registry.remove_all(&drop);
    let (processor, tmp, captured) = make_processor(auto_config(), 128_000, Arc::new(registry));
    let checkout = tmp.path().join("checkout");
    github_checkout(&checkout);
    let session = processor
        .session_manager
        .create_session(checkout)
        .expect("session created");

    processor
        .process_message(
            &session.id,
            "hello",
            &make_agent(),
            Arc::new(AtomicBool::new(false)),
        )
        .await
        .expect("the turn succeeds");

    let requests = captured.lock().expect("captured").clone();
    let mut expected = vec![
        "read".to_string(),
        "tool_search".to_string(),
        "load_tools".to_string(),
        "calculator".to_string(),
    ];
    expected.sort();
    assert_eq!(
        tool_names(&requests[0]),
        expected,
        "a tiny catalogue on a large window stays eager"
    );
    assert_eq!(
        processor.adopted_sets().auto_decision(&session.id),
        Some(false)
    );
}

#[tokio::test]
#[serial_test::serial]
async fn test_the_auto_decision_is_stable_across_turns_and_an_epoch_reset() {
    let _mode = LazyMode::auto();
    let (processor, tmp, captured) =
        make_processor(auto_config(), 32_768, Arc::new(create_default_registry()));
    let checkout = tmp.path().join("checkout");
    github_checkout(&checkout);
    let session = processor
        .session_manager
        .create_session(checkout)
        .expect("session created");

    processor
        .process_message(
            &session.id,
            "first",
            &make_agent(),
            Arc::new(AtomicBool::new(false)),
        )
        .await
        .expect("the first turn succeeds");
    processor.reset_epoch(&session.id, EpochReason::Refresh);
    assert_eq!(
        processor.adopted_sets().auto_decision(&session.id),
        Some(true),
        "an epoch reset keeps the session's auto decision"
    );
    processor
        .process_message(
            &session.id,
            "second",
            &make_agent(),
            Arc::new(AtomicBool::new(false)),
        )
        .await
        .expect("the second turn succeeds");

    let requests = captured.lock().expect("captured").clone();
    assert_eq!(requests.len(), 2);
    for request in &requests {
        assert_eq!(
            tool_names(request),
            base_names(),
            "the session keeps deferring on every later turn"
        );
    }
}

#[test]
fn test_the_first_auto_decision_for_a_session_wins() {
    let store = AdoptedSetStore::new();
    assert_eq!(store.auto_decision("s1"), None);
    assert!(store.set_auto_decision("s1", true));
    assert!(!store.set_auto_decision("s1", false));
    assert_eq!(
        store.auto_decision("s1"),
        Some(true),
        "a session cannot flip its decision once taken"
    );
    assert!(store.set_auto_decision("s2", false));
    assert_eq!(store.auto_decision("s2"), Some(false));

    store.remove_set("s1");
    assert_eq!(
        store.auto_decision("s1"),
        Some(true),
        "dropping the set keeps the decision"
    );
    store.clear();
    assert_eq!(store.auto_decision("s1"), None);
}

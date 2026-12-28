//! Tests for the lazy-load assembly of the outbound tool array (spec
//! `metatoolspec` FR-003, FR-008, FR-012).
//!
//! Drives one real turn through a scripted provider and inspects the tool
//! definitions of the `ChatRequest` that left the process:
//!
//! - lazy mode `off` sends the full filtered registry, unchanged (FR-012);
//! - lazy mode `on` sends exactly the adopted set's base set (FR-003);
//! - with a bundle loaded, the array is the base set followed by the loaded
//!   block, in that order (FR-003, FR-008).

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
use codemason_agent::session::processor::SessionProcessor;
use codemason_agent::storage::Storage;
use codemason_agent::tool::create_default_registry;
use codemason_agent::tool::lazy_load::{
    AdoptedSet, CODEINDEX_BUNDLE_NAME, CORE_TOOLS, EpochReason, META_TOOLS, ToolCatalogue,
};
use codemason_config::{Capabilities, Config as CodemasonConfig, Cost, LazyLoadMode};
use futures::stream;

/// Puts the process-wide lazy mode where a test wants it and restores `off` on
/// drop. The mode is a process global, so the tests using it are `#[serial]`.
struct LazyMode;

impl LazyMode {
    fn on() -> Self {
        codemason_config::tools_lazy_load::set_mode(LazyLoadMode::On);
        Self
    }

    fn off() -> Self {
        codemason_config::tools_lazy_load::set_mode(LazyLoadMode::Off);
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

/// A processor over the default registry whose provider records each request.
fn make_processor() -> (
    SessionProcessor,
    tempfile::TempDir,
    Arc<Mutex<Vec<ChatRequest>>>,
) {
    let config: CodemasonConfig = serde_json::from_str("{}").expect("valid config JSON");
    make_processor_with(config)
}

/// A processor over the default registry with `config` and a scripted provider.
fn make_processor_with(
    config: CodemasonConfig,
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
    }));
    let storage = Arc::new(Storage::open_in_memory().expect("in-memory storage"));
    let session_manager = Arc::new(SessionManager::new(storage, event_bus.clone()));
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

/// A fresh GitHub checkout under `dir`, so the forge filter keeps the GitHub
/// tools and withholds the GitLab ones.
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

/// The base set's tool names, sorted: the core tools and the two meta-tools.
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

#[tokio::test]
#[serial_test::serial]
async fn test_off_mode_outbound_array_is_the_full_filtered_registry() {
    let _mode = LazyMode::off();
    let (processor, tmp, captured) = make_processor();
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
    assert_eq!(requests.len(), 1, "one request for a one-step turn");
    let sent: Vec<String> = requests[0]
        .tools
        .iter()
        .map(|definition| definition.name.clone())
        .collect();

    let expected: Vec<String> = create_default_registry()
        .list()
        .into_iter()
        .filter(|name| !name.starts_with("gitlab_"))
        .collect();
    assert_eq!(
        sent, expected,
        "with lazy mode off the outbound array is the full filtered registry (FR-012)"
    );
    assert!(sent.contains(&"git_status".to_string()));
    assert!(sent.contains(&"TaskList".to_string()));
}

#[tokio::test]
#[serial_test::serial]
async fn test_on_mode_without_loads_advertises_only_the_base_set() {
    let _mode = LazyMode::on();
    let (processor, tmp, captured) = make_processor();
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
    assert_eq!(requests.len(), 1);
    let sent: Vec<String> = requests[0]
        .tools
        .iter()
        .map(|definition| definition.name.clone())
        .collect();

    let expected = base_names();
    assert_eq!(
        sent, expected,
        "with lazy mode on and nothing loaded the outbound array is the base set only (FR-003)"
    );
    assert!(!sent.contains(&"git_status".to_string()));
    assert!(!sent.contains(&"TaskList".to_string()));
}

#[tokio::test]
#[serial_test::serial]
async fn test_on_mode_outbound_array_ends_with_the_loaded_block() {
    let _mode = LazyMode::on();
    let (processor, tmp, captured) = make_processor();
    let checkout = tmp.path().join("checkout");
    github_checkout(&checkout);
    let session = processor
        .session_manager
        .create_session(checkout)
        .expect("session created");

    // Install an adopted set for the session with the git bundle loaded.
    let registry = Arc::clone(&processor.tool_registry);
    let mut set = AdoptedSet::new(
        1,
        EpochReason::SessionStart,
        registry.definitions(),
        Arc::new(ToolCatalogue::build(&registry)),
        &[],
        &[],
    );
    let git = set
        .catalogue()
        .get("git")
        .expect("git bundle")
        .tools
        .clone();
    assert_eq!(set.append("git", git.clone()).len(), 19);
    let base: Vec<String> = set.base().to_vec();
    registry.adopted_sets().install(&session.id, set);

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
    assert_eq!(requests.len(), 1);
    let sent: Vec<String> = requests[0]
        .tools
        .iter()
        .map(|definition| definition.name.clone())
        .collect();

    assert_eq!(
        &sent[..base.len()],
        base.as_slice(),
        "the array begins with the base set, in registry-name order"
    );
    assert_eq!(
        &sent[base.len()..],
        git.as_slice(),
        "the loaded bundle is appended as one contiguous, name-sorted block (FR-003, FR-008)"
    );
    assert!(sent.contains(&"git_status".to_string()));
    assert!(!sent.contains(&"gitlab_list_issues".to_string()));
}

#[tokio::test]
#[serial_test::serial]
async fn test_on_mode_outbound_array_drops_a_tool_unregistered_mid_epoch() {
    let _mode = LazyMode::on();
    let (processor, tmp, captured) = make_processor();
    let checkout = tmp.path().join("checkout");
    github_checkout(&checkout);
    let session = processor
        .session_manager
        .create_session(checkout)
        .expect("session created");

    let registry = Arc::clone(&processor.tool_registry);
    let mut set = AdoptedSet::new(
        1,
        EpochReason::SessionStart,
        registry.definitions(),
        Arc::new(ToolCatalogue::build(&registry)),
        &[],
        &[],
    );
    let git = set
        .catalogue()
        .get("git")
        .expect("git bundle")
        .tools
        .clone();
    assert_eq!(set.append("git", git.clone()).len(), 19);
    let base: Vec<String> = set.base().to_vec();
    registry.adopted_sets().install(&session.id, set);

    // The git bundle was loaded, then its `git_status` registration went away
    // (an MCP server disconnecting, modelled on a built-in tool).
    registry.remove_all(&["git_status".to_string()]);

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
    assert_eq!(requests.len(), 1);
    let sent: Vec<String> = requests[0]
        .tools
        .iter()
        .map(|definition| definition.name.clone())
        .collect();

    let expected_git: Vec<String> = git
        .iter()
        .filter(|name| name.as_str() != "git_status")
        .cloned()
        .collect();
    assert_eq!(
        &sent[..base.len()],
        base.as_slice(),
        "the base set is unchanged"
    );
    assert_eq!(
        &sent[base.len()..],
        expected_git.as_slice(),
        "the next request omits only the unregistered entry; the rest of the loaded block keeps its order"
    );
    assert!(!sent.contains(&"git_status".to_string()));
    assert!(sent.contains(&"git_log".to_string()));
    assert_eq!(
        registry
            .adopted_sets()
            .get(&session.id)
            .expect("set")
            .names()
            .len(),
        base.len() + git.len(),
        "the adopted set keeps the unregistered tool's position for a reconnect"
    );
}

#[tokio::test]
#[serial_test::serial]
async fn test_on_mode_system_prompt_is_identical_across_a_load() {
    let _mode = LazyMode::on();
    let (processor, tmp, captured) = make_processor();
    let checkout = tmp.path().join("checkout");
    github_checkout(&checkout);
    let session = processor
        .session_manager
        .create_session(checkout)
        .expect("session created");

    // Turn 1: the epoch starts; the system prompt carries the deferred
    // manifest for the base set.
    processor
        .process_message(
            &session.id,
            "hello",
            &make_agent(),
            Arc::new(AtomicBool::new(false)),
        )
        .await
        .expect("the first turn succeeds");

    // Load the git bundle into the session's adopted set (as `load_tools`
    // would).
    let set = processor
        .adopted_sets()
        .get(&session.id)
        .expect("the first turn started the epoch");
    let git = set
        .catalogue()
        .get("git")
        .expect("git bundle")
        .tools
        .clone();
    processor
        .adopted_sets()
        .append(&session.id, "git", git)
        .expect("the session has a set");

    // Turn 2: the wire array now carries the loaded bundle, the prompt does not
    // change (FR-009).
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
    assert_eq!(requests.len(), 2, "one request per turn");
    let system1 = requests[0].system.as_deref().unwrap_or_default();
    let system2 = requests[1].system.as_deref().unwrap_or_default();
    assert!(!system1.is_empty(), "the system prompt is sent on the wire");
    assert_eq!(
        system1, system2,
        "loading a bundle must not change the system prompt (FR-009)"
    );

    let manifest_start = system1
        .find("## Deferred Tools")
        .expect("the prompt carries the deferred manifest");
    let after_header = &system1[manifest_start + 1..];
    let manifest = match after_header.find("\n## ") {
        Some(end) => &after_header[..end],
        None => after_header,
    };
    assert!(
        manifest.contains("| Bundle | Tools |"),
        "the manifest is bundle-level: {manifest}"
    );
    assert!(
        manifest.contains("`git`"),
        "the manifest names the git bundle: {manifest}"
    );
    for name in [
        "git_status",
        "github_list_issues",
        "scheduled_add",
        "TaskList",
    ] {
        assert!(
            !manifest.contains(name),
            "manifest must name bundles only, found tool `{name}`: {manifest}"
        );
    }

    let names: Vec<String> = requests[1]
        .tools
        .iter()
        .map(|definition| definition.name.clone())
        .collect();
    assert!(
        names.contains(&"git_status".to_string()),
        "the load reached the wire array on the next turn: {names:?}"
    );
}

#[tokio::test]
#[serial_test::serial]
async fn test_always_load_pins_the_bundle_on_the_first_request() {
    let _mode = LazyMode::on();
    let config: CodemasonConfig =
        serde_json::from_str(r#"{"tools":{"lazy_load":{"always_load":["git"]}}}"#)
            .expect("valid config JSON");
    let (processor, tmp, captured) = make_processor_with(config);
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
    assert_eq!(requests.len(), 1);
    let sent: Vec<String> = requests[0]
        .tools
        .iter()
        .map(|definition| definition.name.clone())
        .collect();

    let git_count = processor
        .adopted_sets()
        .get(&session.id)
        .expect("set")
        .catalogue()
        .get("git")
        .expect("git bundle")
        .tools
        .len();
    assert!(
        sent.contains(&"git_status".to_string()),
        "a pinned bundle is advertised from the first request with no load_tools call: {sent:?}"
    );
    assert_eq!(
        sent.len(),
        base_names().len() + git_count,
        "the base set is the core set, the meta-tools and the pinned bundle"
    );
    assert!(
        sent.windows(2).all(|w| w[0] <= w[1]),
        "the pinned bundle keeps registry-name order in the base set: {sent:?}"
    );

    let set = processor.adopted_sets().get(&session.id).expect("set");
    assert_eq!(
        set.status_of("git_status"),
        Some(codemason_agent::tool::lazy_load::AdoptedStatus::Pinned),
        "a pinned tool is reported as pinned, not loaded"
    );
    assert!(set.loaded().is_empty(), "a pin is not a load block");
}

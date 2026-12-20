//! Byte-level tests for the lazy-load tool array (spec `metatoolspec` FR-003,
//! FR-008, FR-012, FR-016, NFR-001, NFR-002, task T-018).
//!
//! These are the byte-level invariants the feature rests on:
//!
//! - with lazy mode `off`, the request's serialised `tools` array is the eager
//!   filtered registry byte for byte (FR-012);
//! - a load appends a suffix and never changes the prefix - the next request's
//!   array begins byte-for-byte with the previous one (FR-008);
//! - a second load's prefix is the first load's whole array (FR-008);
//! - with nothing loaded between two steps, the array is byte-identical (NFR-002);
//! - the `on` array is at most a quarter of the eager definitions' bytes (NFR-001);
//! - an epoch reset rebuilds the array from scratch (FR-016).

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
use codemason_agent::event::EventBus;
use codemason_agent::llm::{ChatRequest, LlmClient, LlmFinishReason, StreamEvent};
use codemason_agent::permission::PermissionChecker;
use codemason_agent::project::RemoteKind;
use codemason_agent::provider::{ModelInfo, Provider, ProviderRegistry};
use codemason_agent::session::SessionManager;
use codemason_agent::session::history::estimate_tool_definition_bytes;
use codemason_agent::session::processor::SessionProcessor;
use codemason_agent::storage::Storage;
use codemason_agent::tool::lazy_load::{
    self, CODEINDEX_BUNDLE_NAME, CORE_TOOLS, EpochReason, META_TOOLS, ToolCatalogue,
};
use codemason_agent::tool::{alias_table::AliasTable, create_default_registry, filter_forge_tools};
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

#[derive(Clone, Debug)]
enum ScriptedReply {
    TextOnly(&'static str),
    ToolCall { name: &'static str, args: String },
}

#[derive(Clone)]
struct ScriptedProvider {
    replies: Arc<Mutex<Vec<ScriptedReply>>>,
    captured: Arc<Mutex<Vec<ChatRequest>>>,
    next_id: Arc<AtomicU32>,
}

struct ScriptedClient {
    replies: Arc<Mutex<Vec<ScriptedReply>>>,
    captured: Arc<Mutex<Vec<ChatRequest>>>,
    next_id: Arc<AtomicU32>,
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
        let reply = {
            let mut replies = self.replies.lock().expect("replies lock");
            if replies.len() > 1 {
                replies.remove(0)
            } else {
                replies.pop().unwrap_or(ScriptedReply::TextOnly("done"))
            }
        };
        match reply {
            ScriptedReply::TextOnly(text) => {
                let events: [StreamEvent; 2] = [
                    StreamEvent::TextDelta {
                        text: text.to_string(),
                    },
                    StreamEvent::Finish {
                        reason: LlmFinishReason::Stop,
                    },
                ];
                Ok(Box::pin(stream::iter(events)))
            }
            ScriptedReply::ToolCall { name, args } => {
                let id = format!("call_{}", self.next_id.fetch_add(1, Ordering::SeqCst));
                let events: [StreamEvent; 5] = [
                    StreamEvent::ToolCallStart {
                        id: id.clone(),
                        name: name.to_string(),
                    },
                    StreamEvent::ToolCallDelta {
                        id: id.clone(),
                        args_json: args,
                    },
                    StreamEvent::ToolCallEnd { id },
                    StreamEvent::Usage {
                        input_tokens: 10,
                        output_tokens: 5,
                    },
                    StreamEvent::Finish {
                        reason: LlmFinishReason::ToolUse,
                    },
                ];
                Ok(Box::pin(stream::iter(events)))
            }
        }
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
            replies: Arc::clone(&self.replies),
            captured: Arc::clone(&self.captured),
            next_id: Arc::clone(&self.next_id),
        }))
    }
}

/// A processor over the default registry whose provider replays `replies`.
fn make_processor(
    replies: Vec<ScriptedReply>,
) -> (
    SessionProcessor,
    tempfile::TempDir,
    Arc<Mutex<Vec<ChatRequest>>>,
) {
    let captured = Arc::new(Mutex::new(Vec::new()));
    let event_bus = Arc::new(EventBus::new(256));
    let mut provider_registry = ProviderRegistry::new();
    provider_registry.register(Box::new(ScriptedProvider {
        replies: Arc::new(Mutex::new(replies)),
        captured: Arc::clone(&captured),
        next_id: Arc::new(AtomicU32::new(0)),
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

/// The base set's names, sorted.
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

/// The JSON bytes of a request's `tools` array.
fn tools_json(request: &ChatRequest) -> String {
    serde_json::to_string(&*request.tools).expect("serialise tools")
}

/// Run one turn of `text` and return the request count before it, so the
/// caller can index the request it produced.
async fn run_turn(
    processor: &SessionProcessor,
    session_id: &str,
    text: &'static str,
    captured: &Arc<Mutex<Vec<ChatRequest>>>,
) -> usize {
    let before = captured.lock().expect("captured").len();
    processor
        .process_message(
            session_id,
            text,
            &make_agent(),
            Arc::new(AtomicBool::new(false)),
        )
        .await
        .expect("the turn succeeds");
    before
}

// ---------------------------------------------------------------------------
// FR-012: off is the eager array byte for byte
// ---------------------------------------------------------------------------

#[tokio::test]
#[serial_test::serial]
async fn test_off_mode_tools_array_is_the_eager_json_byte_for_byte() {
    let _mode = LazyMode::off();
    let (processor, tmp, captured) = make_processor(vec![ScriptedReply::TextOnly("done")]);
    let checkout = tmp.path().join("checkout");
    github_checkout(&checkout);
    let session = processor
        .session_manager
        .create_session(checkout)
        .expect("session created");

    run_turn(&processor, &session.id, "hello", &captured).await;

    let requests = captured.lock().expect("captured").clone();
    assert_eq!(requests.len(), 1);
    let registry = create_default_registry();
    let eager = filter_forge_tools(
        registry.definitions(),
        Some(RemoteKind::GitHub),
        &AliasTable::default(),
    );
    let eager_json = serde_json::to_string(&*eager).expect("serialise eager definitions");
    assert_eq!(
        tools_json(&requests[0]),
        eager_json,
        "with lazy mode off the request's tools array is the eager filtered registry byte for byte (FR-012)"
    );
}

// ---------------------------------------------------------------------------
// FR-008: a load appends a suffix and never changes the prefix
// ---------------------------------------------------------------------------

#[tokio::test]
#[serial_test::serial]
async fn test_a_load_appends_a_suffix_and_a_second_load_keeps_the_first_whole_array_as_its_prefix()
{
    let _mode = LazyMode::on();
    let (processor, tmp, captured) = make_processor(vec![
        ScriptedReply::TextOnly("one"),
        ScriptedReply::TextOnly("two"),
        ScriptedReply::TextOnly("three"),
    ]);
    let checkout = tmp.path().join("checkout");
    github_checkout(&checkout);
    let session = processor
        .session_manager
        .create_session(checkout)
        .expect("session created");

    // Turn 1: the base set.
    run_turn(&processor, &session.id, "first", &captured).await;
    // Load the git bundle, as `load_tools` would.
    let catalogue = ToolCatalogue::build(&processor.tool_registry);
    let git = catalogue.get("git").expect("git bundle").tools.clone();
    processor
        .adopted_sets()
        .append(&session.id, "git", git)
        .expect("the session has a set");
    // Turn 2: base + git.
    run_turn(&processor, &session.id, "second", &captured).await;
    // Load the web bundle as a second load.
    let web = catalogue.get("web").expect("web bundle").tools.clone();
    processor
        .adopted_sets()
        .append(&session.id, "web", web)
        .expect("the session has a set");
    // Turn 3: base + git + web.
    run_turn(&processor, &session.id, "third", &captured).await;

    let requests = captured.lock().expect("captured").clone();
    assert_eq!(requests.len(), 3, "one request per turn");

    let json_base = tools_json(&requests[0]);
    let json_after_git = tools_json(&requests[1]);
    let json_after_web = tools_json(&requests[2]);

    // A load appends a suffix and never changes the prefix: the next array's
    // JSON begins with the previous array's JSON minus its closing bracket.
    let prefix_of_base = &json_base[..json_base.len() - 1];
    assert!(
        json_after_git.starts_with(prefix_of_base),
        "the array after the git load must begin byte-for-byte with the base array (FR-008)"
    );
    assert_eq!(
        json_after_git.as_bytes()[prefix_of_base.len()],
        b',',
        "the loaded definitions are appended after the untouched prefix"
    );

    // A second load's prefix is the first load's whole array.
    let prefix_of_git = &json_after_git[..json_after_git.len() - 1];
    assert!(
        json_after_web.starts_with(prefix_of_git),
        "the array after the web load must begin byte-for-byte with the whole first-load array (FR-008)"
    );
    assert_eq!(json_after_web.as_bytes()[prefix_of_git.len()], b',');
    assert_ne!(
        json_after_git, json_after_web,
        "the second load appended new definitions"
    );
}

// ---------------------------------------------------------------------------
// NFR-002: steady state is byte-identical between two steps
// ---------------------------------------------------------------------------

#[tokio::test]
#[serial_test::serial]
async fn test_the_steady_state_array_is_byte_identical_between_two_steps() {
    let _mode = LazyMode::on();
    // `tool_search` is in the base set, needs no permission and does not change
    // the advertised set (FR-005), so the two steps see the same surface.
    let (processor, tmp, captured) = make_processor(vec![
        ScriptedReply::ToolCall {
            name: "tool_search",
            args: r#"{"query":"git"}"#.to_string(),
        },
        ScriptedReply::TextOnly("done"),
    ]);
    let checkout = tmp.path().join("checkout");
    github_checkout(&checkout);
    let session = processor
        .session_manager
        .create_session(checkout)
        .expect("session created");

    run_turn(&processor, &session.id, "search", &captured).await;

    let requests = captured.lock().expect("captured").clone();
    assert_eq!(requests.len(), 2, "the tool step and the closing text step");
    assert_eq!(
        tools_json(&requests[0]),
        tools_json(&requests[1]),
        "with nothing loaded between two steps the tools array is byte-identical (NFR-002)"
    );
}

// ---------------------------------------------------------------------------
// NFR-001: the on-mode array is at most a quarter of the eager bytes
// ---------------------------------------------------------------------------

#[tokio::test]
#[serial_test::serial]
async fn test_the_on_mode_array_is_at_most_a_quarter_of_the_eager_definition_bytes() {
    let _mode = LazyMode::on();
    let (processor, tmp, captured) = make_processor(vec![ScriptedReply::TextOnly("done")]);
    let checkout = tmp.path().join("checkout");
    github_checkout(&checkout);
    let session = processor
        .session_manager
        .create_session(checkout)
        .expect("session created");

    run_turn(&processor, &session.id, "hello", &captured).await;
    let requests = captured.lock().expect("captured").clone();

    // Both figures from the same definitions() snapshot, as NFR-001 requires.
    let registry = create_default_registry();
    let eager = filter_forge_tools(
        registry.definitions(),
        Some(RemoteKind::GitHub),
        &AliasTable::default(),
    );
    let off_bytes = estimate_tool_definition_bytes(&eager);
    let on_bytes = estimate_tool_definition_bytes(&requests[0].tools);
    assert!(off_bytes > 0, "the eager surface has bytes");
    assert!(
        on_bytes * 4 <= off_bytes,
        "the on-mode advertised definitions must be at most 25% of the eager bytes \
         (on {on_bytes}, off {off_bytes})"
    );
}

// ---------------------------------------------------------------------------
// FR-016: an epoch reset rebuilds the array from scratch
// ---------------------------------------------------------------------------

#[tokio::test]
#[serial_test::serial]
async fn test_an_epoch_reset_rebuilds_the_array_from_scratch() {
    let _mode = LazyMode::on();
    let (processor, tmp, captured) = make_processor(vec![
        ScriptedReply::TextOnly("one"),
        ScriptedReply::TextOnly("two"),
        ScriptedReply::TextOnly("three"),
    ]);
    let checkout = tmp.path().join("checkout");
    github_checkout(&checkout);
    let session = processor
        .session_manager
        .create_session(checkout)
        .expect("session created");

    run_turn(&processor, &session.id, "first", &captured).await;
    let catalogue = ToolCatalogue::build(&processor.tool_registry);
    let git = catalogue.get("git").expect("git bundle").tools.clone();
    processor
        .adopted_sets()
        .append(&session.id, "git", git)
        .expect("the session has a set");
    run_turn(&processor, &session.id, "second", &captured).await;
    let epoch_before = processor
        .adopted_sets()
        .get(&session.id)
        .expect("set")
        .epoch();

    processor.reset_epoch(&session.id, EpochReason::Refresh);
    run_turn(&processor, &session.id, "third", &captured).await;

    let requests = captured.lock().expect("captured").clone();
    let third: Vec<String> = requests[2]
        .tools
        .iter()
        .map(|definition| definition.name.clone())
        .collect();
    assert_eq!(
        third,
        base_names(),
        "an epoch reset rebuilds the array from scratch: the loaded block is gone (FR-016)"
    );
    assert_eq!(
        processor
            .adopted_sets()
            .get(&session.id)
            .expect("set")
            .epoch(),
        epoch_before + 1,
        "the reset started the next epoch"
    );
    assert_eq!(
        lazy_load::EpochReason::Refresh.label(),
        "refresh",
        "a reset names its reason"
    );
}

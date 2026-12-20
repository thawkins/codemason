//! Tests for the lazy-load dispatch gate (spec `metatoolspec` FR-007, FR-020).
//!
//! Drives real turns through a scripted provider that emits tool calls:
//!
//! - a call to a tool in the deferred catalogue that the session has not loaded
//!   is refused, naming its bundle and the `load_tools` call that would make it
//!   callable, and the tool does not execute (FR-020);
//! - a tool loaded by a `load_tools` call inside the turn is callable on the
//!   very next step (FR-007);
//! - the refusal leaves the adopted set and the advertised array unchanged;
//! - with lazy mode `off` nothing is deferred and the call runs as before;
//! - a name in neither the catalogue nor the registry keeps the unknown-tool
//!   refusal.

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
use codemason_agent::llm::{
    ChatContent, ChatRequest, ContentPart, LlmClient, LlmFinishReason, StreamEvent,
};
use codemason_agent::permission::PermissionChecker;
use codemason_agent::provider::{ModelInfo, Provider, ProviderRegistry};
use codemason_agent::session::SessionManager;
use codemason_agent::session::processor::SessionProcessor;
use codemason_agent::storage::Storage;
use codemason_agent::tool::create_default_registry;
use codemason_agent::tool::lazy_load::{
    CODEINDEX_BUNDLE_NAME, CORE_TOOLS, META_TOOLS, ToolCatalogue,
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

#[derive(Clone, Debug)]
enum ScriptedReply {
    /// Text-only response ending with `Finish { Stop }`.
    TextOnly(&'static str),
    /// A named tool call with fixed arguments, followed by `Finish { ToolUse }`.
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
    let config: CodemasonConfig = serde_json::from_str("{}").expect("valid config JSON");
    make_processor_with(replies, config)
}

/// A processor over the default registry with `config`, whose provider replays
/// `replies`.
fn make_processor_with(
    replies: Vec<ScriptedReply>,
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
        replies: Arc::new(Mutex::new(replies)),
        captured: Arc::clone(&captured),
        next_id: Arc::new(AtomicU32::new(0)),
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

/// The `(tool_use_id, content, is_error)` of every tool result in `request`.
fn tool_results(request: &ChatRequest) -> Vec<(String, String, bool)> {
    let mut out = Vec::new();
    for message in request.messages.iter() {
        if let ChatContent::Parts(parts) = &message.content {
            for part in parts {
                if let ContentPart::ToolResult {
                    tool_use_id,
                    content,
                    is_error,
                } = part
                {
                    out.push((tool_use_id.clone(), content.to_string(), *is_error));
                }
            }
        }
    }
    out
}

/// The tool names of `request`, in order.
fn tool_names(request: &ChatRequest) -> Vec<String> {
    request
        .tools
        .iter()
        .map(|definition| definition.name.clone())
        .collect()
}

// ---------------------------------------------------------------------------
// FR-020: a deferred tool that was never loaded is refused
// ---------------------------------------------------------------------------

#[tokio::test]
#[serial_test::serial]
async fn test_a_deferred_tool_that_was_never_loaded_is_refused_naming_its_bundle() {
    let _mode = LazyMode::on();
    let (processor, tmp, captured) = make_processor(vec![
        ScriptedReply::ToolCall {
            name: "git_status",
            args: "{}".to_string(),
        },
        ScriptedReply::TextOnly("done"),
    ]);
    let checkout = tmp.path().join("checkout");
    github_checkout(&checkout);
    let session = processor
        .session_manager
        .create_session(checkout)
        .expect("session created");

    processor
        .process_message(
            &session.id,
            "what changed?",
            &make_agent(),
            Arc::new(AtomicBool::new(false)),
        )
        .await
        .expect("the turn completes with a refused tool call");

    let requests = captured.lock().expect("captured").clone();
    assert_eq!(
        requests.len(),
        2,
        "tool call step, then the closing text step"
    );

    let results = tool_results(&requests[1]);
    assert_eq!(results.len(), 1, "one tool result for the refused call");
    let (_, content, is_error) = &results[0];
    assert!(*is_error, "the refusal is an error result: {content}");
    assert!(content.contains("git_status"), "{content}");
    assert!(
        content.contains("'git'") && content.contains("bundle"),
        "the refusal names the tool's bundle: {content}"
    );
    assert!(
        content.contains("load_tools") && content.contains("\"git\""),
        "the refusal names the load_tools call that would make it callable: {content}"
    );
    assert!(
        !content.contains("On branch") && !content.contains("working tree"),
        "the deferred tool must not have executed: {content}"
    );
}

#[tokio::test]
#[serial_test::serial]
async fn test_the_deferred_refusal_leaves_the_adopted_set_and_array_unchanged() {
    let _mode = LazyMode::on();
    let (processor, tmp, captured) = make_processor(vec![
        ScriptedReply::ToolCall {
            name: "git_status",
            args: "{}".to_string(),
        },
        ScriptedReply::TextOnly("done"),
    ]);
    let checkout = tmp.path().join("checkout");
    github_checkout(&checkout);
    let session = processor
        .session_manager
        .create_session(checkout)
        .expect("session created");

    processor
        .process_message(
            &session.id,
            "what changed?",
            &make_agent(),
            Arc::new(AtomicBool::new(false)),
        )
        .await
        .expect("the turn completes");

    let requests = captured.lock().expect("captured").clone();
    assert_eq!(
        tool_names(&requests[1]),
        base_names(),
        "the advertised array is unchanged by the refusal"
    );
    let set = processor
        .adopted_sets()
        .get(&session.id)
        .expect("the session still has its adopted set");
    assert_eq!(
        set.names()
            .iter()
            .map(|s| (*s).to_string())
            .collect::<Vec<_>>(),
        base_names(),
        "the adopted set is unchanged by the refusal"
    );
    assert!(set.loaded().is_empty(), "the refused call loaded nothing");
}

// ---------------------------------------------------------------------------
// FR-007: a tool loaded in the same turn is callable on the next step
// ---------------------------------------------------------------------------

#[tokio::test]
#[serial_test::serial]
async fn test_a_tool_loaded_in_the_same_turn_is_callable_on_the_next_step() {
    let _mode = LazyMode::on();
    // `calculator` is permission-free (`none`), so the call runs without a
    // permission prompt, and it is deferred (not in the core base set).
    let (processor, tmp, captured) = make_processor(vec![
        ScriptedReply::ToolCall {
            name: "load_tools",
            args: r#"{"tools":["calculator"]}"#.to_string(),
        },
        ScriptedReply::ToolCall {
            name: "calculator",
            args: r#"{"expression":"2+2"}"#.to_string(),
        },
        ScriptedReply::TextOnly("done"),
    ]);
    let checkout = tmp.path().join("checkout");
    github_checkout(&checkout);
    let session = processor
        .session_manager
        .create_session(checkout)
        .expect("session created");

    processor
        .process_message(
            &session.id,
            "load and use the calculator",
            &make_agent(),
            Arc::new(AtomicBool::new(false)),
        )
        .await
        .expect("the turn completes");

    let requests = captured.lock().expect("captured").clone();
    assert_eq!(
        requests.len(),
        3,
        "load_tools step, calculator step, then the closing text step"
    );

    // The load took effect before the next step's request: the calculator is
    // appended to the base set.
    let after_load = tool_names(&requests[1]);
    assert_eq!(
        after_load.len(),
        base_names().len() + 1,
        "the loaded tool is appended before the next step: {after_load:?}"
    );
    assert!(after_load.contains(&"calculator".to_string()));

    // The loaded tool ran on the next step rather than being refused.
    let results = tool_results(&requests[2]);
    let calculator = results
        .iter()
        .find(|(_, content, _)| !content.contains("Loaded"))
        .unwrap_or_else(|| panic!("the calculator result is present: {results:?}"));
    assert!(
        !calculator.1.contains("has not been loaded"),
        "the loaded tool must not be refused as deferred: {}",
        calculator.1
    );
    assert!(
        !calculator.2,
        "the loaded tool ran successfully: {}",
        calculator.1
    );
    assert!(
        calculator.1.contains('4'),
        "the calculator computed 2+2: {}",
        calculator.1
    );

    // The loaded block is still appended on the following request.
    let after_tool = tool_names(&requests[2]);
    assert_eq!(after_tool.len(), base_names().len() + 1);
    assert_eq!(
        &after_tool[base_names().len()..],
        &after_load[base_names().len()..],
        "the loaded block stays appended in the same order"
    );
}

// ---------------------------------------------------------------------------
// Existing behaviour is preserved in both modes
// ---------------------------------------------------------------------------

#[tokio::test]
#[serial_test::serial]
async fn test_off_mode_never_refuses_a_deferred_tool() {
    let _mode = LazyMode::off();
    // `calculator` needs no permission (category `none`), so the call runs.
    let (processor, tmp, captured) = make_processor(vec![
        ScriptedReply::ToolCall {
            name: "calculator",
            args: r#"{"expression":"2+2"}"#.to_string(),
        },
        ScriptedReply::TextOnly("done"),
    ]);
    let checkout = tmp.path().join("checkout");
    github_checkout(&checkout);
    let session = processor
        .session_manager
        .create_session(checkout)
        .expect("session created");

    processor
        .process_message(
            &session.id,
            "what changed?",
            &make_agent(),
            Arc::new(AtomicBool::new(false)),
        )
        .await
        .expect("the turn completes");

    let requests = captured.lock().expect("captured").clone();
    let results = tool_results(&requests[1]);
    assert_eq!(results.len(), 1);
    let (_, content, is_error) = &results[0];
    assert!(
        !content.contains("deferred and has not been loaded"),
        "with lazy mode off nothing is deferred: {content}"
    );
    assert!(!*is_error, "calculator ran: {content}");
    assert!(content.contains('4'), "calculator computed 2+2: {content}");
}

#[tokio::test]
#[serial_test::serial]
async fn test_an_unknown_tool_keeps_the_unknown_tool_refusal() {
    let _mode = LazyMode::on();
    let (processor, tmp, captured) = make_processor(vec![
        ScriptedReply::ToolCall {
            name: "no_such_tool",
            args: "{}".to_string(),
        },
        ScriptedReply::TextOnly("done"),
    ]);
    let checkout = tmp.path().join("checkout");
    github_checkout(&checkout);
    let session = processor
        .session_manager
        .create_session(checkout)
        .expect("session created");

    processor
        .process_message(
            &session.id,
            "do the thing",
            &make_agent(),
            Arc::new(AtomicBool::new(false)),
        )
        .await
        .expect("the turn completes");

    let requests = captured.lock().expect("captured").clone();
    let results = tool_results(&requests[1]);
    assert_eq!(results.len(), 1);
    let (_, content, is_error) = &results[0];
    assert!(*is_error);
    assert!(
        content.contains("Unknown tool"),
        "a name in neither the catalogue nor the registry keeps the unknown-tool refusal: {content}"
    );
}

#[tokio::test]
#[serial_test::serial]
async fn test_a_pinned_bundle_tool_is_dispatchable_on_the_first_step() {
    // FR-011: a bundle named in tools.lazy_load.always_load is part of the base
    // set from the first request, so its tools dispatch with no load_tools call.
    // `calculator` lives in the `none` bundle and needs no permission, so the
    // call runs instead of prompting.
    let _mode = LazyMode::on();
    let config: CodemasonConfig =
        serde_json::from_str(r#"{"tools":{"lazy_load":{"always_load":["none"]}}}"#)
            .expect("valid config JSON");
    let (processor, tmp, captured) = make_processor_with(
        vec![
            ScriptedReply::ToolCall {
                name: "calculator",
                args: r#"{"expression":"2+2"}"#.to_string(),
            },
            ScriptedReply::TextOnly("done"),
        ],
        config,
    );
    let checkout = tmp.path().join("checkout");
    github_checkout(&checkout);
    let session = processor
        .session_manager
        .create_session(checkout)
        .expect("session created");

    processor
        .process_message(
            &session.id,
            "add it up",
            &make_agent(),
            Arc::new(AtomicBool::new(false)),
        )
        .await
        .expect("the turn completes");

    let requests = captured.lock().expect("captured").clone();
    assert!(
        tool_names(&requests[0]).contains(&"calculator".to_string()),
        "the pinned bundle is in the first request's tool array: {:?}",
        tool_names(&requests[0])
    );
    let results = tool_results(&requests[1]);
    assert_eq!(results.len(), 1);
    let (_, content, is_error) = &results[0];
    assert!(
        !content.contains("has not been loaded"),
        "a pinned tool is not refused as deferred: {content}"
    );
    assert!(!*is_error, "the pinned tool ran: {content}");
    assert!(
        content.contains('4'),
        "the calculator computed 2+2 on the first step: {content}"
    );
}

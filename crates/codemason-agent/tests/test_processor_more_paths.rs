//! Additional integration coverage for `SessionProcessor::process_message` /
//! `process_user_message` and the extracted loop steps in
//! `session::loop_steps` (coverage campaign: `processor.rs` + `loop_steps.rs`).
//!
//! This file copies the scripted-provider harness from
//! `test_loop_steps_harness.rs` (an external `tests/` crate cannot call the
//! `pub(crate)` loop-step methods, so every path is driven through the public
//! `process_message` / `process_user_message` entry points and the public
//! `announce_instruction_files`) and widens it to reach branches the existing
//! `test_processor_loop_paths.rs` and `test_loop_steps_extra.rs` files do not:
//!
//! - a first turn with AGENTS.md present makes a single request (#38);
//! - `announce_instruction_files` makes no model call;
//! - reasoning-only stream events and the `ReasoningDelta` publish;
//! - `RateLimit` / `QuotaUpdate`, `ToolsSent`, `ToolCallArgs`, `ToolCallBatch`;
//! - `FinishReason::Length` (truncation notice) and `FinishReason::ContentFilter`
//!   and a bare `Finish { ToolUse }` with no tool calls;
//! - the successful pre-send compaction path (with a `compaction.model` notice)
//! - the sub-agent filtered tool surface (no interactive tools on the wire);
//! - a goal loop with a restricted tool set on the wire;
//! - XMl- dialect and bare-JSON-array text tool-call recovery (plus the
//!   mixed-array rejection);
//! - the schema-violation corrective error and the unknown-tool "did you mean"
//!   suggestion;
//! - parallel tool calls;
//! - the tool-call args accumulation cap.

// The Rust 2024 `std::env::set_var` migration: the key-rotation test sets
// `OLLAMA_API_KEY` while holding `crate::global_env_lock()`.
#![allow(unsafe_code)]

#[path = "support/processor_fixture.rs"]
mod processor_fixture;

use std::collections::HashMap;
use std::pin::Pin;
use std::sync::Arc;
use std::sync::Mutex;
use std::sync::atomic::{AtomicBool, AtomicU32, Ordering};

use anyhow::Result;
use codemason_agent::agent::{AgentInfo, AgentMode, ModelRef};
use codemason_agent::event::{Event, EventBus, FinishReason};
use codemason_agent::llm::{ChatContent, ChatRequest, ContentPart, LlmClient, StreamEvent};
use codemason_agent::message::{Message, MessagePart, Role, ToolCallStatus};
use codemason_agent::permission::PermissionChecker;
use codemason_agent::provider::{ModelInfo, Provider, ProviderRegistry};
use codemason_agent::session::SessionManager;
use codemason_agent::session::loop_state::LoopSpec;
use codemason_agent::session::processor::SessionProcessor;
use codemason_agent::storage::Storage;
use codemason_agent::tool;
use codemason_config::permission::PermissionRule;
use codemason_config::{Capabilities, Config as CodemasonConfig, Cost, StreamConfig};
use futures::stream;
use tracing_subscriber::layer::SubscriberExt as _;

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
    /// Several tool calls in a single streamed step, then `Finish { ToolUse }`.
    Tools(Vec<(String, String)>),
    /// An arbitrary scripted event sequence.
    Events(Vec<StreamEvent>),
    /// A stream that never yields an event (a stalled connection).
    Stall,
}

#[derive(Clone)]
struct ScriptedProvider {
    replies: Arc<Mutex<Vec<ScriptedReply>>>,
    call_count: Arc<AtomicU32>,
    captured: Arc<Mutex<Vec<ChatRequest>>>,
    context_window: usize,
    /// The API key each `create_client` call was given, in order.
    api_keys: Arc<Mutex<Vec<String>>>,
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
            ScriptedReply::Tools(calls) => {
                let mut events: Vec<StreamEvent> = Vec::new();
                for (i, (name, args)) in calls.iter().enumerate() {
                    let id = format!("call_{i}");
                    events.extend(tool_call_events(&id, name, args));
                }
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
            ScriptedReply::Stall => return Ok(Box::pin(stream::pending())),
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
        api_key: &str,
        _base_url: Option<&str>,
        _options: &HashMap<String, serde_json::Value>,
    ) -> Result<Box<dyn LlmClient>> {
        self.api_keys
            .lock()
            .expect("api keys lock")
            .push(api_key.to_string());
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
    rules: Vec<PermissionRule>,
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
        api_keys: Arc::new(Mutex::new(Vec::new())),
    }));

    let storage = Arc::new(Storage::open_in_memory().expect("in-memory storage"));
    let session_manager = Arc::new(SessionManager::new(storage, event_bus.clone()));

    let processor = {
        let mut processor = processor_fixture::processor(
            session_manager,
            Arc::new(provider_registry),
            Arc::new(tool::create_default_registry()),
            Arc::new(parking_lot::RwLock::new(PermissionChecker::new(rules))),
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
        Vec::new(),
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

fn make_subagent() -> AgentInfo {
    let mut agent = make_agent();
    agent.mode = AgentMode::Subagent;
    agent
}

fn long_text(len: usize) -> String {
    "y".repeat(len)
}

// ---------------------------------------------------------------------------
// Event observation
// ---------------------------------------------------------------------------

#[derive(Default)]
struct SeenEvents {
    request_started: bool,
    text_delta: bool,
    reasoning_delta: bool,
    token_usage: bool,
    message_end_stop: bool,
    message_end_length: bool,
    message_end_content_filter: bool,
    message_end_tool_use: bool,
    message_end_cancelled: bool,
    tool_call_start: bool,
    tool_call_end: bool,
    tool_call_args: bool,
    tool_call_batch: bool,
    tool_result: bool,
    tools_sent: bool,
    agent_error: bool,
    model_response: bool,
    run_cost_summary: bool,
    agent_notice: bool,
    /// Every `AgentNotice` message, in the order they were published.
    notices: Vec<String>,
    quota_update: bool,
    compression_started: bool,
    compression_finished: bool,
    loop_status: Option<String>,
}

fn collect_events(rx: &mut tokio::sync::broadcast::Receiver<Event>) -> SeenEvents {
    let mut seen = SeenEvents::default();
    while let Ok(event) = rx.try_recv() {
        match event {
            Event::RequestStarted { .. } => seen.request_started = true,
            Event::TextDelta { .. } => seen.text_delta = true,
            Event::ReasoningDelta { .. } => seen.reasoning_delta = true,
            Event::TokenUsage { .. } => seen.token_usage = true,
            Event::MessageEnd { reason, .. } => match reason {
                FinishReason::Stop => seen.message_end_stop = true,
                FinishReason::Length => seen.message_end_length = true,
                FinishReason::ContentFilter => seen.message_end_content_filter = true,
                FinishReason::ToolUse => seen.message_end_tool_use = true,
                FinishReason::Cancelled => seen.message_end_cancelled = true,
                FinishReason::Truncation => {}
            },
            Event::ToolCallStart { .. } => seen.tool_call_start = true,
            Event::ToolCallEnd { .. } => seen.tool_call_end = true,
            Event::ToolCallArgs { .. } => seen.tool_call_args = true,
            Event::ToolCallBatch { .. } => seen.tool_call_batch = true,
            Event::ToolResult { .. } => seen.tool_result = true,
            Event::ToolsSent { .. } => seen.tools_sent = true,
            Event::AgentError { .. } => seen.agent_error = true,
            Event::ModelResponse { .. } => seen.model_response = true,
            Event::RunCostSummary { .. } => seen.run_cost_summary = true,
            Event::AgentNotice { message, .. } => {
                seen.agent_notice = true;
                seen.notices.push(message);
            }
            Event::QuotaUpdate { .. } => seen.quota_update = true,
            Event::CompressionStarted { .. } => seen.compression_started = true,
            Event::CompressionFinished { .. } => seen.compression_finished = true,
            Event::LoopTerminated { status, .. } => seen.loop_status = Some(status),
            _ => {}
        }
    }
    seen
}

fn captured_count(captured: &Arc<Mutex<Vec<ChatRequest>>>) -> usize {
    captured.lock().expect("captured lock").len()
}

/// Receives every event the scoped `tracing` subscriber sees while installed,
/// formatted as one line of `field=value` pairs.
struct CaptureLayer {
    events: Arc<Mutex<Vec<String>>>,
}

impl<S: tracing::Subscriber> tracing_subscriber::Layer<S> for CaptureLayer {
    fn on_event(
        &self,
        event: &tracing::Event<'_>,
        _ctx: tracing_subscriber::layer::Context<'_, S>,
    ) {
        let mut visitor = FieldVisitor { out: String::new() };
        event.record(&mut visitor);
        if let Ok(mut guard) = self.events.lock() {
            guard.push(visitor.out);
        }
    }
}

/// Renders an event's fields, message included, into one line.
struct FieldVisitor {
    out: String,
}

impl tracing::field::Visit for FieldVisitor {
    fn record_str(&mut self, field: &tracing::field::Field, value: &str) {
        self.out.push_str(&format!(" {}={value}", field.name()));
    }

    fn record_debug(&mut self, field: &tracing::field::Field, value: &dyn std::fmt::Debug) {
        self.out.push_str(&format!(" {}={value:?}", field.name()));
    }
}

/// Runs `body` with a scoped subscriber installed and returns both its value
/// and the lines every event emitted meanwhile produced.
async fn with_event_capture<F, T>(body: F) -> (T, Vec<String>)
where
    F: std::future::Future<Output = T>,
{
    let events: Arc<Mutex<Vec<String>>> = Arc::new(Mutex::new(Vec::new()));
    let subscriber = tracing_subscriber::registry().with(CaptureLayer {
        events: Arc::clone(&events),
    });
    let guard = tracing::subscriber::set_default(subscriber);
    let value = body.await;
    drop(guard);
    let lines = events.lock().map(|guard| guard.clone()).unwrap_or_default();
    (value, lines)
}

fn captured_requests(captured: &Arc<Mutex<Vec<ChatRequest>>>) -> Vec<ChatRequest> {
    captured.lock().expect("captured lock").clone()
}

/// The `is_error` flags of the tool results carried by the `index`-th request's
/// history, in order.
///
/// FR-014 is about what the *provider* receives, so the flag is read off the
/// wire form (`ContentPart::ToolResult`) rather than off the rendered message.
fn refusal_results(captured: &Arc<Mutex<Vec<ChatRequest>>>, index: usize) -> Vec<bool> {
    let requests = captured.lock().expect("captured lock");
    let Some(request) = requests.get(index) else {
        return Vec::new();
    };
    request
        .messages
        .iter()
        .filter_map(|m| match &m.content {
            ChatContent::Parts(parts) => Some(parts),
            ChatContent::Text(_) => None,
        })
        .flatten()
        .filter_map(|p| match p {
            ContentPart::ToolResult { is_error, .. } => Some(*is_error),
            _ => None,
        })
        .collect()
}

// ---------------------------------------------------------------------------
// Event-shape coverage: reasoning, rate limit, tools sent, tool-call args/batch
// ---------------------------------------------------------------------------

/// A reasoning-only stream publishes `ReasoningDelta` and records a `Reasoning`
/// part; the final reply carries no text.
#[tokio::test]
async fn test_reasoning_only_step_records_reasoning_part() -> Result<()> {
    let event_bus = Arc::new(EventBus::new(4096));
    let mut rx = event_bus.subscribe();
    let (processor, working_dir, captured, _dir) = make_plain(
        event_bus.clone(),
        vec![ScriptedReply::Events(vec![
            StreamEvent::ReasoningStart,
            StreamEvent::ReasoningDelta {
                text: "pondering".to_string(),
            },
            StreamEvent::ReasoningEnd,
            StreamEvent::Usage {
                input_tokens: 10,
                output_tokens: 5,
            },
            StreamEvent::Finish {
                reason: FinishReason::Stop,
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
            "think it through",
            &make_agent(),
            Arc::new(AtomicBool::new(false)),
        )
        .await
        .expect("reasoning-only turn succeeds");
    assert_eq!(captured_count(&captured), 1);
    assert_eq!(reply.text_content(), "");
    assert!(
        reply
            .parts
            .iter()
            .any(|p| matches!(p, MessagePart::Reasoning { .. })),
        "the reasoning buffer is recorded as a Reasoning part"
    );

    let seen = collect_events(&mut rx);
    assert!(seen.reasoning_delta, "ReasoningDelta must be published");
    assert!(seen.message_end_stop);
    Ok(())
}

/// A `RateLimit` event surfaces a `QuotaUpdate` carrying the request percentage.
#[tokio::test]
async fn test_rate_limit_event_publishes_quota_update() -> Result<()> {
    let event_bus = Arc::new(EventBus::new(4096));
    let mut rx = event_bus.subscribe();
    let (processor, working_dir, _captured, _dir) = make_plain(
        event_bus.clone(),
        vec![ScriptedReply::Events(vec![
            StreamEvent::TextDelta {
                text: "ok".to_string(),
            },
            StreamEvent::RateLimit {
                requests_used_pct: Some(42.0),
                tokens_used_pct: None,
            },
            StreamEvent::Usage {
                input_tokens: 1,
                output_tokens: 1,
            },
            StreamEvent::Finish {
                reason: FinishReason::Stop,
            },
        ])],
    )?;
    let session = processor
        .session_manager
        .create_session(working_dir)
        .expect("session created");

    processor
        .process_message(
            &session.id,
            "go",
            &make_agent(),
            Arc::new(AtomicBool::new(false)),
        )
        .await
        .expect("rate-limit turn succeeds");

    assert!(
        collect_events(&mut rx).quota_update,
        "a QuotaUpdate is published for the rate-limit percentage"
    );
    Ok(())
}

/// A tool step publishes `ToolsSent` (step 1), `ToolCallArgs`, and a final
/// `ToolCallBatch` summarising the step.
#[tokio::test]
async fn test_tool_step_publishes_tools_sent_args_and_batch() -> Result<()> {
    let event_bus = Arc::new(EventBus::new(4096));
    let mut rx = event_bus.subscribe();
    let (processor, working_dir, captured, _dir) = make_plain(
        event_bus.clone(),
        vec![
            ScriptedReply::ToolCall {
                name: "calculator".to_string(),
                args: r#"{"expression": "6 * 7"}"#.to_string(),
            },
            ScriptedReply::Text("done".to_string()),
        ],
    )?;
    let session = processor
        .session_manager
        .create_session(working_dir)
        .expect("session created");

    processor
        .process_message(
            &session.id,
            "compute",
            &make_agent(),
            Arc::new(AtomicBool::new(false)),
        )
        .await
        .expect("tool turn succeeds");

    assert_eq!(captured_count(&captured), 2);
    let seen = collect_events(&mut rx);
    assert!(seen.tools_sent, "ToolsSent published on the first step");
    assert!(seen.tool_call_args, "ToolCallArgs published per call");
    assert!(seen.tool_call_batch, "ToolCallBatch published per step");
    Ok(())
}

// ---------------------------------------------------------------------------
// finish_reason variants
// ---------------------------------------------------------------------------

/// `Finish { Length }` on an interactive turn publishes the truncation notice
/// and records `Length` as the terminal reason.
#[tokio::test]
async fn test_finish_length_records_reason_and_publishes_notice() -> Result<()> {
    let event_bus = Arc::new(EventBus::new(4096));
    let mut rx = event_bus.subscribe();
    let (processor, working_dir, _captured, _dir) = make_plain(
        event_bus.clone(),
        vec![ScriptedReply::Events(vec![
            StreamEvent::TextDelta {
                text: "a long but cut-off answer".to_string(),
            },
            StreamEvent::Usage {
                input_tokens: 10,
                output_tokens: 5,
            },
            StreamEvent::Finish {
                reason: FinishReason::Length,
            },
        ])],
    )?;
    let session = processor
        .session_manager
        .create_session(working_dir)
        .expect("session created");

    processor
        .process_message(
            &session.id,
            "go",
            &make_agent(),
            Arc::new(AtomicBool::new(false)),
        )
        .await
        .expect("length turn succeeds");

    assert_eq!(
        processor.last_message_end_reason(&session.id),
        Some(FinishReason::Length)
    );
    let seen = collect_events(&mut rx);
    assert!(seen.message_end_length, "MessageEnd carries Length");
    assert!(
        seen.agent_notice,
        "an interactive turn is warned about the truncation"
    );
    Ok(())
}

/// `Finish { ContentFilter }` records `ContentFilter` as the terminal reason and
/// publishes a content-filter notice naming the stop, so an empty filtered reply
/// is not presented as a clean stop.
#[tokio::test]
async fn test_finish_content_filter_records_reason() -> Result<()> {
    let event_bus = Arc::new(EventBus::new(4096));
    let mut rx = event_bus.subscribe();
    let (processor, working_dir, _captured, _dir) = make_plain(
        event_bus.clone(),
        vec![ScriptedReply::Events(vec![
            StreamEvent::Usage {
                input_tokens: 10,
                output_tokens: 5,
            },
            StreamEvent::Finish {
                reason: FinishReason::ContentFilter,
            },
        ])],
    )?;
    let session = processor
        .session_manager
        .create_session(working_dir)
        .expect("session created");

    processor
        .process_message(
            &session.id,
            "go",
            &make_agent(),
            Arc::new(AtomicBool::new(false)),
        )
        .await
        .expect("content-filter turn succeeds");

    assert_eq!(
        processor.last_message_end_reason(&session.id),
        Some(FinishReason::ContentFilter)
    );
    let seen = collect_events(&mut rx);
    assert!(seen.message_end_content_filter);
    assert!(
        seen.notices
            .iter()
            .any(|notice| notice.contains("(content_filter)")),
        "a content-filter stop must be announced: {:?}",
        seen.notices
    );
    Ok(())
}

/// A bare `Finish { ToolUse }` with no tool calls and no text ends the turn and
/// records `Truncation` as the terminal reason: spec `uniformtools` FR-022 - a
/// tool-use finish with zero complete calls is a lost tool call, not a clean
/// tool-use turn, so the reply is not presented as a completed answer.
#[tokio::test]
async fn test_finish_tool_use_without_calls_records_truncation() -> Result<()> {
    let event_bus = Arc::new(EventBus::new(4096));
    let (processor, working_dir, captured, _dir) = make_plain(
        event_bus.clone(),
        vec![ScriptedReply::Events(vec![
            StreamEvent::Usage {
                input_tokens: 10,
                output_tokens: 5,
            },
            StreamEvent::Finish {
                reason: FinishReason::ToolUse,
            },
        ])],
    )?;
    let session = processor
        .session_manager
        .create_session(working_dir)
        .expect("session created");

    processor
        .process_message(
            &session.id,
            "go",
            &make_agent(),
            Arc::new(AtomicBool::new(false)),
        )
        .await
        .expect("tool-use-without-call turn succeeds");
    assert_eq!(captured_count(&captured), 1, "no second request");
    assert_eq!(
        processor.last_message_end_reason(&session.id),
        Some(FinishReason::Truncation)
    );
    Ok(())
}

// ---------------------------------------------------------------------------
// AGENTS.md: no acknowledgement exchange
// ---------------------------------------------------------------------------

/// With an AGENTS.md present, the first turn makes exactly one model request:
/// no separate acknowledgement exchange resends the system prompt (#38).
#[tokio::test]
async fn test_first_turn_with_agents_md_makes_one_request() -> Result<()> {
    let event_bus = Arc::new(EventBus::new(4096));
    let (processor, working_dir, captured, _dir) = make_plain(
        event_bus.clone(),
        vec![ScriptedReply::Text("first reply".to_string())],
    )?;
    std::fs::write(working_dir.join("AGENTS.md"), "# Guidelines\n\nBe nice.\n")
        .expect("write AGENTS.md");
    let session = processor
        .session_manager
        .create_session(working_dir)
        .expect("session created");

    let first = processor
        .process_message(
            &session.id,
            "turn one",
            &make_agent(),
            Arc::new(AtomicBool::new(false)),
        )
        .await
        .expect("first turn succeeds");
    assert_eq!(first.text_content(), "first reply");
    assert_eq!(captured_count(&captured), 1, "only the main request");
    Ok(())
}

/// With an `AGENTS.md` present, `announce_instruction_files` publishes the
/// discovery notice but makes no model request and persists no messages: the
/// guidelines already reach the model through the system prompt (#38).
#[tokio::test]
async fn test_announce_instruction_files_makes_no_model_call() -> Result<()> {
    let event_bus = Arc::new(EventBus::new(4096));
    let mut rx = event_bus.subscribe();
    let (processor, working_dir, captured, _dir) = make_plain(
        event_bus.clone(),
        vec![ScriptedReply::Text("hello".to_string())],
    )?;
    std::fs::write(working_dir.join("AGENTS.md"), "# Guidelines\n").expect("write AGENTS.md");
    let session = processor
        .session_manager
        .create_session(working_dir)
        .expect("session created");

    processor
        .announce_instruction_files(&session.id)
        .expect("announcement succeeds");
    assert_eq!(captured_count(&captured), 0, "no init request");
    let stored = processor
        .session_manager
        .get_messages(&session.id)
        .expect("messages");
    assert!(stored.is_empty(), "nothing is persisted");
    assert!(collect_events(&mut rx).agent_notice);
    Ok(())
}

// ---------------------------------------------------------------------------
// Sub-agent tool surface
// ---------------------------------------------------------------------------

/// A sub-agent's advertised tool surface excludes interactive tools.
#[tokio::test]
async fn test_subagent_tool_surface_excludes_interactive_tools() -> Result<()> {
    let event_bus = Arc::new(EventBus::new(4096));
    let (processor, working_dir, captured, _dir) = make_plain(
        event_bus.clone(),
        vec![ScriptedReply::Text(long_text(2500))],
    )?;
    let session = processor
        .session_manager
        .create_session(working_dir)
        .expect("session created");

    processor
        .process_message(
            &session.id,
            "sub task",
            &make_subagent(),
            Arc::new(AtomicBool::new(false)),
        )
        .await
        .expect("subagent turn succeeds");

    let requests = captured_requests(&captured);
    assert_eq!(requests.len(), 1);
    assert!(
        !requests[0].tools.is_empty(),
        "tool definitions are still advertised"
    );
    assert!(
        requests[0]
            .tools
            .iter()
            .all(|t| t.name != "AskUserQuestion" && t.name != "question"),
        "interactive tools are removed from the sub-agent wire surface"
    );
    Ok(())
}

// ---------------------------------------------------------------------------
// Goal loop with a restricted tool set
// ---------------------------------------------------------------------------

/// A goal loop with a configured tool set narrows the wire tool definitions to
/// that set plus the mandatory safety tools.
#[tokio::test]
async fn test_loop_tool_set_restricts_wire_surface() -> Result<()> {
    let event_bus = Arc::new(EventBus::new(4096));
    let (processor, working_dir, captured, _dir) = make_plain(
        event_bus.clone(),
        vec![
            ScriptedReply::ToolCall {
                name: "think".to_string(),
                args: r#"{"thought": "restricted"}"#.to_string(),
            },
            ScriptedReply::Text("goal met".to_string()),
        ],
    )?;
    let session = processor
        .session_manager
        .create_session(working_dir)
        .expect("session created");

    let mut spec = LoopSpec::new("general", "stay in scope");
    spec.tool_set = vec!["think".to_string()];
    processor.start_loop(&session.id, spec).await;

    processor
        .process_message(
            &session.id,
            "go",
            &make_agent(),
            Arc::new(AtomicBool::new(false)),
        )
        .await
        .expect("restricted loop turn succeeds");

    let requests = captured_requests(&captured);
    assert!(!requests.is_empty());
    assert!(
        requests[0].tools.iter().any(|t| t.name == "think"),
        "the loop's own tool is offered"
    );
    assert!(
        requests[0].tools.iter().all(|t| t.name != "Bash"),
        "tools outside the loop set are not offered on the wire"
    );
    Ok(())
}

// ---------------------------------------------------------------------------
// Pre-send compaction
// ---------------------------------------------------------------------------

/// A large history with a `compaction.model` override triggers the pre-send
/// compaction path: the summary request runs, the override notice is published,
/// and the main turn still completes.
#[tokio::test]
async fn test_pre_send_compaction_with_model_override() -> Result<()> {
    let event_bus = Arc::new(EventBus::new(4096));
    let mut rx = event_bus.subscribe();
    let config: CodemasonConfig = serde_json::from_str(
        r#"{"compaction":{"auto":true,"model":{"provider_id":"ollama","model_id":"qwen3:latest"}}}"#,
    )
    .expect("config");
    let (processor, working_dir, captured, _dir) = make_processor(
        event_bus.clone(),
        vec![
            ScriptedReply::Text("summary of earlier work".to_string()),
            ScriptedReply::Text("main reply".to_string()),
        ],
        Vec::new(),
        false,
        StreamConfig {
            max_retries: 0,
            retry_backoff_secs: 0,
            ..Default::default()
        },
        128_000,
        config,
    )?;
    let session = processor
        .session_manager
        .create_session(working_dir)
        .expect("session created");

    // Seed enough volume to exceed the 70 % compaction threshold.
    let pad = "x".repeat(4_000);
    for i in 0..120 {
        let role = if i % 2 == 0 {
            Role::User
        } else {
            Role::Assistant
        };
        let msg = Message::new(
            &session.id,
            role,
            vec![MessagePart::Text {
                text: format!("m{i} {pad}"),
            }],
        );
        processor
            .session_manager
            .storage()
            .create_message(&msg)
            .expect("seed message");
    }

    let reply = processor
        .process_message(
            &session.id,
            "continue",
            &make_agent(),
            Arc::new(AtomicBool::new(false)),
        )
        .await
        .expect("compacted turn succeeds");
    assert_eq!(reply.text_content(), "main reply");
    assert_eq!(
        captured_count(&captured),
        2,
        "one summary request then the main request"
    );

    let stored = processor
        .session_manager
        .get_messages(&session.id)
        .expect("messages");
    assert!(
        stored.iter().any(|m| m.role == Role::Compaction),
        "the synthetic compaction message is persisted"
    );

    let seen = collect_events(&mut rx);
    assert!(seen.compression_started, "CompressionStarted published");
    assert!(
        seen.agent_notice,
        "the compaction.model override notice is published"
    );
    Ok(())
}

/// Regression: a session whose provider-reported context usage is far below the
/// configured threshold must send its next prompt without compacting.
///
/// The pre-send check used to compare its own local estimate against the
/// threshold whenever the turn had no anchor - and that estimate charges every
/// tool definition (~39k tokens for the default registry), so a window that was
/// barely used still crossed the line and the session summarised itself on
/// every turn.
#[tokio::test]
async fn test_pre_send_compaction_skipped_when_reported_usage_is_low() -> Result<()> {
    let event_bus = Arc::new(EventBus::new(4096));
    let (processor, working_dir, captured, _dir) = make_plain(
        event_bus.clone(),
        vec![ScriptedReply::Text("plain reply".to_string())],
    )?;
    let session = processor
        .session_manager
        .create_session(working_dir)
        .expect("session created");

    // A long history, so the local estimate is large, plus a provider count of
    // 20 % of a 200k window. The threshold is 70 % = 140k.
    let pad = "x".repeat(4_000);
    for i in 0..120 {
        let role = if i % 2 == 0 {
            Role::User
        } else {
            Role::Assistant
        };
        let msg = Message::new(
            &session.id,
            role,
            vec![MessagePart::Text {
                text: format!("m{i} {pad}"),
            }],
        );
        processor
            .session_manager
            .storage()
            .create_message(&msg)
            .expect("seed message");
    }
    processor
        .session_manager
        .session_state_cache(&session.id)
        .lock()
        .expect("session state lock")
        .set_reported_input_tokens(40_000, None);

    let reply = processor
        .process_message(
            &session.id,
            "continue",
            &make_agent(),
            Arc::new(AtomicBool::new(false)),
        )
        .await
        .expect("turn succeeds");
    assert_eq!(reply.text_content(), "plain reply");
    assert_eq!(
        captured_count(&captured),
        1,
        "only the conversation request is sent - no summarisation call"
    );

    let stored = processor
        .session_manager
        .get_messages(&session.id)
        .expect("messages");
    assert!(
        !stored.iter().any(|m| m.role == Role::Compaction),
        "20% reported usage must not persist a compaction message"
    );
    Ok(())
}

/// A stream that reports usage and then fails must not discard the count: it
/// was already published to the frontend, so the next turn has to keep
/// measuring from it rather than falling back to the tool-heavy local estimate.
///
/// `call_llm_step` returns through its error path on a fatal stream error, so
/// the caller's own write - which runs after a successful exchange - never
/// happens. The count therefore has to be persisted at the point the `Usage`
/// event arrives.
#[tokio::test]
async fn test_streamed_usage_survives_a_failing_exchange() -> Result<()> {
    let event_bus = Arc::new(EventBus::new(4096));
    let (processor, working_dir, _captured, _dir) = make_plain(
        event_bus.clone(),
        vec![ScriptedReply::Events(vec![
            StreamEvent::Usage {
                input_tokens: 12_345,
                output_tokens: 5,
            },
            // A permanent error: no retry budget, so the step bails out.
            StreamEvent::Error {
                message: "invalid_request_error: bad payload".to_string(),
            },
        ])],
    )?;
    let session = processor
        .session_manager
        .create_session(working_dir)
        .expect("session created");

    let result = processor
        .process_message(
            &session.id,
            "go",
            &make_agent(),
            Arc::new(AtomicBool::new(false)),
        )
        .await;
    assert!(result.is_err(), "the failing exchange ends the turn");

    let state_cache = processor.session_manager.session_state_cache(&session.id);
    let state = state_cache.lock().expect("session state lock");
    assert_eq!(
        state.last_reported_input_tokens(),
        12_345,
        "usage published before the stream failed must not be discarded"
    );
    assert!(
        state.reported_anchor_estimate().is_some(),
        "the count is anchored to the request it describes"
    );
    Ok(())
}

/// A pre-send compaction must leave *no* provider-reported count behind.
///
/// `CompactionOutcome::compressed_tokens` is a local estimate of the new
/// history, not something a provider reported about a request it received. With
/// no anchor, `anchored_request_tokens` returns a reported count verbatim, so
/// storing that figure freezes the effective size: the history can grow back
/// past the threshold and compaction never fires again.
#[tokio::test]
async fn test_pre_send_compaction_clears_the_reported_count() -> Result<()> {
    let event_bus = Arc::new(EventBus::new(4096));
    let config: CodemasonConfig = serde_json::from_str(
        r#"{"compaction":{"auto":true,"model":{"provider_id":"ollama","model_id":"qwen3:latest"}}}"#,
    )
    .expect("config");
    let (processor, working_dir, captured, _dir) = make_processor(
        event_bus.clone(),
        vec![
            ScriptedReply::Text("summary of earlier work".to_string()),
            // The main reply reports no usage, so nothing overwrites whatever
            // the compaction left in the session state.
            ScriptedReply::Events(vec![
                StreamEvent::TextDelta {
                    text: "main reply".to_string(),
                },
                StreamEvent::Usage {
                    input_tokens: 0,
                    output_tokens: 5,
                },
                StreamEvent::Finish {
                    reason: FinishReason::Stop,
                },
            ]),
        ],
        Vec::new(),
        false,
        StreamConfig {
            max_retries: 0,
            retry_backoff_secs: 0,
            ..Default::default()
        },
        128_000,
        config,
    )?;
    let session = processor
        .session_manager
        .create_session(working_dir)
        .expect("session created");

    // Seed enough volume to exceed the compaction threshold.
    let pad = "x".repeat(4_000);
    for i in 0..120 {
        let role = if i % 2 == 0 {
            Role::User
        } else {
            Role::Assistant
        };
        let msg = Message::new(
            &session.id,
            role,
            vec![MessagePart::Text {
                text: format!("m{i} {pad}"),
            }],
        );
        processor
            .session_manager
            .storage()
            .create_message(&msg)
            .expect("seed message");
    }

    processor
        .process_message(
            &session.id,
            "continue",
            &make_agent(),
            Arc::new(AtomicBool::new(false)),
        )
        .await
        .expect("compacted turn succeeds");
    assert_eq!(
        captured_count(&captured),
        2,
        "one summary request then the main request"
    );

    let state_cache = processor.session_manager.session_state_cache(&session.id);
    let state = state_cache.lock().expect("session state lock");
    assert_eq!(
        state.last_reported_input_tokens(),
        0,
        "the compaction's local estimate must not be stored as a provider report"
    );
    assert_eq!(
        state.reported_anchor_estimate(),
        None,
        "nothing describes the compacted history yet"
    );
    Ok(())
}

/// With `compaction.auto` off the anchor is not recomputed, and the previous
/// request's anchor must be dropped rather than carried over.
///
/// The stored pair is a matched set. Keeping an old anchor beside a newer,
/// larger count would make the next decision add growth that count already
/// includes once `auto` is turned back on - compacting prematurely.
#[tokio::test]
async fn test_auto_compaction_off_clears_a_stale_anchor() -> Result<()> {
    let event_bus = Arc::new(EventBus::new(4096));
    let config: CodemasonConfig =
        serde_json::from_str(r#"{"compaction":{"auto":false}}"#).expect("config");
    let (processor, working_dir, _captured, _dir) = make_processor(
        event_bus.clone(),
        vec![ScriptedReply::Events(vec![
            StreamEvent::TextDelta {
                text: "reply".to_string(),
            },
            StreamEvent::Usage {
                input_tokens: 50_000,
                output_tokens: 5,
            },
            StreamEvent::Finish {
                reason: FinishReason::Stop,
            },
        ])],
        Vec::new(),
        false,
        StreamConfig {
            max_retries: 0,
            retry_backoff_secs: 0,
            ..Default::default()
        },
        128_000,
        config,
    )?;
    let session = processor
        .session_manager
        .create_session(working_dir)
        .expect("session created");

    // A pair left by an earlier turn, describing the earlier request.
    {
        let state_cache = processor.session_manager.session_state_cache(&session.id);
        let mut state = state_cache.lock().expect("session state lock");
        state.set_reported_input_tokens(40_000, Some(41_000));
    }

    processor
        .process_message(
            &session.id,
            "go",
            &make_agent(),
            Arc::new(AtomicBool::new(false)),
        )
        .await
        .expect("turn succeeds");

    let state_cache = processor.session_manager.session_state_cache(&session.id);
    let state = state_cache.lock().expect("session state lock");
    assert_eq!(
        state.last_reported_input_tokens(),
        50_000,
        "the provider's count is still authoritative for the usage display"
    );
    assert_eq!(
        state.reported_anchor_estimate(),
        None,
        "the stale anchor must not survive beside a newer count"
    );
    Ok(())
}

/// AG3-13: a step's usage anchor comes from the turn's memoised tally. The
/// stream's write used to re-sum the whole history (an unmemoised
/// `estimate_request_tokens`) and the caller then estimated the same request
/// again through the tracker.
#[tokio::test]
async fn test_usage_anchor_uses_the_memoised_estimate() -> Result<()> {
    let event_bus = Arc::new(EventBus::new(4096));
    let (processor, working_dir, _captured, _dir) = make_processor(
        event_bus.clone(),
        vec![ScriptedReply::Events(vec![
            StreamEvent::TextDelta {
                text: "reply".to_string(),
            },
            StreamEvent::Usage {
                input_tokens: 5_000,
                output_tokens: 5,
            },
            StreamEvent::Finish {
                reason: FinishReason::Stop,
            },
        ])],
        Vec::new(),
        false,
        StreamConfig {
            max_retries: 0,
            retry_backoff_secs: 0,
            ..Default::default()
        },
        128_000,
        CodemasonConfig::default(),
    )?;
    let session = processor
        .session_manager
        .create_session(working_dir)
        .expect("session created");
    let before = codemason_agent::compaction::estimator::full_estimate_count();

    processor
        .process_message(
            &session.id,
            "go",
            &make_agent(),
            Arc::new(AtomicBool::new(false)),
        )
        .await
        .expect("turn succeeds");

    assert_eq!(
        codemason_agent::compaction::estimator::full_estimate_count(),
        before,
        "no step re-sums the whole request"
    );
    let state_cache = processor.session_manager.session_state_cache(&session.id);
    let state = state_cache.lock().expect("session state lock");
    assert!(
        state.reported_anchor_estimate().is_some(),
        "the anchor is still stored beside the provider's count"
    );
    Ok(())
}

// ---------------------------------------------------------------------------
// Text-format tool-call recovery
// ---------------------------------------------------------------------------

/// The XML function-calls dialect is recovered into a real tool call.
#[tokio::test]
async fn test_xml_toolcall_recovery() -> Result<()> {
    let event_bus = Arc::new(EventBus::new(4096));
    let mut rx = event_bus.subscribe();
    let (processor, working_dir, captured, _dir) = make_plain(
        event_bus.clone(),
        vec![
            ScriptedReply::Text(
                "<function_calls>\n<function=calculator>\n\
                 <parameter=expression>1+1</parameter>\n</function>\n</function_calls>"
                    .to_string(),
            ),
            ScriptedReply::Text("after xml".to_string()),
        ],
    )?;
    let session = processor
        .session_manager
        .create_session(working_dir)
        .expect("session created");

    let reply = processor
        .process_message(
            &session.id,
            "recover xml",
            &make_agent(),
            Arc::new(AtomicBool::new(false)),
        )
        .await
        .expect("xml recovery turn succeeds");
    assert_eq!(
        captured_count(&captured),
        2,
        "the recovered call runs a step"
    );
    assert!(reply.text_content().contains("after xml"));
    assert!(collect_events(&mut rx).tool_result);
    Ok(())
}

/// A bare JSON array of tool-call objects is recovered into two calls.
#[tokio::test]
async fn test_bare_json_array_toolcall_recovery() -> Result<()> {
    let event_bus = Arc::new(EventBus::new(4096));
    let (processor, working_dir, captured, _dir) = make_plain(
        event_bus.clone(),
        vec![
            ScriptedReply::Text(
                r#"[{"name":"think","arguments":{"thought":"a"}},{"name":"calculator","arguments":{"expression":"2+2"}}]"#
                    .to_string(),
            ),
            ScriptedReply::Text("after json".to_string()),
        ],
    )?;
    let session = processor
        .session_manager
        .create_session(working_dir)
        .expect("session created");

    let reply = processor
        .process_message(
            &session.id,
            "recover json",
            &make_agent(),
            Arc::new(AtomicBool::new(false)),
        )
        .await
        .expect("json recovery turn succeeds");
    assert_eq!(captured_count(&captured), 2);
    assert!(reply.text_content().contains("after json"));
    Ok(())
}

/// A mixed JSON array (one entry is not a tool call) is treated as prose, not a
/// partial invocation, so the turn ends with the text.
#[tokio::test]
async fn test_mixed_json_array_not_recovered() -> Result<()> {
    let event_bus = Arc::new(EventBus::new(4096));
    let (processor, working_dir, captured, _dir) = make_plain(
        event_bus.clone(),
        vec![ScriptedReply::Text(
            r#"[{"name":"think","arguments":{"thought":"x"}},{"nope":1}]"#.to_string(),
        )],
    )?;
    let session = processor
        .session_manager
        .create_session(working_dir)
        .expect("session created");

    let reply = processor
        .process_message(
            &session.id,
            "mixed array",
            &make_agent(),
            Arc::new(AtomicBool::new(false)),
        )
        .await
        .expect("mixed-array turn succeeds");
    assert_eq!(captured_count(&captured), 1, "no recovery, no extra step");
    assert!(
        reply.text_content().contains("nope"),
        "the mixed array is kept as prose"
    );
    Ok(())
}

// ---------------------------------------------------------------------------
// Schema violation + unknown-tool suggestion
// ---------------------------------------------------------------------------

/// A tool call missing a required argument receives a corrective schema error
/// and the loop continues.
#[tokio::test]
async fn test_schema_violation_recovered() -> Result<()> {
    let event_bus = Arc::new(EventBus::new(4096));
    let mut rx = event_bus.subscribe();
    let (processor, working_dir, captured, _dir) = make_plain(
        event_bus.clone(),
        vec![
            ScriptedReply::ToolCall {
                name: "read".to_string(),
                args: "{}".to_string(),
            },
            ScriptedReply::Text("recovered".to_string()),
        ],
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
        .expect("schema-violation turn does not fail");
    assert_eq!(captured_count(&captured), 2);
    assert_eq!(reply.text_content(), "recovered");
    assert!(collect_events(&mut rx).tool_call_end);
    Ok(())
}

/// An unknown tool name whose nearest neighbour exists yields a "did you mean"
/// suggestion and the loop continues.
#[tokio::test]
async fn test_unknown_tool_suggestion_recovered() -> Result<()> {
    let event_bus = Arc::new(EventBus::new(4096));
    let mut rx = event_bus.subscribe();
    let (processor, working_dir, captured, _dir) = make_plain(
        event_bus.clone(),
        vec![
            ScriptedReply::ToolCall {
                name: "reed".to_string(),
                args: r#"{"path": "x"}"#.to_string(),
            },
            ScriptedReply::Text("recovered from typo".to_string()),
        ],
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
        .expect("unknown-tool turn does not fail");
    assert_eq!(captured_count(&captured), 2);
    assert!(reply.text_content().contains("recovered from typo"));
    assert!(collect_events(&mut rx).tool_call_end);
    Ok(())
}

// ---------------------------------------------------------------------------
// Parallel tool calls
// ---------------------------------------------------------------------------

/// Two tool calls in one step with parallel execution enabled both run and a
/// single `ToolCallBatch` is published.
#[tokio::test]
async fn test_parallel_tool_calls_batch() -> Result<()> {
    let event_bus = Arc::new(EventBus::new(4096));
    let mut rx = event_bus.subscribe();
    let config: CodemasonConfig =
        serde_json::from_str(r#"{"experimental":{"parallel_tool_calls":true}}"#).expect("config");
    let (processor, working_dir, captured, _dir) = make_processor(
        event_bus.clone(),
        vec![
            ScriptedReply::Tools(vec![
                ("think".to_string(), r#"{"thought": "a"}"#.to_string()),
                (
                    "calculator".to_string(),
                    r#"{"expression": "1+1"}"#.to_string(),
                ),
            ]),
            ScriptedReply::Text("parallel done".to_string()),
        ],
        Vec::new(),
        false,
        StreamConfig {
            max_retries: 0,
            retry_backoff_secs: 0,
            ..Default::default()
        },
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
            "parallel",
            &make_agent(),
            Arc::new(AtomicBool::new(false)),
        )
        .await
        .expect("parallel-call turn succeeds");
    assert_eq!(captured_count(&captured), 2);
    assert_eq!(reply.text_content(), "parallel done");
    let seen = collect_events(&mut rx);
    assert!(seen.tool_call_batch, "a single batch is published");
    assert!(seen.tool_result);
    Ok(())
}

// ---------------------------------------------------------------------------
// Tool-call args accumulation cap
// ---------------------------------------------------------------------------

/// A tool-call delta past the 1 MiB accumulation cap is truncated, the args
/// parse fails, and the model receives a corrective error before recovering.
#[tokio::test]
async fn test_tool_call_args_cap_truncates_and_recovers() -> Result<()> {
    let event_bus = Arc::new(EventBus::new(4096));
    let (processor, working_dir, captured, _dir) = make_plain(
        event_bus.clone(),
        vec![
            ScriptedReply::Events(vec![
                StreamEvent::ToolCallStart {
                    id: "c1".to_string(),
                    name: "read".to_string(),
                },
                StreamEvent::ToolCallDelta {
                    id: "c1".to_string(),
                    // Just over the 1 MiB (1_048_576 byte) cap so the guard trips.
                    args_json: "x".repeat(1_048_600),
                },
                StreamEvent::ToolCallEnd {
                    id: "c1".to_string(),
                },
                StreamEvent::Usage {
                    input_tokens: 1,
                    output_tokens: 1,
                },
                StreamEvent::Finish {
                    reason: FinishReason::ToolUse,
                },
            ]),
            ScriptedReply::Text("recovered after cap".to_string()),
        ],
    )?;
    let session = processor
        .session_manager
        .create_session(working_dir)
        .expect("session created");

    let (result, logs) = Box::pin(with_event_capture(processor.process_message(
        &session.id,
        "oversized args",
        &make_agent(),
        Arc::new(AtomicBool::new(false)),
    )))
    .await;
    let reply = result.expect("capped-args turn does not fail");
    assert_eq!(captured_count(&captured), 2);
    assert!(reply.text_content().contains("recovered after cap"));
    // The cap itself must trip: the oversized delta is dropped and the once
    // per-call warning records that the accumulation was truncated.
    assert!(
        logs.iter()
            .any(|line| line.contains("tool-call arguments exceeded the accumulation cap")),
        "the 1 MiB args cap must drop the oversized delta; logs: {logs:?}"
    );
    // The truncated args must fail the dispatch parse and reach the model as a
    // corrective error on the refused `read` call.
    let state = reply
        .parts
        .iter()
        .find_map(|part| match part {
            MessagePart::ToolCall { tool, state, .. } if tool == "read" => Some(state.as_ref()),
            _ => None,
        })
        .expect("the refused read call is recorded");
    assert_eq!(state.status, ToolCallStatus::Error);
    assert!(
        state
            .error
            .as_deref()
            .unwrap_or_default()
            .contains("Invalid arguments"),
        "the refusal must be the corrective parse error: {:?}",
        state.error
    );
    Ok(())
}

// ---------------------------------------------------------------------------
// Turn-to-turn history cache
// ---------------------------------------------------------------------------

/// Two sequential turns reuse the per-session chat-message cache; both succeed.
#[tokio::test]
async fn test_second_turn_reuses_history_cache() -> Result<()> {
    let event_bus = Arc::new(EventBus::new(4096));
    let (processor, working_dir, captured, _dir) = make_plain(
        event_bus.clone(),
        vec![
            ScriptedReply::Text("first".to_string()),
            ScriptedReply::Text("second".to_string()),
        ],
    )?;
    let session = processor
        .session_manager
        .create_session(working_dir)
        .expect("session created");

    let first = processor
        .process_message(
            &session.id,
            "one",
            &make_agent(),
            Arc::new(AtomicBool::new(false)),
        )
        .await
        .expect("first turn succeeds");
    let second = processor
        .process_message(
            &session.id,
            "two",
            &make_agent(),
            Arc::new(AtomicBool::new(false)),
        )
        .await
        .expect("second turn succeeds");

    assert_eq!(first.text_content(), "first");
    assert_eq!(second.text_content(), "second");
    assert_eq!(captured_count(&captured), 2);
    // The second request carries the accumulated history (user + assistant + user).
    let requests = captured_requests(&captured);
    assert!(
        requests[1].messages.len() >= 3,
        "history grows across turns"
    );
    Ok(())
}

// ---------------------------------------------------------------------------
// Interim persistence of a tool-call part
// ---------------------------------------------------------------------------

/// A tool step persists the interim assistant row with a completed `ToolCall`
/// part before the final save.
#[tokio::test]
async fn test_tool_step_records_completed_toolcall_part() -> Result<()> {
    let event_bus = Arc::new(EventBus::new(4096));
    let (processor, working_dir, _captured, _dir) = make_plain(
        event_bus.clone(),
        vec![
            ScriptedReply::ToolCall {
                name: "think".to_string(),
                args: r#"{"thought": "persisted"}"#.to_string(),
            },
            ScriptedReply::Text("finished".to_string()),
        ],
    )?;
    let session = processor
        .session_manager
        .create_session(working_dir)
        .expect("session created");

    let reply = processor
        .process_message(
            &session.id,
            "persist",
            &make_agent(),
            Arc::new(AtomicBool::new(false)),
        )
        .await
        .expect("turn succeeds");

    assert!(matches!(
        reply.parts.iter().find_map(|p| match p {
            MessagePart::ToolCall { tool, state, .. } if tool == "think" => {
                Some(state.status.clone())
            }
            _ => None,
        }),
        Some(ToolCallStatus::Completed)
    ));
    Ok(())
}

// ---------------------------------------------------------------------------
// FR-007 (uniformtools T-012): the loop reaches a call's arguments through the
// one shared decoder, so a provider quirk no longer looks like a broken call.
// ---------------------------------------------------------------------------

/// Empty and whitespace-only argument text decodes to `{}`, so a parameterless
/// tool runs instead of failing - and it runs through the same gate a real
/// object does, not the corrective-error branch.
#[tokio::test]
async fn test_whitespace_arguments_run_the_tool_with_an_empty_object() -> Result<()> {
    let event_bus = Arc::new(EventBus::new(4096));
    let mut rx = event_bus.subscribe();
    let (processor, working_dir, captured, _dir) = make_plain(
        event_bus.clone(),
        vec![
            ScriptedReply::ToolCall {
                name: "tool_info".to_string(),
                args: "  \n\t ".to_string(),
            },
            ScriptedReply::Text("listed".to_string()),
        ],
    )?;
    let session = processor
        .session_manager
        .create_session(working_dir)
        .expect("session created");

    let reply = processor
        .process_message(
            &session.id,
            "list the tools",
            &make_agent(),
            Arc::new(AtomicBool::new(false)),
        )
        .await
        .expect("whitespace-argument turn succeeds");

    // The tool ran: `tool_info` takes no parameters and succeeds on `{}`.
    assert_eq!(
        captured_count(&captured),
        2,
        "the tool result is fed back for a second step"
    );
    assert_eq!(reply.text_content(), "listed");
    let state = reply
        .parts
        .iter()
        .find_map(|p| match p {
            MessagePart::ToolCall { tool, state, .. } if tool == "tool_info" => Some(state.clone()),
            _ => None,
        })
        .expect("the tool call is recorded");
    assert_eq!(
        state.status,
        ToolCallStatus::Completed,
        "whitespace arguments must decode to an empty object, not a corrective \
         error (FR-007): {:?}",
        state.error
    );
    assert_eq!(state.input, serde_json::json!({}));
    let seen = collect_events(&mut rx);
    assert!(seen.tool_call_end, "the call closes out");
    assert!(!seen.agent_error, "no corrective error is raised");
    Ok(())
}

/// A double-encoded argument payload (a JSON string holding the object) decodes
/// to that object, so the tool receives the arguments the server meant.
#[tokio::test]
async fn test_encoded_string_arguments_run_the_tool_decoded() -> Result<()> {
    let event_bus = Arc::new(EventBus::new(4096));
    let (processor, working_dir, _captured, _dir) = make_plain(
        event_bus.clone(),
        vec![
            ScriptedReply::ToolCall {
                name: "think".to_string(),
                // The server put the argument object inside a string field.
                args: serde_json::to_string(r#"{"thought":"decoded"}"#).expect("encode"),
            },
            ScriptedReply::Text("thought about it".to_string()),
        ],
    )?;
    let session = processor
        .session_manager
        .create_session(working_dir)
        .expect("session created");

    let reply = processor
        .process_message(
            &session.id,
            "think",
            &make_agent(),
            Arc::new(AtomicBool::new(false)),
        )
        .await
        .expect("encoded-string turn succeeds");

    let state = reply
        .parts
        .iter()
        .find_map(|p| match p {
            MessagePart::ToolCall { tool, state, .. } if tool == "think" => Some(state.clone()),
            _ => None,
        })
        .expect("the tool call is recorded");
    assert_eq!(
        state.status,
        ToolCallStatus::Completed,
        "an encoded-string payload must decode to its object (FR-007): {:?}",
        state.error
    );
    assert_eq!(
        state.input,
        serde_json::json!({"thought": "decoded"}),
        "the tool received the decoded object, not the wire string"
    );
    Ok(())
}

/// A payload that is valid JSON but not an object is still refused with the
/// corrective error, so accepting more shapes did not make a bare array or a
/// number executable.
#[tokio::test]
async fn test_non_object_arguments_are_still_refused() -> Result<()> {
    let event_bus = Arc::new(EventBus::new(4096));
    let (processor, working_dir, captured, _dir) = make_plain(
        event_bus.clone(),
        vec![
            ScriptedReply::ToolCall {
                name: "tool_info".to_string(),
                args: "[1, 2]".to_string(),
            },
            ScriptedReply::Text("retried".to_string()),
        ],
    )?;
    let session = processor
        .session_manager
        .create_session(working_dir)
        .expect("session created");

    let reply = processor
        .process_message(
            &session.id,
            "list the tools",
            &make_agent(),
            Arc::new(AtomicBool::new(false)),
        )
        .await
        .expect("non-object turn succeeds");

    assert_eq!(
        captured_count(&captured),
        2,
        "the corrective error goes back to the model for a retry"
    );
    assert_eq!(reply.text_content(), "retried");
    let state = reply
        .parts
        .iter()
        .find_map(|p| match p {
            MessagePart::ToolCall { tool, state, .. } if tool == "tool_info" => Some(state.clone()),
            _ => None,
        })
        .expect("the refused call is recorded");
    assert_eq!(state.status, ToolCallStatus::Error);
    let error = state.error.expect("the correction is recorded");
    assert!(
        error.contains("an array"),
        "the corrective message names what was found (FR-008): {error}"
    );
    assert!(
        error.contains("tool_info"),
        "the corrective message names the tool: {error}"
    );
    assert!(
        error.contains("resend"),
        "the corrective message tells the model how to fix the call (FR-008): {error}"
    );
    assert_eq!(
        refusal_results(&captured, 1),
        vec![true],
        "the refused call's tool result is marked is_error (FR-014), not presented \
         as a completed call"
    );
    Ok(())
}

/// The FR-009 corrective error names the offending parameter and its declared
/// type, and the result it produces carries `is_error` (FR-014) - one refusal
/// value drives the sentence, the status and the flag, so the wire form and the
/// record cannot disagree.
#[tokio::test]
async fn test_schema_violation_names_the_parameter_and_is_marked_on_the_wire() -> Result<()> {
    let event_bus = Arc::new(EventBus::new(4096));
    let (processor, working_dir, captured, _dir) = make_plain(
        event_bus.clone(),
        vec![
            ScriptedReply::ToolCall {
                // `move_file` requires both `source` and `destination`.
                name: "move_file".to_string(),
                args: r#"{"source": "a.txt"}"#.to_string(),
            },
            ScriptedReply::Text("fixed it".to_string()),
        ],
    )?;
    let session = processor
        .session_manager
        .create_session(working_dir)
        .expect("session created");

    let reply = processor
        .process_message(
            &session.id,
            "move the file",
            &make_agent(),
            Arc::new(AtomicBool::new(false)),
        )
        .await
        .expect("schema-violation turn succeeds");

    assert_eq!(captured_count(&captured), 2, "the correction is fed back");
    assert_eq!(reply.text_content(), "fixed it");
    let state = reply
        .parts
        .iter()
        .find_map(|p| match p {
            MessagePart::ToolCall { tool, state, .. } if tool == "move_file" => Some(state.clone()),
            _ => None,
        })
        .expect("the refused call is recorded");
    assert_eq!(
        state.status,
        ToolCallStatus::Error,
        "a call that never ran is an error"
    );
    let error = state.error.expect("the correction is recorded");
    assert!(
        error.contains("tool 'move_file'"),
        "the sentence names the tool (FR-009): {error}"
    );
    assert!(
        error.contains("'destination'"),
        "the sentence names the offending parameter (FR-009): {error}"
    );
    assert!(
        error.contains("string"),
        "the sentence states the declared type (FR-009): {error}"
    );
    assert!(
        !error.contains("Invalid tool arguments:"),
        "the sentence comes from the shared constructor, not a second wording: {error}"
    );
    assert_eq!(
        refusal_results(&captured, 1),
        vec![true],
        "the refused call's tool result is marked is_error (FR-014)"
    );
    Ok(())
}

/// A refused call's tool result must be paired with its tool use in the next
/// request of the same turn. The refusal branch used to `continue` before the
/// `ToolUse` part was pushed, so the provider received a `tool_result` whose
/// `tool_use_id` matched no `tool_use` - which Anthropic and OpenAI-style APIs
/// reject with a 400.
#[tokio::test]
async fn test_refused_call_tool_result_has_matching_tool_use() -> Result<()> {
    let event_bus = Arc::new(EventBus::new(4096));
    let (processor, working_dir, captured, _dir) = make_plain(
        event_bus.clone(),
        vec![
            ScriptedReply::ToolCall {
                name: "tool_info".to_string(),
                args: "[1, 2]".to_string(),
            },
            ScriptedReply::Text("retried".to_string()),
        ],
    )?;
    let session = processor
        .session_manager
        .create_session(working_dir)
        .expect("session created");
    processor
        .process_message(
            &session.id,
            "list the tools",
            &make_agent(),
            Arc::new(AtomicBool::new(false)),
        )
        .await
        .expect("refused turn succeeds");

    let requests = captured_requests(&captured);
    let second = requests.get(1).expect("a second request was sent");
    let parts: Vec<&ContentPart> = second
        .messages
        .iter()
        .filter_map(|m| match &m.content {
            ChatContent::Parts(parts) => Some(parts),
            ChatContent::Text(_) => None,
        })
        .flatten()
        .collect();
    let result_ids: Vec<&String> = parts
        .iter()
        .filter_map(|p| match p {
            ContentPart::ToolResult { tool_use_id, .. } => Some(tool_use_id),
            _ => None,
        })
        .collect();
    assert_eq!(
        result_ids.len(),
        1,
        "the refusal is sent back as one result"
    );
    for id in result_ids {
        assert!(
            parts
                .iter()
                .any(|p| matches!(p, ContentPart::ToolUse { id: use_id, .. } if use_id == id)),
            "tool_result {id} has no matching tool_use in the same request"
        );
    }
    // The refused `[1, 2]` arguments are not an object; Anthropic rejects a
    // non-object `tool_use.input` with a 400, so the provider-facing block
    // must carry an object even though the record keeps the original value.
    for p in &parts {
        if let ContentPart::ToolUse { id, input, .. } = p {
            assert!(
                input.is_object(),
                "tool_use {id} input must be an object, got {input}"
            );
        }
    }
    Ok(())
}

/// A stream that stops sending data is retried once the stall timeout fires.
/// The synthesised stall error used to leave the inner read loop running: it
/// polled the stalled stream again, timed out again and published another
/// "will retry" notice every stall period, so the turn never ended.
#[tokio::test]
async fn test_stalled_stream_is_retried_not_polled_forever() -> Result<()> {
    let event_bus = Arc::new(EventBus::new(4096));
    let (processor, working_dir, captured, _dir) = make_processor(
        event_bus.clone(),
        vec![
            ScriptedReply::Stall,
            ScriptedReply::Text("recovered".to_string()),
        ],
        Vec::new(),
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
    let mut agent = make_agent();
    agent.stall_timeout_secs = Some(1);

    let reply = tokio::time::timeout(
        std::time::Duration::from_secs(20),
        processor.process_message(
            &session.id,
            "hello",
            &agent,
            Arc::new(AtomicBool::new(false)),
        ),
    )
    .await
    .expect("a stalled stream must not hang the turn")
    .expect("the retried turn succeeds");

    assert_eq!(reply.text_content(), "recovered");
    assert_eq!(
        captured_count(&captured),
        2,
        "the stall triggered one retry"
    );
    Ok(())
}

/// A changed API key reaches the next turn. The warm client cache was keyed
/// only by `provider/model`, so after a key rotation every later turn kept
/// using the client built with the old key.
// The env lock is held across both awaited turns on purpose: the key each turn
// resolves must not change under it.
#[allow(clippy::await_holding_lock)]
#[tokio::test]
async fn test_rotated_api_key_rebuilds_the_cached_client() -> Result<()> {
    let _env = crate::global_env_lock();
    let event_bus = Arc::new(EventBus::new(4096));
    let (processor, working_dir, _captured, _dir) = make_plain(
        event_bus.clone(),
        vec![ScriptedReply::Text("ok".to_string())],
    )?;
    let session = processor
        .session_manager
        .create_session(working_dir)
        .expect("session created");
    let previous = std::env::var("OLLAMA_API_KEY").ok();

    let mut seen = Vec::new();
    for key in ["first-key", "second-key"] {
        // SAFETY: the binary-wide env lock is held for the whole test.
        unsafe { std::env::set_var("OLLAMA_API_KEY", key) };
        processor
            .process_message(
                &session.id,
                "hello",
                &make_agent(),
                Arc::new(AtomicBool::new(false)),
            )
            .await
            .expect("turn succeeds");
        let provider = processor
            .provider_registry
            .get(PROVIDER_ID)
            .and_then(|p| p.as_any_static().downcast_ref::<ScriptedProvider>())
            .expect("scripted provider");
        seen.push(
            provider
                .api_keys
                .lock()
                .expect("api keys lock")
                .last()
                .cloned()
                .unwrap_or_default(),
        );
    }
    match previous {
        // SAFETY: the binary-wide env lock is still held.
        Some(v) => unsafe { std::env::set_var("OLLAMA_API_KEY", v) },
        None => unsafe { std::env::remove_var("OLLAMA_API_KEY") },
    }

    assert_eq!(
        seen,
        vec!["first-key".to_string(), "second-key".to_string()],
        "the turn after a key change must build its client with the new key"
    );
    Ok(())
}

// ---------------------------------------------------------------------------
// Tool-budget fit (turn start)
// ---------------------------------------------------------------------------

/// A minimal MCP bridge tool, so the turn's tool surface carries a droppable
/// definition.
struct DummyMcpTool(&'static str);

#[async_trait::async_trait]
impl tool::Tool for DummyMcpTool {
    fn name(&self) -> &str {
        self.0
    }

    fn description(&self) -> &'static str {
        "an MCP bridge tool"
    }

    fn parameters_schema(&self) -> serde_json::Value {
        serde_json::json!({"type": "object"})
    }

    fn permission_category(&self) -> &'static str {
        "none"
    }

    async fn execute(
        &self,
        _input: serde_json::Value,
        _ctx: &tool::ToolContext,
    ) -> Result<tool::ToolOutput> {
        Ok(tool::ToolOutput {
            content: "ok".to_string(),
            metadata: None,
        })
    }
}

/// A request that cannot be made to fit even after dropping every MCP tool keeps
/// its tools and says the request does not fit: it must not strip the MCP tools
/// and publish a notice claiming that made it fit.
#[tokio::test]
async fn test_turn_that_cannot_fit_keeps_mcp_tools_and_says_so() -> Result<()> {
    let event_bus = Arc::new(EventBus::new(4096));
    let mut rx = event_bus.subscribe();
    // Auto-compaction off, and a context window whose input budget (900) is
    // below the built-in tool schemas alone, so no drop can make the request fit.
    let config: CodemasonConfig =
        serde_json::from_str(r#"{"compaction":{"auto":false}}"#).expect("config");
    let (processor, working_dir, captured, _dir) = make_processor(
        event_bus.clone(),
        vec![ScriptedReply::Text("done".to_string())],
        Vec::new(),
        false,
        StreamConfig {
            max_retries: 0,
            retry_backoff_secs: 0,
            ..Default::default()
        },
        1_000,
        config,
    )?;
    processor
        .tool_registry
        .register(Arc::new(DummyMcpTool("mcp_test_echo")));
    let session = processor
        .session_manager
        .create_session(working_dir)
        .expect("session created");

    processor
        .process_message(
            &session.id,
            "go",
            &make_agent(),
            Arc::new(AtomicBool::new(false)),
        )
        .await
        .expect("turn succeeds");

    let seen = collect_events(&mut rx);
    assert!(
        seen.notices
            .iter()
            .any(|notice| notice.contains("even after dropping all 1 optional tool definition(s)")),
        "the turn must say the request does not fit: {:?}",
        seen.notices
    );
    assert!(
        !seen
            .notices
            .iter()
            .any(|notice| notice.contains("to fit what the provider")),
        "a request that cannot fit must not report a successful fit: {:?}",
        seen.notices
    );
    let sent = captured_requests(&captured);
    assert_eq!(sent.len(), 1, "one request was sent");
    assert!(
        sent[0].tools.iter().any(|t| t.name == "mcp_test_echo"),
        "the MCP tool must stay on the wire when dropping it cannot help"
    );
    Ok(())
}

/// The tool-budget fit runs per step, after the pre-send compaction: a session
/// whose stored history is over the window is compacted first, and the MCP tool
/// that would have been dropped for the pre-compaction request is still offered
/// on the request that is actually sent.
#[tokio::test]
async fn test_mcp_tools_survive_when_compaction_brings_the_request_under_budget() -> Result<()> {
    let event_bus = Arc::new(EventBus::new(4096));
    let mut rx = event_bus.subscribe();
    let config: CodemasonConfig =
        serde_json::from_str(r#"{"compaction":{"auto":true,"threshold":0.7}}"#).expect("config");
    let (processor, working_dir, captured, _dir) = make_processor(
        event_bus.clone(),
        vec![
            ScriptedReply::Text("summary of earlier work".to_string()),
            ScriptedReply::Text("main reply".to_string()),
        ],
        Vec::new(),
        false,
        StreamConfig {
            max_retries: 0,
            retry_backoff_secs: 0,
            ..Default::default()
        },
        300_000,
        config,
    )?;
    processor
        .tool_registry
        .register(Arc::new(DummyMcpTool("mcp_test_echo")));
    let session = processor
        .session_manager
        .create_session(working_dir)
        .expect("session created");

    // 1.2M characters of history: over the 70% compaction trigger (~210k tokens
    // at 4 chars/token) and far over the fit budget (~486k tokens at 2.4).
    let pad = "x".repeat(4_000);
    for i in 0..300 {
        let role = if i % 2 == 0 {
            Role::User
        } else {
            Role::Assistant
        };
        let msg = Message::new(
            &session.id,
            role,
            vec![MessagePart::Text {
                text: format!("m{i} {pad}"),
            }],
        );
        processor
            .session_manager
            .storage()
            .create_message(&msg)
            .expect("seed message");
    }

    let reply = processor
        .process_message(
            &session.id,
            "continue",
            &make_agent(),
            Arc::new(AtomicBool::new(false)),
        )
        .await
        .expect("compacted turn succeeds");
    assert_eq!(reply.text_content(), "main reply");

    let requests = captured_requests(&captured);
    assert_eq!(
        requests.len(),
        2,
        "one summary request then the main request"
    );
    let main = &requests[1];
    assert!(
        main.tools.iter().any(|t| t.name == "mcp_test_echo"),
        "the MCP tool must survive: the compacted request fits the budget"
    );
    assert!(
        main.system
            .as_deref()
            .is_some_and(|prompt| prompt.contains("mcp_test_echo")),
        "the prompt names the tool the wire list carries"
    );
    let seen = collect_events(&mut rx);
    assert!(
        !seen
            .notices
            .iter()
            .any(|notice| notice.contains("Dropped ")),
        "no drop notice when the compacted request fits: {:?}",
        seen.notices
    );
    Ok(())
}

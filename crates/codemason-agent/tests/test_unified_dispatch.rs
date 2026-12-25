//! End-to-end coverage for the one ordered dispatch pipeline (spec
//! `uniformtools` FR-012, FR-021; T-014).
//!
//! FR-012 requires every tool call - sequential or concurrent - to run through
//! one pipeline whose stages are `decode -> schema -> unknown-tool -> ... ->
//! permission -> backend`, and FR-021 requires an unregistered name to execute
//! nothing while naming the closest registered name when one is close enough.
//!
//! These cases pin what a caller can observe:
//!
//! * an unknown name never executes anything, is recorded as an error, and its
//!   corrective result offers the closest registered name;
//! * an unknown name with no near neighbour says so without inventing a
//!   suggestion;
//! * the pipeline's stages are ordered, not merely present: a call refused by
//!   the schema never reaches the pre-tool hooks or the permission prompt;
//! * the same scripted step produces the same sequence of outcomes whether the
//!   session runs the calls sequentially or concurrently - so the two paths
//!   cannot drift apart;
//! * the agent loop itself duplicates no stage: it calls the one stage body, and
//!   that body names each stage exactly once, in order (source guards).
//!
//! The stage *ordering* lives in `src/session/dispatch.rs`, which the loop now
//! calls once per call for both arms: the sequential arm awaits the pipeline's
//! future and the concurrent arm collects it into `join_all`, so neither can run
//! a stage the other does not. The source guards below read that module and the
//! loop's single call site; the behavioural cases pin what a caller observes.
//! See `specs/uniformtools/T-014-DISPATCH-PIPELINE.md`.
//!
//! Every case uses offline tools (`think`, `calculator`) or a tool that refuses
//! before executing, so nothing here touches the network or writes to the
//! repository.

#[path = "support/processor_fixture.rs"]
mod processor_fixture;

use std::collections::HashMap;
use std::pin::Pin;
use std::sync::Arc;
use std::sync::Mutex;
use std::sync::atomic::{AtomicBool, AtomicU32, Ordering};

use anyhow::Result;
use codemason_agent::agent::{AgentInfo, ModelRef};
use codemason_agent::event::{Event, EventBus};
use codemason_agent::llm::{ChatRequest, LlmClient, LlmFinishReason, StreamEvent};
use codemason_agent::message::{Message, MessagePart, ToolCallStatus};
use codemason_agent::permission::PermissionChecker;
use codemason_agent::provider::{ModelInfo, Provider, ProviderRegistry};
use codemason_agent::session::SessionManager;
use codemason_agent::session::processor::SessionProcessor;
use codemason_agent::storage::Storage;
use codemason_agent::tool;
use codemason_config::permission::{Permission, PermissionAction, PermissionRule};
use codemason_config::{Capabilities, Config as CodemasonConfig, Cost, StreamConfig};
use futures::stream;

const PROVIDER_ID: &str = "ollama";
const MODEL_ID: &str = "qwen3:latest";

// ---------------------------------------------------------------------------
// Scripted provider / client
// ---------------------------------------------------------------------------

/// One scripted turn: either a text reply, or one-or-more tool calls.
#[derive(Clone, Debug)]
enum ScriptedReply {
    /// Text-only response ending with `Finish { Stop }`.
    Text(String),
    /// One named tool call followed by `Finish { ToolUse }`.
    ToolCall { name: String, args: String },
    /// Several tool calls in a single streamed step, then `Finish { ToolUse }`.
    Tools(Vec<(String, String)>),
}

#[derive(Clone)]
struct ScriptedProvider {
    replies: Arc<Mutex<Vec<ScriptedReply>>>,
    call_count: Arc<AtomicU32>,
    captured: Arc<Mutex<Vec<ChatRequest>>>,
}

struct ScriptedClient {
    replies: Arc<Mutex<Vec<ScriptedReply>>>,
    call_count: Arc<AtomicU32>,
    captured: Arc<Mutex<Vec<ChatRequest>>>,
}

fn tool_call_events(id: &str, name: &str, args: &str) -> Vec<StreamEvent> {
    vec![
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
        let mut events: Vec<StreamEvent> = match &reply {
            ScriptedReply::Text(text) => vec![StreamEvent::TextDelta { text: text.clone() }],
            ScriptedReply::ToolCall { name, args } => tool_call_events("call_1", name, args),
            ScriptedReply::Tools(calls) => {
                let mut events = Vec::new();
                for (i, (name, args)) in calls.iter().enumerate() {
                    events.extend(tool_call_events(&format!("call_{i}"), name, args));
                }
                events
            }
        };
        events.push(StreamEvent::Usage {
            input_tokens: 10,
            output_tokens: 5,
        });
        let finish = match &reply {
            ScriptedReply::Text(_) => LlmFinishReason::Stop,
            ScriptedReply::ToolCall { .. } | ScriptedReply::Tools(_) => LlmFinishReason::ToolUse,
        };
        events.push(StreamEvent::Finish { reason: finish });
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
            call_count: Arc::clone(&self.call_count),
            captured: Arc::clone(&self.captured),
        }))
    }
}

// ---------------------------------------------------------------------------
// Harness
// ---------------------------------------------------------------------------

struct Harness {
    processor: SessionProcessor,
    working_dir: std::path::PathBuf,
    captured: Arc<Mutex<Vec<ChatRequest>>>,
    _dir: tempfile::TempDir,
}

/// Builds a processor with the given scripted replies and config JSON.
///
/// `rules` grant the permission categories the cases need; `auto_approve`
/// controls whether an `Ask` verdict would prompt (it is `false` in every case
/// that asserts a prompt was *not* raised, so a missing prompt is evidence that
/// the pipeline never reached the permission stage).
fn make_processor(
    event_bus: Arc<EventBus>,
    replies: Vec<ScriptedReply>,
    rules: Vec<PermissionRule>,
    auto_approve: bool,
    config_json: &str,
) -> Result<Harness> {
    let captured = Arc::new(Mutex::new(Vec::new()));
    let mut provider_registry = ProviderRegistry::new();
    provider_registry.register(Box::new(ScriptedProvider {
        replies: Arc::new(Mutex::new(replies)),
        call_count: Arc::new(AtomicU32::new(0)),
        captured: Arc::clone(&captured),
    }));

    let storage = Arc::new(Storage::open_in_memory().expect("in-memory storage"));
    let session_manager = Arc::new(SessionManager::new(storage, event_bus.clone()));
    let config: CodemasonConfig = serde_json::from_str(config_json).expect("valid config JSON");

    let processor = {
        let mut processor = processor_fixture::processor(
            session_manager,
            Arc::new(provider_registry),
            Arc::new(tool::create_default_registry()),
            Arc::new(parking_lot::RwLock::new(PermissionChecker::new(rules))),
            event_bus,
            Some(config),
        );
        processor.stream_config = StreamConfig {
            max_retries: 0,
            retry_backoff_secs: 0,
            ..Default::default()
        };
        processor.auto_approve = auto_approve;
        processor
    };
    let tmp = crate::test_temp_dir().expect("tempdir");
    Ok(Harness {
        processor,
        working_dir: tmp.path().to_path_buf(),
        captured,
        _dir: tmp,
    })
}

fn make_agent() -> AgentInfo {
    let mut agent = AgentInfo::new("general", "General");
    agent.model = Some(ModelRef {
        provider_id: PROVIDER_ID.to_string(),
        model_id: MODEL_ID.to_string(),
    });
    agent
}

/// The recorded status and error text of the first tool-call part.
fn first_tool_call_state(reply: &Message) -> Option<(String, ToolCallStatus, Option<String>)> {
    reply.parts.iter().find_map(|part| match part {
        MessagePart::ToolCall { tool, state, .. } => {
            Some((tool.clone(), state.status.clone(), state.error.clone()))
        }
        _ => None,
    })
}

/// Drains the bus and reports whether any permission prompt was published.
fn saw_permission_prompt(rx: &mut tokio::sync::broadcast::Receiver<Event>) -> bool {
    count_permission_requests(rx) > 0
}

/// Drains the bus and counts the permission prompts published on it.
fn count_permission_requests(rx: &mut tokio::sync::broadcast::Receiver<Event>) -> usize {
    let mut count = 0;
    while let Ok(event) = rx.try_recv() {
        if matches!(event, Event::PermissionRequested { .. }) {
            count += 1;
        }
    }
    count
}

// ---------------------------------------------------------------------------
// FR-021: an unknown tool name never executes, and offers the closest name
// ---------------------------------------------------------------------------

/// A hallucinated name close to a registered one executes nothing, is recorded
/// as an error, and its corrective result offers the registered spelling.
#[tokio::test]
async fn test_unknown_tool_is_refused_with_a_did_you_mean_hint() -> Result<()> {
    let event_bus = Arc::new(EventBus::new(4096));
    let harness = make_processor(
        event_bus,
        vec![
            ScriptedReply::ToolCall {
                name: "movefile".to_string(),
                args: r#"{"source": "a.txt", "destination": "b.txt"}"#.to_string(),
            },
            ScriptedReply::Text("recovered".to_string()),
        ],
        Vec::new(),
        false,
        "{}",
    )?;
    let session = harness
        .processor
        .session_manager
        .create_session(harness.working_dir.clone())
        .expect("session created");

    let reply = harness
        .processor
        .process_message(
            &session.id,
            "rename it",
            &make_agent(),
            Arc::new(AtomicBool::new(false)),
        )
        .await
        .expect("an unknown tool name must not fail the turn");

    assert_eq!(
        reply.text_content(),
        "recovered",
        "the refusal is an observation the model can act on"
    );
    let (tool, status, error) =
        first_tool_call_state(&reply).expect("the refused call is still recorded");
    assert_eq!(tool, "movefile", "the record names what the model sent");
    assert_eq!(
        status,
        ToolCallStatus::Error,
        "a refused call is recorded as an error (FR-014)"
    );
    let message = error.unwrap_or_default();
    assert!(
        message.contains("Unknown tool: 'movefile'"),
        "the refusal names the unknown tool: {message}"
    );
    assert!(
        message.contains("Did you mean 'move_file'?"),
        "the refusal offers the closest registered name: {message}"
    );
    assert!(
        message.contains("not executed"),
        "the refusal says nothing ran: {message}"
    );

    // Nothing ran: neither the rename nor any other tool.
    assert!(
        !harness.working_dir.join("b.txt").exists(),
        "the unknown tool must not execute"
    );
    assert_eq!(
        harness.captured.lock().expect("captured lock").len(),
        2,
        "one tool step and one text step: the loop continued"
    );
    Ok(())
}

/// A name with no near neighbour is refused without inventing a suggestion.
#[tokio::test]
async fn test_unknown_tool_with_no_near_neighbour_offers_no_suggestion() -> Result<()> {
    let event_bus = Arc::new(EventBus::new(4096));
    let harness = make_processor(
        event_bus,
        vec![
            ScriptedReply::ToolCall {
                name: "zwxyz".to_string(),
                args: "{}".to_string(),
            },
            ScriptedReply::Text("recovered".to_string()),
        ],
        Vec::new(),
        false,
        "{}",
    )?;
    let session = harness
        .processor
        .session_manager
        .create_session(harness.working_dir.clone())
        .expect("session created");

    let reply = harness
        .processor
        .process_message(
            &session.id,
            "do something odd",
            &make_agent(),
            Arc::new(AtomicBool::new(false)),
        )
        .await
        .expect("turn continues");

    let (_, status, error) = first_tool_call_state(&reply).expect("the call is recorded");
    assert_eq!(status, ToolCallStatus::Error);
    let message = error.unwrap_or_default();
    assert!(
        message.contains("Unknown tool: 'zwxyz'"),
        "the refusal names the tool: {message}"
    );
    assert!(
        !message.contains("Did you mean"),
        "nothing is close enough, so no suggestion is invented: {message}"
    );
    Ok(())
}

// ---------------------------------------------------------------------------
// FR-012: the stages are ordered, not merely present
// ---------------------------------------------------------------------------

/// A call that violates the tool's schema is refused *before* the pre-tool hooks
/// and *before* the permission prompt: the hook's marker file is never written
/// and no `PermissionRequested` is published, even though the call's category
/// would have prompted.
#[tokio::test]
async fn test_schema_violation_stops_before_hooks_and_permissions() -> Result<()> {
    let event_bus = Arc::new(EventBus::new(4096));
    let mut rx = event_bus.subscribe();
    let marker_dir = crate::test_temp_dir().expect("marker dir");
    let marker = marker_dir.path().join("hook-ran");
    // A `pre_tool_use` hook that records that it ran, for every tool.
    let config = serde_json::json!({
        "hooks": [{
            "trigger": "pre_tool_use",
            // Forward slashes: hooks run in a POSIX shell, which reads a
            // Windows `\` as an escape and would touch a different path.
            "command": format!("touch '{}'", marker.display().to_string().replace('\\', "/")),
            "timeout_secs": 5,
        }]
    })
    .to_string();
    let harness = make_processor(
        event_bus,
        vec![
            // `move_file` requires both `source` and `destination`; the schema
            // refusal must stop the call before either guard below runs.
            ScriptedReply::ToolCall {
                name: "move_file".to_string(),
                args: r#"{"source": "a.txt"}"#.to_string(),
            },
            ScriptedReply::Text("recovered".to_string()),
        ],
        // No rules and no auto-approve: any `Ask` would raise a prompt.
        Vec::new(),
        false,
        &config,
    )?;
    let session = harness
        .processor
        .session_manager
        .create_session(harness.working_dir.clone())
        .expect("session created");

    let reply = harness
        .processor
        .process_message(
            &session.id,
            "rename it",
            &make_agent(),
            Arc::new(AtomicBool::new(false)),
        )
        .await
        .expect("turn continues");

    let (_, status, error) = first_tool_call_state(&reply).expect("the call is recorded");
    assert_eq!(status, ToolCallStatus::Error);
    let message = error.unwrap_or_default();
    assert!(
        message.contains("tool 'move_file'") && message.contains("'destination'"),
        "the schema refusal names the tool and the offending parameter: {message}"
    );

    assert!(
        !marker.exists(),
        "the PreToolUse hook must not run for a call the schema already refused"
    );
    assert!(
        !saw_permission_prompt(&mut rx),
        "the permission stage must not be reached for a call the schema already refused"
    );
    Ok(())
}

/// A required argument the call never sent is refused, and the refusal names the
/// key the call supplied in its place.
///
/// This is the shape recorded in production: a model reused `file_path` for a
/// tool that declares `path`, and the refusal named only `path` - so the retry
/// was a guess. `write` declares `path` with no alias, so it is the tool that
/// keeps this behaviour observable now that `read` accepts the alias.
#[tokio::test]
async fn test_missing_argument_refusal_names_the_key_the_call_supplied() -> Result<()> {
    let event_bus = Arc::new(EventBus::new(4096));
    let harness = make_processor(
        event_bus,
        vec![
            ScriptedReply::ToolCall {
                name: "write".to_string(),
                args: r#"{"file_path": "crates/x.rs", "content": "hi"}"#.to_string(),
            },
            ScriptedReply::Text("recovered".to_string()),
        ],
        Vec::new(),
        false,
        "{}",
    )?;
    let session = harness
        .processor
        .session_manager
        .create_session(harness.working_dir.clone())
        .expect("session created");

    let reply = harness
        .processor
        .process_message(
            &session.id,
            "write it",
            &make_agent(),
            Arc::new(AtomicBool::new(false)),
        )
        .await
        .expect("a bad argument must not fail the turn");

    let (tool, status, error) = first_tool_call_state(&reply).expect("the call is recorded");
    assert_eq!(tool, "Write");
    assert_eq!(status, ToolCallStatus::Error);
    let message = error.unwrap_or_default();
    assert!(
        message.contains("missing required parameter 'path'"),
        "the refusal names the required parameter: {message}"
    );
    assert!(
        message.contains("supplied 'file_path'"),
        "the refusal names the key the call sent, so the retry is a rename rather \
         than a guess: {message}"
    );
    assert!(
        message.contains("not executed"),
        "a refused call says it did not run: {message}"
    );
    Ok(())
}

/// `read` accepts `file_path` as the deprecated alias its schema declares, so the
/// call the pipeline used to refuse now reads the file.
///
/// The alias exists because models reuse the `Edit`/`multi_edit` spelling; the
/// canonical `path` is what the schema advertises, so the answer carries a
/// `deprecation_warning` naming it rather than silently accepting a second
/// vocabulary.
#[tokio::test]
async fn test_read_accepts_file_path_as_a_deprecated_alias() -> Result<()> {
    let event_bus = Arc::new(EventBus::new(4096));
    let harness = make_processor(
        event_bus,
        vec![
            ScriptedReply::ToolCall {
                name: "read".to_string(),
                args: r#"{"file_path": "notes.txt", "num_lines": 20}"#.to_string(),
            },
            ScriptedReply::Text("read it".to_string()),
        ],
        // `file:read` is granted so the call reaches the tool rather than a prompt.
        vec![PermissionRule {
            permission: Permission::Custom("file:read".to_string()),
            pattern: Some("**".to_string()),
            action: PermissionAction::Allow,
        }],
        false,
        "{}",
    )?;
    std::fs::write(harness.working_dir.join("notes.txt"), "hello\n").expect("fixture written");
    let session = harness
        .processor
        .session_manager
        .create_session(harness.working_dir.clone())
        .expect("session created");

    let reply = harness
        .processor
        .process_message(
            &session.id,
            "read it",
            &make_agent(),
            Arc::new(AtomicBool::new(false)),
        )
        .await
        .expect("the turn runs");

    let part = reply
        .parts
        .iter()
        .find_map(|part| match part {
            MessagePart::ToolCall { tool, state, .. } if tool == "read" => Some(state),
            _ => None,
        })
        .expect("the call is recorded");
    assert_eq!(
        part.status,
        ToolCallStatus::Completed,
        "the alias is accepted, so the read runs: {:?}",
        part.error
    );
    let output = part.output.as_ref().expect("a completed call has output");
    assert!(
        output
            .get("deprecation_warning")
            .and_then(serde_json::Value::as_str)
            .is_some_and(|warning| warning.contains("`path`")),
        "the answer names the canonical parameter the caller should use: {output}"
    );
    Ok(())
}

/// An unknown name is refused before the permission prompt too, even when the
/// session has no rules and is not auto-approving.
#[tokio::test]
async fn test_unknown_tool_stops_before_the_permission_prompt() -> Result<()> {
    let event_bus = Arc::new(EventBus::new(4096));
    let mut rx = event_bus.subscribe();
    let harness = make_processor(
        event_bus,
        vec![
            ScriptedReply::ToolCall {
                name: "reed".to_string(),
                args: r#"{"path": "notes.txt"}"#.to_string(),
            },
            ScriptedReply::Text("recovered".to_string()),
        ],
        Vec::new(),
        false,
        "{}",
    )?;
    let session = harness
        .processor
        .session_manager
        .create_session(harness.working_dir.clone())
        .expect("session created");

    harness
        .processor
        .process_message(
            &session.id,
            "read it",
            &make_agent(),
            Arc::new(AtomicBool::new(false)),
        )
        .await
        .expect("turn continues");

    assert!(
        !saw_permission_prompt(&mut rx),
        "an unknown tool must be refused before the user is asked to approve it"
    );
    Ok(())
}

// ---------------------------------------------------------------------------
// FR-012: sequential and concurrent execution reach the same outcomes
// ---------------------------------------------------------------------------

/// Runs one scripted step of three calls - one that runs, one that violates its
/// schema, one that names no registered tool - and returns the per-call
/// `(tool, status, error)` sequence.
async fn run_mixed_step(parallel: bool) -> Result<Vec<(String, ToolCallStatus, Option<String>)>> {
    let event_bus = Arc::new(EventBus::new(4096));
    let config = serde_json::json!({
        "experimental": { "parallel_tool_calls": parallel }
    })
    .to_string();
    let harness = make_processor(
        event_bus,
        vec![
            ScriptedReply::Tools(vec![
                (
                    "calculator".to_string(),
                    r#"{"expression": "1+1"}"#.to_string(),
                ),
                (
                    "move_file".to_string(),
                    r#"{"source": "a.txt"}"#.to_string(),
                ),
                ("definitely_not_a_tool".to_string(), "{}".to_string()),
            ]),
            ScriptedReply::Text("done".to_string()),
        ],
        // `calculator` declares category `none`; nothing needs a prompt.
        Vec::new(),
        true,
        &config,
    )?;
    let session = harness
        .processor
        .session_manager
        .create_session(harness.working_dir.clone())
        .expect("session created");

    let reply = harness
        .processor
        .process_message(
            &session.id,
            "run three things",
            &make_agent(),
            Arc::new(AtomicBool::new(false)),
        )
        .await
        .expect("the step runs to completion in both modes");

    let mut outcomes: Vec<(String, ToolCallStatus, Option<String>)> = reply
        .parts
        .iter()
        .filter_map(|part| match part {
            MessagePart::ToolCall { tool, state, .. } => {
                Some((tool.clone(), state.status.clone(), state.error.clone()))
            }
            _ => None,
        })
        .collect();
    // The pipeline preserves provider ordering in both modes; sort by name only
    // so a scheduling difference cannot mask a stage difference.
    outcomes.sort_by(|a, b| a.0.cmp(&b.0));
    Ok(outcomes)
}

/// The same step produces the same per-call outcomes sequentially and
/// concurrently: one success, one schema refusal, one unknown-tool refusal, and
/// the refusals carry the same sentences in both modes.
#[tokio::test]
async fn test_sequential_and_parallel_paths_produce_the_same_outcomes() -> Result<()> {
    let sequential = run_mixed_step(false).await?;
    let parallel = run_mixed_step(true).await?;

    assert_eq!(
        sequential.len(),
        3,
        "all three calls are recorded in the sequential mode: {sequential:?}"
    );
    assert_eq!(
        parallel.len(),
        3,
        "all three calls are recorded in the concurrent mode: {parallel:?}"
    );

    let statuses = |outcomes: &[(String, ToolCallStatus, Option<String>)]| {
        outcomes
            .iter()
            .map(|(tool, status, _)| (tool.clone(), status.clone()))
            .collect::<Vec<_>>()
    };
    assert_eq!(
        statuses(&sequential),
        statuses(&parallel),
        "the two execution modes must reach the same verdict for every call"
    );
    assert_eq!(
        sequential[0].1,
        ToolCallStatus::Completed,
        "calculator ran: {:?}",
        sequential[0]
    );
    assert_eq!(
        sequential[1].1,
        ToolCallStatus::Error,
        "move_file was refused by the schema: {:?}",
        sequential[1]
    );
    assert_eq!(
        sequential[2].1,
        ToolCallStatus::Error,
        "the unknown tool was refused: {:?}",
        sequential[2]
    );

    let refusal = |outcomes: &[(String, ToolCallStatus, Option<String>)], tool: &str| {
        outcomes
            .iter()
            .find(|(name, ..)| name == tool)
            .and_then(|(.., error)| error.clone())
            .unwrap_or_default()
    };
    for tool in ["move_file", "definitely_not_a_tool"] {
        assert_eq!(
            refusal(&sequential, tool),
            refusal(&parallel, tool),
            "the {tool} refusal sentence must be identical in both modes"
        );
    }
    assert!(
        refusal(&parallel, "definitely_not_a_tool").contains("Unknown tool"),
        "the unknown-tool refusal survives the concurrent path"
    );
    Ok(())
}

/// The outcomes come back in the provider's order in *both* modes, including a
/// refusal at the head of the step.
///
/// `test_sequential_and_parallel_paths_produce_the_same_outcomes` compares the
/// two modes after sorting by tool name, which is the right comparison for
/// "same verdict" - but it deliberately cannot see an ordering difference. The
/// concurrent arm used to answer a refused call in the prepare loop, where its
/// record was appended while its siblings were still running, so a step whose
/// first call was refused produced two different histories depending on
/// `parallel_tool_calls`. This case asserts the order directly, unsorted.
///
/// The step is built so that "appended where it was decided" and "appended when
/// it completed" both differ from the expected order: the refused call is first
/// and the two tools that run are slow (`bash_reset` takes the session's shell),
/// so the refusals' records would come out last rather than first. The case is
/// a source guard *as well as* a behavioural one, because the arms are
/// distinguishable only in timing: it asserts that the concurrent arm feeds the
/// step's slots into one drain - a single `join_all` over every call of the step
/// - and that a refused call pushes a settled slot instead of calling the record
/// handler inline.
#[tokio::test]
async fn test_outcomes_keep_the_provider_order_in_both_modes() -> Result<()> {
    /// A tool that takes long enough for a completion-order append to differ
    /// from the provider's order: it waits on the session's persistent shell.
    const SLOW_TOOL: &str = "bash_reset";
    for parallel in [false, true] {
        let event_bus = Arc::new(EventBus::new(4096));
        let config = serde_json::json!({
            "experimental": { "parallel_tool_calls": parallel }
        })
        .to_string();
        // Deliberately neither alphabetical nor in completion order: a call
        // refused by its schema, then two slow ones that run.
        let harness = make_processor(
            event_bus,
            vec![
                ScriptedReply::Tools(vec![
                    (
                        "move_file".to_string(),
                        r#"{"source": "a.txt"}"#.to_string(),
                    ),
                    (SLOW_TOOL.to_string(), "{}".to_string()),
                    (SLOW_TOOL.to_string(), "{}".to_string()),
                ]),
                ScriptedReply::Text("done".to_string()),
            ],
            Vec::new(),
            true,
            &config,
        )?;
        let session = harness
            .processor
            .session_manager
            .create_session(harness.working_dir.clone())
            .expect("session created");

        let reply = harness
            .processor
            .process_message(
                &session.id,
                "run three things in order",
                &make_agent(),
                Arc::new(AtomicBool::new(false)),
            )
            .await
            .expect("the step runs to completion in both modes");

        let recorded: Vec<(String, ToolCallStatus)> = reply
            .parts
            .iter()
            .filter_map(|part| match part {
                MessagePart::ToolCall { tool, state, .. } => {
                    Some((tool.clone(), state.status.clone()))
                }
                _ => None,
            })
            .collect();
        assert_eq!(
            recorded.len(),
            3,
            "every call of the step is recorded (parallel_tool_calls = {parallel}): \
             {recorded:?}"
        );
        assert_eq!(
            recorded[0],
            ("move_file".to_string(), ToolCallStatus::Error),
            "the refused call is recorded first, where the provider listed it \
             (parallel_tool_calls = {parallel}): {recorded:?}"
        );
        assert_eq!(
            recorded[1].0, SLOW_TOOL,
            "the second call keeps its position (parallel_tool_calls = \
             {parallel}): {recorded:?}"
        );
        assert_eq!(
            recorded[2].0, SLOW_TOOL,
            "the third call keeps its position (parallel_tool_calls = \
             {parallel}): {recorded:?}"
        );
    }
    Ok(())
}

/// The concurrent arm applies the step's outcomes in the provider's order, and
/// it does so by draining one list of slots rather than by handling each result
/// where it was produced (FR-012).
///
/// This is the half of the ordering rule a behavioural case cannot pin from the
/// outside: with three fast calls the two shapes happen to agree, so only the
/// source shows that the refused call occupies its own position in the list the
/// drain walks.
#[test]
fn parallel_arm_drains_one_ordered_list_of_slots() {
    let loop_source = read_workspace_file("crates/codemason-agent/src/session/processor.rs");
    // The step is a list in the provider's order, holding either a future (a
    // call that runs) or an outcome already decided (a refused call).
    assert!(
        loop_source.contains("type PendingStepCall =")
            && loop_source.contains("Result<StepOutcomeSlot, Box<ToolStepResult>>"),
        "the concurrent arm must keep one slot per call of the step, in the \
         provider's order (FR-012)"
    );
    // A refused call pushes its settled outcome into that list...
    assert!(
        loop_source.contains("futures.push(Err(Box::new(("),
        "a refused call must occupy its position in the step's slot list rather \
         than append its record where it was decided (FR-012)"
    );
    // ...and the drain walks the whole list once, after every call of the step
    // has been prepared, so no record is written ahead of its neighbours.
    assert!(
        loop_source.contains("join_all(futures.into_iter().map(|slot|"),
        "the concurrent arm must drain the step's slots in one ordered pass \
         (FR-012)"
    );
    assert!(
        loop_source.contains("for (result, stalled_tool, panic_msg, _order) in results"),
        "the drained outcomes must be applied in the list's order (FR-012)"
    );
}

// ---------------------------------------------------------------------------
// Source guards: one loop call site, one pipeline, stages in order
// ---------------------------------------------------------------------------

fn workspace_root() -> std::path::PathBuf {
    std::path::PathBuf::from(env!("CARGO_MANIFEST_DIR"))
        .parent()
        .and_then(std::path::Path::parent)
        .expect("crates/<name> sits two levels below the workspace root")
        .to_path_buf()
}

fn read_workspace_file(relative: &str) -> String {
    let path = workspace_root().join(relative);
    std::fs::read_to_string(&path).unwrap_or_else(|e| panic!("cannot read {}: {e}", path.display()))
}

/// The agent loop calls the pipeline exactly once and names no stage of its own,
/// so the sequential and concurrent shapes provably share every stage (FR-012).
#[test]
fn agent_loop_calls_the_one_stage_body_and_duplicates_no_refusal() {
    let loop_source = read_workspace_file("crates/codemason-agent/src/session/processor.rs");
    // Stages 1-3 (decode, resolve, validate) have exactly one implementation,
    // in the pipeline module, and the loop reaches it through one call rather
    // than inlining a second. One definition, and one call site in the loop.
    let pipeline_source = read_workspace_file("crates/codemason-agent/src/session/dispatch.rs");
    let definitions = pipeline_source.matches("fn resolve_call(").count();
    assert_eq!(
        definitions, 1,
        "the decode/resolve/validate stages must have exactly one definition \
         (FR-012); found {definitions}"
    );
    assert_eq!(
        loop_source.matches("fn resolve_call(").count(),
        0,
        "the agent loop must not carry its own copy of the decode/resolve/\
         validate stages (FR-012)"
    );
    let calls = loop_source
        .lines()
        .filter(|line| line.contains("resolve_tool_call("))
        .count();
    assert_eq!(
        calls, 1,
        "the agent loop must reach the decode/resolve/validate stages through \
         exactly one call to `resolve_tool_call` (FR-012); found {calls}"
    );
    // Every stage after those three has one owner too: the loop calls the
    // pipeline once per call and states no stage of its own.
    let pipeline_calls = loop_source
        .lines()
        .filter(|line| line.contains("ToolDispatchPipeline::run("))
        .count();
    assert_eq!(
        pipeline_calls, 1,
        "the agent loop must run every call through exactly one pipeline \
         entry point (FR-012); found {pipeline_calls}"
    );
    // The three ways a call stops without a tool result are built by the
    // pipeline's constructors, not re-assembled in the loop.
    for constructor in ["fn refusal(", "fn denial(", "fn synthesised("] {
        let pipeline_uses = pipeline_source.matches(constructor).count();
        assert!(
            pipeline_uses > 0,
            "the dispatch pipeline must build its `{constructor}` outcomes \
             through its own constructor (FR-012, FR-014)"
        );
    }
    assert!(
        loop_source.contains("ToolDispatchPipeline::refusal(")
            || loop_source.contains("ToolDispatchPipeline::synthesised("),
        "the agent loop answers a refused or failed call with the pipeline's \
         constructor rather than an inline tuple (FR-012)"
    );
    for duplicate in [
        "fn denied_tool_call(",
        "fn unknown_tool_error(",
        "synthetic_error_result",
    ] {
        assert!(
            !loop_source.contains(duplicate),
            "the agent loop must not carry its own `{duplicate}`; the one \
             pipeline shapes every terminal outcome (FR-012)"
        );
    }
}

/// The pipeline's guards run in the documented order. A reordering is a
/// behaviour change - for example running hooks before the loop restriction
/// would execute a subprocess for a call the loop already refused - so the order
/// is asserted rather than left to review.
#[test]
fn pipeline_stages_run_in_the_documented_order() {
    let source = read_workspace_file("crates/codemason-agent/src/session/dispatch.rs");
    // The guards live in `run`; the first three stages are computed by
    // `resolve_call` before it and are asserted separately below.
    let body_start = source
        .find("pub(crate) async fn run(")
        .expect("the pipeline entry point");
    let body_end = source
        .find("pub(crate) fn denial(")
        .expect("the refusal constructor that follows `run`");
    let body = &source[body_start..body_end];

    let stages = [
        ("loop restriction", "deny_reason("),
        ("plan gate", "plan_gate_denial("),
        ("interactive block", "is_interactive_tool("),
        ("pre-tool hooks", "run_pre_tool_use_hooks_decoded("),
        ("repeat guard", "check_tool_repeat_guard("),
        ("security analyzer", "analyze_tool_action("),
        ("permission and backend", "dispatch_tool_with_permissions("),
        ("post-tool hooks", "run_post_tool_use_hooks_decoded("),
    ];
    let mut last: Option<(&str, usize)> = None;
    for (label, needle) in stages {
        let position = body.find(needle).unwrap_or_else(|| {
            panic!("the dispatch pipeline no longer calls `{needle}` ({label})")
        });
        if let Some((previous_label, previous_position)) = last {
            assert!(
                position > previous_position,
                "the dispatch pipeline must run `{previous_label}` before `{label}` \
                 (FR-012); found them at {previous_position} and {position}"
            );
        }
        last = Some((label, position));
    }
}

/// The unknown-tool refusal sits between the decode and the schema check, so an
/// unregistered name is refused without ever being validated against a schema
/// that does not exist - and it happens before any guard.
#[test]
fn unknown_tool_refusal_precedes_every_guard() {
    let source = read_workspace_file("crates/codemason-agent/src/session/dispatch.rs");
    // The first three stages: decode, resolve (the unknown-tool refusal), and
    // the schema validation.
    let stages_start = source
        .find("pub fn resolve_call(")
        .expect("the first-three-stages entry point");
    let stages_end = source
        .find("pub fn suggest_tool_name(")
        .expect("the similarity helper that follows `resolve_call`");
    let stages = &source[stages_start..stages_end];

    let decode = stages
        .find("decode_tool_arguments(")
        .expect("the decode call");
    let unknown = stages
        .find("ToolInputError::unknown_tool(")
        .expect("the unknown-tool refusal");
    let schema = stages
        .find("ToolInputError::schema_violation(")
        .expect("the schema refusal");
    assert!(
        decode < unknown,
        "the arguments are decoded before the tool is resolved"
    );
    assert!(
        unknown < schema,
        "the unknown-tool refusal precedes the schema check it would invalidate \
         (FR-021)"
    );
    assert!(
        !source.contains("unknown_tool_error("),
        "the refusal is built by the shared ToolInputError constructor, not a \
         second ad-hoc error (FR-008, FR-009, FR-021)"
    );

    // And the loop computes those stages before it can reach a guard: the call
    // to `resolve_call` sits ahead of the pipeline entry point that runs the
    // guards, and the loop no longer names a guard of its own.
    let loop_source = read_workspace_file("crates/codemason-agent/src/session/processor.rs");
    let resolve_position = loop_source
        .find("resolve_tool_call(")
        .expect("the loop resolves a call before dispatching it");
    let pipeline_position = loop_source
        .find("ToolDispatchPipeline::run(")
        .expect("the loop runs the one pipeline");
    assert!(
        resolve_position < pipeline_position,
        "the loop must decode/resolve/validate a call before the pipeline's \
         guards run (FR-012, FR-021)"
    );
    assert!(
        !loop_source.contains("crate::session::permissions::check_tool_repeat_guard(")
            && !loop_source.contains("check_tool_repeat_guard("),
        "the repeat guard must run in the pipeline, not in the loop body \
         (FR-012)"
    );
}

// ---------------------------------------------------------------------------
// A tool call whose spelling differs only by letter case still reaches the tool
// ---------------------------------------------------------------------------

/// `calculator` named `CALCULATOR`, with its argument key spelled `EXPRESSION`.
///
/// A provider that capitalises a name or a parameter used to have the call
/// refused as an unknown tool, and the argument key used to be refused as
/// missing. Both now resolve onto the registered spelling, and the record keeps
/// the canonical name so later stages key on one vocabulary.
#[tokio::test]
async fn test_tool_name_and_argument_key_case_variants_still_dispatch() -> Result<()> {
    let event_bus = Arc::new(EventBus::new(4096));
    let harness = make_processor(
        event_bus,
        vec![
            ScriptedReply::ToolCall {
                name: "CALCULATOR".to_string(),
                args: r#"{"EXPRESSION": "6*7"}"#.to_string(),
            },
            ScriptedReply::Text("done".to_string()),
        ],
        Vec::new(),
        true,
        "{}",
    )?;
    let session = harness
        .processor
        .session_manager
        .create_session(harness.working_dir.clone())
        .expect("session created");

    let reply = harness
        .processor
        .process_message(
            &session.id,
            "compute",
            &make_agent(),
            Arc::new(AtomicBool::new(false)),
        )
        .await
        .expect("a case-variant tool name must not fail the turn");

    let (tool, status, error) = first_tool_call_state(&reply).expect("the call is recorded");
    assert_eq!(status, ToolCallStatus::Completed, "the tool ran: {error:?}");
    assert_eq!(
        tool, "calculator",
        "the record is written with the registered spelling, so the permission \
         layer and the history agree with the registry"
    );
    // Both the name and the argument key were folded onto the registered
    // spelling by the ONE pipeline the call ran through: not by a second loop
    // stage, and not by the tool body guessing.
    assert!(
        error.is_none(),
        "a folded name and key reach the tool with nothing to report: {error:?}"
    );
    let result_text = reply
        .parts
        .iter()
        .filter_map(|part| match part {
            MessagePart::ToolCall { state, .. } => state.output.clone(),
            _ => None,
        })
        .map(|output| match output {
            serde_json::Value::String(text) => text,
            other => other.to_string(),
        })
        .collect::<Vec<_>>()
        .join("\n");
    assert!(
        result_text.contains("42"),
        "the folded argument key reached the tool body: {result_text}"
    );
    Ok(())
}

/// A registered name used verbatim still resolves, and the canonical rewrite is
/// inert for it - the exact lookup is tried first and is never re-spelled.
#[tokio::test]
async fn test_an_exact_tool_name_is_not_rewritten() -> Result<()> {
    let event_bus = Arc::new(EventBus::new(4096));
    let harness = make_processor(
        event_bus,
        vec![
            ScriptedReply::ToolCall {
                name: "calculator".to_string(),
                args: r#"{"expression": "1+1"}"#.to_string(),
            },
            ScriptedReply::Text("done".to_string()),
        ],
        Vec::new(),
        true,
        "{}",
    )?;
    let session = harness
        .processor
        .session_manager
        .create_session(harness.working_dir.clone())
        .expect("session created");

    let reply = harness
        .processor
        .process_message(
            &session.id,
            "compute",
            &make_agent(),
            Arc::new(AtomicBool::new(false)),
        )
        .await
        .expect("the turn runs");

    let (tool, status, _) = first_tool_call_state(&reply).expect("the call is recorded");
    assert_eq!(tool, "calculator");
    assert_eq!(status, ToolCallStatus::Completed);
    Ok(())
}

/// A name that matches nothing even after folding is still refused, so the
/// case-insensitive fallback cannot turn a hallucinated name into a call.
#[tokio::test]
async fn test_an_unmatched_name_is_still_refused_after_folding() -> Result<()> {
    let event_bus = Arc::new(EventBus::new(4096));
    let harness = make_processor(
        event_bus,
        vec![
            ScriptedReply::ToolCall {
                name: "ZWXYZ".to_string(),
                args: "{}".to_string(),
            },
            ScriptedReply::Text("recovered".to_string()),
        ],
        Vec::new(),
        true,
        "{}",
    )?;
    let session = harness
        .processor
        .session_manager
        .create_session(harness.working_dir.clone())
        .expect("session created");

    let reply = harness
        .processor
        .process_message(
            &session.id,
            "do something odd",
            &make_agent(),
            Arc::new(AtomicBool::new(false)),
        )
        .await
        .expect("an unknown tool name must not fail the turn");

    let (tool, status, error) = first_tool_call_state(&reply).expect("the call is recorded");
    assert_eq!(tool, "ZWXYZ", "the record names what the model sent");
    assert_eq!(status, ToolCallStatus::Error);
    let message = error.unwrap_or_default();
    assert!(
        message.contains("Unknown tool: 'ZWXYZ'"),
        "the refusal still names the spelling the model sent: {message}"
    );
    Ok(())
}

// ---------------------------------------------------------------------------
// FR-012: the permission stage is inside the pipeline, in both modes
// ---------------------------------------------------------------------------

/// The permission stage is a stage of the one pipeline, so the same call raises
/// the same `PermissionRequested` and the same verdict in both modes.
///
/// `test_sequential_and_parallel_paths_produce_the_same_outcomes` compares the
/// *recorded outcomes* of two modes. That leaves one gap: a mode could reach the
/// identical final state through a different route - for instance one arm
/// dispatching straight to a backend while the other consulted the permission
/// checker - and the outcomes would still match. This case closes the gap by
/// observing the *events*: exactly one prompt per call, in both modes.
///
/// Each prompt is answered as soon as it is published, so the case costs one
/// permission round trip per call rather than one 120-second timeout per call.
#[tokio::test]
async fn test_the_permission_stage_runs_once_per_call_in_both_modes() -> Result<()> {
    for parallel in [false, true] {
        let event_bus = Arc::new(EventBus::new(4096));
        let mut rx = event_bus.subscribe();
        let config = serde_json::json!({
            "experimental": { "parallel_tool_calls": parallel }
        })
        .to_string();
        // An `Ask` verdict prompts, and a prompt nobody answers is held for the
        // full 120-second permission timeout - four prompts (two modes, two
        // calls each) would stall this case for eight minutes. Answer each
        // prompt as it is published; the count below is unaffected because the
        // counter reads the request events, not the replies.
        let answer_bus = event_bus.clone();
        let responder = tokio::spawn(async move {
            let mut replies_rx = answer_bus.subscribe();
            loop {
                match replies_rx.recv().await {
                    Ok(Event::PermissionRequested {
                        session_id,
                        request_id,
                        ..
                    }) => answer_bus.publish(Event::PermissionReplied {
                        session_id,
                        request_id,
                        allowed: false,
                        decision: codemason_agent::permission::PermissionDecision::Once,
                    }),
                    Ok(_) => continue,
                    Err(tokio::sync::broadcast::error::RecvError::Lagged(_)) => continue,
                    Err(_) => break,
                }
            }
        });
        let harness = make_processor(
            event_bus,
            vec![
                ScriptedReply::Tools(vec![
                    (
                        "move_file".to_string(),
                        r#"{"source": "a.txt", "destination": "b.txt"}"#.to_string(),
                    ),
                    (
                        "move_file".to_string(),
                        r#"{"source": "c.txt", "destination": "d.txt"}"#.to_string(),
                    ),
                ]),
                ScriptedReply::Text("done".to_string()),
            ],
            // An `Ask` verdict for the write category `move_file` declares,
            // with `auto_approve: false`, holds each call for a prompt: the
            // prompt's presence is evidence the permission stage ran, and its
            // absence would be evidence a mode skipped it.
            vec![PermissionRule {
                permission: Permission::Custom("file:write".to_string()),
                pattern: Some("**".to_string()),
                action: PermissionAction::Ask,
            }],
            false,
            &config,
        )?;
        let session = harness
            .processor
            .session_manager
            .create_session(harness.working_dir.clone())
            .expect("session created");

        let reply = harness
            .processor
            .process_message(
                &session.id,
                "move two files",
                &make_agent(),
                Arc::new(AtomicBool::new(false)),
            )
            .await
            .expect("the step runs to completion in both modes");
        responder.abort();

        let prompts = count_permission_requests(&mut rx);
        let states: Vec<_> = reply
            .parts
            .iter()
            .filter_map(|part| match part {
                MessagePart::ToolCall { tool, state, .. } => {
                    Some((tool.clone(), state.status.clone()))
                }
                _ => None,
            })
            .collect();
        assert_eq!(
            states,
            vec![
                ("move_file".to_string(), ToolCallStatus::Error),
                ("move_file".to_string(), ToolCallStatus::Error),
            ],
            "both calls are held by the permission stage and refused while \
             unattended (parallel_tool_calls = {parallel})"
        );
        assert_eq!(
            prompts, 2,
            "the permission stage ran exactly once per call whether the step \
             ran sequentially or concurrently (parallel_tool_calls = {parallel})"
        );
    }
    Ok(())
}

/// A call refused by a permission rule fires the `on_permission_denied` hooks.
///
/// The permission layer spells its refusal "Permission denied by user or
/// policy"; the hook trigger used to look for a lowercase "permission denied"
/// and so never fired.
#[tokio::test]
async fn test_permission_denial_fires_on_permission_denied_hook() -> Result<()> {
    let event_bus = Arc::new(EventBus::new(4096));
    let marker_dir = crate::test_temp_dir().expect("marker dir");
    let marker = marker_dir.path().join("denied-hook-ran");
    let config = serde_json::json!({
        "hooks": [{
            "trigger": "on_permission_denied",
            // Forward slashes: hooks run in a POSIX shell, which reads a
            // Windows `\` as an escape and would touch a different path.
            "command": format!("touch '{}'", marker.display().to_string().replace('\\', "/")),
            "timeout_secs": 5,
        }]
    })
    .to_string();
    let harness = make_processor(
        event_bus,
        vec![
            ScriptedReply::ToolCall {
                name: "write".to_string(),
                args: r#"{"path": "denied.txt", "content": "hi"}"#.to_string(),
            },
            ScriptedReply::Text("recovered".to_string()),
        ],
        vec![PermissionRule {
            permission: Permission::Custom("file:write".to_string()),
            pattern: Some("**".to_string()),
            action: PermissionAction::Deny,
        }],
        false,
        &config,
    )?;
    let session = harness
        .processor
        .session_manager
        .create_session(harness.working_dir.clone())
        .expect("session created");

    let reply = harness
        .processor
        .process_message(
            &session.id,
            "write it",
            &make_agent(),
            Arc::new(AtomicBool::new(false)),
        )
        .await
        .expect("a denied call must not fail the turn");

    let (_, status, error) = first_tool_call_state(&reply).expect("the call is recorded");
    assert_eq!(status, ToolCallStatus::Error);
    assert!(
        error.unwrap_or_default().starts_with("Permission denied"),
        "the call was refused by the permission rule"
    );
    // `fire_hooks` runs the hook on a spawned task; give it time to land.
    for _ in 0..50 {
        if marker.exists() {
            break;
        }
        tokio::time::sleep(std::time::Duration::from_millis(100)).await;
    }
    assert!(
        marker.exists(),
        "the on_permission_denied hook must fire for a permission-rule denial"
    );
    Ok(())
}

/// Reads `path` once it holds `lines` lines, waiting for the hooks that
/// `fire_hooks` runs on spawned tasks.
async fn wait_for_hook_lines(path: &std::path::Path, lines: usize) -> Vec<String> {
    for _ in 0..50 {
        let text = std::fs::read_to_string(path).unwrap_or_default();
        if text.lines().count() >= lines {
            break;
        }
        tokio::time::sleep(std::time::Duration::from_millis(100)).await;
    }
    let mut seen: Vec<String> = std::fs::read_to_string(path)
        .unwrap_or_default()
        .lines()
        .map(str::to_string)
        .collect();
    seen.sort();
    seen
}

/// Every agent-loop step fires `on_turn_start` when it begins and
/// `on_turn_end` when it completes, each with `CODEMASON_TURN_NUMBER` set to
/// the step. A tool call followed by a text reply is two steps.
#[tokio::test]
async fn test_turn_hooks_fire_for_every_step_with_the_turn_number() -> Result<()> {
    let event_bus = Arc::new(EventBus::new(4096));
    let marker_dir = crate::test_temp_dir().expect("marker dir");
    let log = marker_dir.path().join("turn-hooks.log");
    // Forward slashes: hooks run in a POSIX shell, which reads a Windows `\`
    // as an escape and would write a different path.
    let log_path = log.display().to_string().replace('\\', "/");
    let config = serde_json::json!({
        "hooks": [
            {
                "trigger": "on_turn_start",
                "command": format!("echo \"start $CODEMASON_TURN_NUMBER\" >> '{log_path}'"),
                "timeout_secs": 5,
            },
            {
                "trigger": "on_turn_end",
                "command": format!("echo \"end $CODEMASON_TURN_NUMBER\" >> '{log_path}'"),
                "timeout_secs": 5,
            },
        ]
    })
    .to_string();
    let harness = make_processor(
        event_bus,
        vec![
            ScriptedReply::ToolCall {
                name: "calculator".to_string(),
                args: r#"{"expression": "1+1"}"#.to_string(),
            },
            ScriptedReply::Text("done".to_string()),
        ],
        Vec::new(),
        true,
        &config,
    )?;
    let session = harness
        .processor
        .session_manager
        .create_session(harness.working_dir.clone())
        .expect("session created");

    harness
        .processor
        .process_message(
            &session.id,
            "add them",
            &make_agent(),
            Arc::new(AtomicBool::new(false)),
        )
        .await
        .expect("the turn succeeds");

    assert_eq!(
        wait_for_hook_lines(&log, 4).await,
        ["end 1", "end 2", "start 1", "start 2"],
        "each of the two steps fires on_turn_start and on_turn_end once"
    );
    Ok(())
}

/// A step whose tool phase ends the loop by switching agent still completed,
/// so it fires `on_turn_end` as well as `on_turn_start`.
#[tokio::test]
async fn test_turn_end_hook_fires_when_an_agent_switch_ends_the_loop() -> Result<()> {
    let event_bus = Arc::new(EventBus::new(4096));
    let marker_dir = crate::test_temp_dir().expect("marker dir");
    let log = marker_dir.path().join("turn-hooks.log");
    // Forward slashes: hooks run in a POSIX shell, which reads a Windows `\`
    // as an escape and would write a different path.
    let log_path = log.display().to_string().replace('\\', "/");
    let config = serde_json::json!({
        "hooks": [
            {
                "trigger": "on_turn_start",
                "command": format!("echo \"start $CODEMASON_TURN_NUMBER\" >> '{log_path}'"),
                "timeout_secs": 5,
            },
            {
                "trigger": "on_turn_end",
                "command": format!("echo \"end $CODEMASON_TURN_NUMBER\" >> '{log_path}'"),
                "timeout_secs": 5,
            },
        ]
    })
    .to_string();
    let harness = make_processor(
        event_bus,
        vec![ScriptedReply::ToolCall {
            name: "EnterPlanMode".to_string(),
            args: r#"{"task": "design the parser"}"#.to_string(),
        }],
        Vec::new(),
        true,
        &config,
    )?;
    let session = harness
        .processor
        .session_manager
        .create_session(harness.working_dir.clone())
        .expect("session created");

    harness
        .processor
        .process_message(
            &session.id,
            "plan it",
            &make_agent(),
            Arc::new(AtomicBool::new(false)),
        )
        .await
        .expect("the turn succeeds");

    assert_eq!(
        wait_for_hook_lines(&log, 2).await,
        ["end 1", "start 1"],
        "the switching step fires on_turn_start and on_turn_end"
    );
    Ok(())
}

/// The process-wide tool concurrency permit must cover only tool execution:
/// holding it across the security-analyzer request or an interactive
/// permission prompt lets five waiting calls starve every session.
#[test]
fn tool_concurrency_permit_is_acquired_around_execution_only() {
    let dispatch_source = read_workspace_file("crates/codemason-agent/src/session/dispatch.rs");
    let run_start = dispatch_source
        .find("pub(crate) async fn run(")
        .expect("the pipeline entry point");
    let run_end = dispatch_source
        .find("pub(crate) fn denial(")
        .expect("the refusal constructor that follows `run`");
    let run_body = &dispatch_source[run_start..run_end];
    assert!(
        !run_body.contains("acquire_tool_permit("),
        "the dispatch pipeline must not acquire the tool permit before the \
         security analyzer and permission prompt"
    );

    let processor_source = read_workspace_file("crates/codemason-agent/src/session/processor.rs");
    let leaf_start = processor_source
        .find("async fn dispatch_tool_leaf(")
        .expect("the tool execution leaf");
    let leaf_end = processor_source
        .find("pub(crate) async fn dispatch_tool_with_permissions(")
        .expect("the permission wrapper that follows the leaf");
    let leaf = &processor_source[leaf_start..leaf_end];
    let permit_position = leaf
        .find("acquire_tool_permit(")
        .expect("the execution leaf acquires the concurrency permit");
    let execute_position = leaf
        .find(".execute_tool(")
        .expect("the execution leaf runs the backend tool");
    assert!(
        permit_position < execute_position,
        "the permit is held across the backend execution itself"
    );
}

/// Five first calls of one session wait for one pod, which may take minutes. They
/// must not hold the process-wide permits meanwhile, or every session stops.
#[tokio::test]
#[allow(clippy::await_holding_lock)] // The environment must stay as it is.
async fn calls_waiting_for_a_sandbox_hold_no_tool_permit() -> Result<()> {
    use codemason_types::resource::{MAX_CONCURRENT_TOOLS, available_tool_permits};
    use wiremock::{Mock, MockServer, ResponseTemplate, matchers::any};

    let _env = crate::test_kubernetes_api::Env::with(&[]);
    // A cluster that takes the first request of the start and does not answer.
    let server = MockServer::start().await;
    Mock::given(any())
        .respond_with(ResponseTemplate::new(200).set_delay(std::time::Duration::from_secs(60)))
        .mount(&server)
        .await;
    let scratch = crate::test_temp_dir()?;
    let file = crate::test_kubernetes_api::kubeconfig(scratch.path(), &server.uri(), "{}");
    let config = serde_json::json!({
        "experimental": { "parallel_tool_calls": true },
        "execution_backend": "kubernetes",
        "backends": [{
            "id": "c", "kind": "kubernetes", "image": "alpine",
            "kubernetes": {"context": "dev", "namespace": "sandboxes", "kubeconfig": file},
        }],
    });
    let calls = (0..MAX_CONCURRENT_TOOLS)
        .map(|n| ("list".to_string(), format!(r#"{{"path": "dir{n}"}}"#)))
        .collect();
    let harness = make_processor(
        Arc::new(EventBus::new(4096)),
        vec![
            ScriptedReply::Tools(calls),
            ScriptedReply::Text("done".to_string()),
        ],
        Vec::new(),
        true,
        &config.to_string(),
    )?;
    let session = harness
        .processor
        .session_manager
        .create_session(harness.working_dir.clone())
        .expect("session created");
    let agent = make_agent();
    let turn = harness.processor.process_message(
        &session.id,
        "list five folders",
        &agent,
        Arc::new(AtomicBool::new(false)),
    );
    let look = async {
        while server
            .received_requests()
            .await
            .is_none_or(|r| r.is_empty())
        {
            tokio::time::sleep(std::time::Duration::from_millis(20)).await;
        }
        // Time for the other calls to arrive at the same place.
        tokio::time::sleep(std::time::Duration::from_secs(1)).await;
        available_tool_permits()
    };
    tokio::select! {
        reply = turn => panic!("the turn ended without the cluster: {reply:?}"),
        free = look => assert_eq!(free, MAX_CONCURRENT_TOOLS),
        () = tokio::time::sleep(std::time::Duration::from_secs(20)) => panic!("no request arrived"),
    }
    Ok(())
}

/// A session whose tools run in a sandbox can still ask the user something: the
/// question is shown in codemason, no sandbox is started for it, and a tool that
/// does more than ask stays refused (FR-031).
#[tokio::test]
#[allow(clippy::await_holding_lock)] // The environment must stay as it is.
async fn a_question_reaches_the_user_of_a_sandbox_session() -> Result<()> {
    use wiremock::MockServer;

    let _env = crate::test_kubernetes_api::Env::with(&[]);
    let server = MockServer::start().await;
    let scratch = crate::test_temp_dir()?;
    let file = crate::test_kubernetes_api::kubeconfig(scratch.path(), &server.uri(), "{}");
    let config = serde_json::json!({
        "execution_backend": "kubernetes",
        "backends": [{
            "id": "c", "kind": "kubernetes", "image": "alpine",
            "kubernetes": {"context": "dev", "namespace": "sandboxes", "kubeconfig": file},
        }],
    });
    let event_bus = Arc::new(EventBus::new(4096));
    let harness = make_processor(
        Arc::clone(&event_bus),
        vec![
            ScriptedReply::ToolCall {
                name: "AskUserQuestion".to_string(),
                args: r#"{"question": "Which one?", "options": ["left", "right"]}"#.to_string(),
            },
            ScriptedReply::ToolCall {
                name: "think".to_string(),
                args: r#"{"thought": "hm"}"#.to_string(),
            },
            ScriptedReply::Text("done".to_string()),
        ],
        Vec::new(),
        true,
        &config.to_string(),
    )?;
    let session = harness
        .processor
        .session_manager
        .create_session(harness.working_dir.clone())
        .expect("session created");

    let mut rx = event_bus.subscribe();
    let answers = Arc::clone(&event_bus);
    let user = tokio::spawn(async move {
        while let Ok(event) = rx.recv().await {
            if let Event::QuestionRequested {
                session_id,
                request_id,
                ..
            } = event
            {
                answers.publish(Event::QuestionAnswered {
                    session_id,
                    request_id,
                    response: "right".to_string(),
                    secret: false,
                });
            }
        }
    });
    let agent = make_agent();
    let reply = harness
        .processor
        .process_message(
            &session.id,
            "ask me",
            &agent,
            Arc::new(AtomicBool::new(false)),
        )
        .await?;
    user.abort();

    let states: Vec<_> = reply
        .parts
        .iter()
        .filter_map(|part| match part {
            MessagePart::ToolCall { tool, state, .. } => Some((tool.as_str(), state)),
            _ => None,
        })
        .collect();
    let [("AskUserQuestion", question), ("think", think)] = states.as_slice() else {
        panic!("two calls expected: {states:?}");
    };
    assert_eq!(question.status, ToolCallStatus::Completed, "{question:?}");
    assert!(format!("{question:?}").contains("right"), "{question:?}");
    assert_eq!(think.status, ToolCallStatus::Error, "{think:?}");
    assert!(
        think
            .error
            .as_deref()
            .is_some_and(|e| e.contains("not executed on the host")),
        "{think:?}"
    );
    let requests = server.received_requests().await.unwrap_or_default();
    assert!(requests.is_empty(), "a sandbox was started: {requests:?}");
    Ok(())
}

/// [`Tool::only_asks_user`](tool::Tool::only_asks_user) takes a tool out of the
/// sandbox, so a new one must be a decision and not an accident.
#[test]
fn only_the_question_tool_runs_outside_a_sandbox() {
    let registry = tool::create_default_registry();
    let outside: Vec<String> = registry
        .list()
        .into_iter()
        .filter(|name| registry.get(name).is_some_and(|t| t.only_asks_user()))
        .map(|name| name.to_string())
        .collect();
    assert_eq!(outside, ["AskUserQuestion"]);
}

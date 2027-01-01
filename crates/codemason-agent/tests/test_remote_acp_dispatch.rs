//! External integration coverage for the remote-backend and ACP turn
//! dispatchers (`codemason_agent::session::{remote_dispatch, acp_dispatch}`).
//!
//! The dispatch entry points (`remote_backend_for_active`, `acp_agent_for_active`,
//! `process_remote_turn`, `process_acp_turn`, `publish_update`, `fail_turn`,
//! `describe`, `finish_reason_for`) are `pub(crate)` / private, so an external
//! `tests/` crate cannot call them directly. This harness drives them through the
//! public `SessionProcessor::process_user_message`, which routes a turn to ACP
//! (FR-022) and then to a remote backend (FR-021) before any local LLM work.
//!
//! Two hermetic fixtures are used:
//! - an in-process Axum mock of the codemason REST+SSE API for the remote relay; and
//! - a small Python subprocess implementing ACP JSON-RPC for the ACP relay.
//!
//! No network egress and no real LLM provider are involved.

#[path = "support/processor_fixture.rs"]
mod processor_fixture;

use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
use std::time::Duration;

use axum::{
    Json, Router,
    extract::State,
    http::StatusCode,
    http::header,
    response::{IntoResponse, Response},
    routing::post,
};
use codemason_agent::agent::AgentInfo;
use codemason_agent::backend::{BackendError, BackendErrorKind};
use codemason_agent::event::{CutOff, Event, EventBus, FinishReason};
use codemason_agent::permission::PermissionChecker;
use codemason_agent::provider::ProviderRegistry;
use codemason_agent::scheduled::backend::{clear_session_backend, register_session_backend};
use codemason_agent::session::SessionManager;
use codemason_agent::session::processor::SessionProcessor;
use codemason_agent::storage::Storage;
use codemason_agent::task::{AgentManager, ReportStatus, TaskStatus};
use codemason_agent::tool::create_default_registry;
use codemason_config::{
    AcpAgentConfig, AcpConfig, Config as CodemasonConfig, ExecutionBackend,
    default_acp_turn_timeout_secs,
};
use serde_json::{Value, json};

// ---------------------------------------------------------------------------
// Fixtures
// ---------------------------------------------------------------------------

/// A process-unique suffix so backend ids, session ids, and remote-session cache
/// keys never collide across tests running in parallel.
fn uid() -> String {
    static NEXT: AtomicUsize = AtomicUsize::new(0);
    format!("rad-{}", NEXT.fetch_add(1, Ordering::SeqCst))
}

/// Build a `SessionProcessor` whose cached config is `config`, with in-memory
/// storage and no provider. The remote/ACP dispatch paths return before any
/// provider or model resolution, so no provider is needed.
fn make_processor(config: CodemasonConfig) -> SessionProcessor {
    let storage = Storage::open_in_memory().expect("in-memory storage");
    make_processor_on(storage, config)
}

/// [`make_processor`] with its messages in `storage`.
fn make_processor_on(storage: Storage, config: CodemasonConfig) -> SessionProcessor {
    let event_bus = Arc::new(EventBus::new(2048));
    let storage = Arc::new(storage);
    let session_manager = Arc::new(SessionManager::new(storage, event_bus.clone()));

    processor_fixture::processor(
        session_manager,
        Arc::new(ProviderRegistry::new()),
        Arc::new(create_default_registry()),
        Arc::new(parking_lot::RwLock::new(PermissionChecker::new(vec![]))),
        event_bus,
        Some(config),
    )
}

/// Create a session rooted at `dir` and return its id.
fn new_session(processor: &SessionProcessor, dir: &Path) -> String {
    processor
        .session_manager
        .create_session(dir.to_path_buf())
        .expect("session should be created")
        .id
}

/// Drain every event published on the bus so far.
fn drain(rx: &mut tokio::sync::broadcast::Receiver<Event>) -> Vec<Event> {
    let mut out = Vec::new();
    while let Ok(event) = rx.try_recv() {
        out.push(event);
    }
    out
}

/// The persisted assistant text for `session_id` (empty string when none).
fn assistant_text(processor: &SessionProcessor, session_id: &str) -> String {
    processor
        .session_manager
        .storage()
        .get_messages(session_id)
        .expect("messages")
        .into_iter()
        .filter(|m| m.role == codemason_agent::message::Role::Assistant)
        .map(|m| m.text_content())
        .next_back()
        .unwrap_or_default()
}

/// A `Config` whose active backend is an inline `remote` descriptor for `url`.
fn remote_config(id: &str, url: &str) -> CodemasonConfig {
    let mut config = CodemasonConfig::default();
    config.execution_backend = Some(ExecutionBackend::Config(codemason_config::BackendConfig {
        id: id.to_string(),
        name: Some("Test remote".to_string()),
        kind: "remote".to_string(),
        url: Some(url.to_string()),
        api_key: Some("test-key".to_string()),
        ..codemason_config::BackendConfig::default()
    }));
    config
}

/// A `Config` binding `agent_id` to a single enabled ACP agent running `script`.
///
/// The turn budget is the production default: it also caps the `initialize` /
/// `session/new` handshake, and booting a Python subprocess has cost over 5s on
/// a loaded runner, so a short budget can fail a slow boot before the scripted
/// handshake reply is read.
fn acp_config(agent_id: &str, script: &Path) -> CodemasonConfig {
    let mut config = CodemasonConfig::default();
    let entry = AcpAgentConfig {
        id: agent_id.to_string(),
        name: None,
        enabled: true,
        command: "python3".to_string(),
        args: vec![script.to_string_lossy().to_string()],
        env: HashMap::new(),
        cwd: None,
        turn_timeout_secs: default_acp_turn_timeout_secs(),
        system_prompt: None,
    };
    let mut agents = HashMap::new();
    agents.insert(agent_id.to_string(), entry);
    config.acp = Some(AcpConfig {
        agents,
        ..AcpConfig::default()
    });
    config
}

/// Write a scratch Python source file and return its absolute path.
///
/// The ACP subprocess is spawned with the session's working directory as cwd (a
/// tempdir), so the script path must be absolute to resolve.
fn write_script(name: &str, body: &str) -> PathBuf {
    let dir = Path::new("target/temp/acp-tests");
    std::fs::create_dir_all(dir).expect("create scratch dir");
    let path = dir.join(name);
    std::fs::write(&path, body).expect("write script");
    std::fs::canonicalize(&path).unwrap_or(path)
}

// ---------------------------------------------------------------------------
// In-process Axum mock of the codemason REST+SSE API
// ---------------------------------------------------------------------------

/// Bind a mock answering `POST /sessions` with a fixed id and
/// `POST /sessions/{id}/messages` with `body` as an SSE stream.
async fn start_mock_server(body: String) -> (String, tokio::task::JoinHandle<()>) {
    let app = Router::new()
        .route("/sessions", post(mock_create_session))
        .route("/sessions/{id}/messages", post(mock_stream))
        .with_state(Arc::new(body));
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0")
        .await
        .expect("bind mock server");
    let addr = listener.local_addr().expect("local addr");
    let handle = tokio::spawn(async move {
        let _ = axum::serve(listener, app).await;
    });
    (format!("http://{addr}"), handle)
}

async fn mock_create_session(Json(_body): Json<Value>) -> Json<Value> {
    Json(json!({ "id": "remote-session-1", "directory": "/remote" }))
}

async fn mock_stream(State(body): State<Arc<String>>) -> Response {
    (
        [(header::CONTENT_TYPE, "text/event-stream")],
        (*body).clone(),
    )
        .into_response()
}

/// Bind a mock that rejects every request with HTTP 500.
async fn start_error_server() -> (String, tokio::task::JoinHandle<()>) {
    let app = Router::new().route(
        "/sessions",
        post(|| async { (StatusCode::INTERNAL_SERVER_ERROR, "session refused") }),
    );
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0")
        .await
        .expect("bind error server");
    let addr = listener.local_addr().expect("local addr");
    let handle = tokio::spawn(async move {
        let _ = axum::serve(listener, app).await;
    });
    (format!("http://{addr}"), handle)
}

/// A URL that nothing listens on. The system never hands out port 1, so unlike a
/// port that was reserved and released, no server of a test running at the same
/// time can be given it.
fn dead_url() -> String {
    "http://127.0.0.1:1".to_string()
}

fn has_text_delta(events: &[Event], text: &str) -> bool {
    events
        .iter()
        .any(|e| matches!(e, Event::TextDelta { text: t, .. } if t == text))
}

fn has_permission_request(events: &[Event], request_id: &str) -> bool {
    events
        .iter()
        .any(|e| matches!(e, Event::PermissionRequested { request_id: r, .. } if r == request_id))
}

fn has_question_request(events: &[Event], request_id: &str) -> bool {
    events
        .iter()
        .any(|e| matches!(e, Event::QuestionRequested { request_id: r, .. } if r == request_id))
}

// ---------------------------------------------------------------------------
// Remote backend turn
// ---------------------------------------------------------------------------

/// An SSE body exercising every `RemoteUpdate` arm of `publish_update`.
const REMOTE_ALL_UPDATES: &str = "event: session_created\ndata: {\"session_id\":\"remote-session-1\"}\n\n\
     event: message_start\ndata: {\"message_id\":\"m-remote\"}\n\n\
     event: text_delta\ndata: {\"text\":\"Hello \"}\n\n\
     event: text_delta\ndata: {\"text\":\"world\"}\n\n\
     event: reasoning_delta\ndata: {\"text\":\"thinking\"}\n\n\
     event: tool_call_start\ndata: {\"call_id\":\"c1\",\"tool\":\"Bash\"}\n\n\
     event: tool_call_end\ndata: {\"call_id\":\"c1\",\"tool\":\"Bash\",\"duration_ms\":12}\n\n\
     event: tool_result\ndata: {\"call_id\":\"c1\",\"tool\":\"Bash\",\"content\":\"ok\",\"content_line_count\":3,\"success\":true}\n\n\
     event: agent_notice\ndata: {\"message\":\"a remote notice\"}\n\n\
     event: permission_requested\ndata: {\"request_id\":\"p1\",\"permission\":\"file:write\",\"description\":\"write a file\",\"options\":[\"allow\",\"deny\"]}\n\n\
     event: question_requested\ndata: {\"request_id\":\"q1\",\"question\":\"which?\",\"options\":[\"a\",\"b\"],\"default_index\":1}\n\n\
     event: agent_error\ndata: {\"error\":\"a remote warning\"}\n\n\
     event: some_new_event\ndata: {\"x\":1}\n\n\
     event: message_end\ndata: {\"message_id\":\"m-remote\",\"reason\":\"stop\"}\n\n";

#[tokio::test]
async fn remote_turn_mirrors_every_update_kind() {
    // FR-021: the remote turn is relayed over REST+SSE and every streamed event
    // is mirrored onto the local bus under the local session id.
    let (url, handle) = start_mock_server(REMOTE_ALL_UPDATES.to_string()).await;
    let processor = make_processor(remote_config(&uid(), &url));
    let dir = crate::test_temp_dir().expect("tempdir");
    let session_id = new_session(&processor, dir.path());
    let agent = AgentInfo::new("general", "General");

    let mut rx = processor.event_bus.subscribe();
    let cancel = Arc::new(AtomicBool::new(false));
    let outcome = processor
        .process_message(&session_id, "say hello", &agent, cancel)
        .await;
    assert!(outcome.is_ok(), "a healthy relay must succeed: {outcome:?}");

    let events = drain(&mut rx);
    assert!(has_text_delta(&events, "Hello "));
    assert!(has_text_delta(&events, "world"));
    assert!(events.iter().any(|e| matches!(
        e,
        Event::ReasoningDelta { text, .. } if text == "thinking"
    )));
    assert!(events.iter().any(|e| matches!(
        e,
        Event::ToolCallStart { tool, .. } if tool == "Bash"
    )));
    assert!(events.iter().any(|e| matches!(
        e,
        Event::ToolCallEnd { tool, error: None, duration_ms: 12, .. } if tool == "Bash"
    )));
    assert!(events.iter().any(|e| matches!(
        e,
        Event::ToolResult { content, success: true, .. } if content == "ok"
    )));
    assert!(events.iter().any(|e| matches!(
        e,
        Event::AgentNotice { message, .. } if message == "a remote notice"
    )));
    assert!(has_permission_request(&events, "p1"));
    assert!(
        !has_question_request(&events, "q1"),
        "an unanswerable remote question must not be mirrored as a local prompt"
    );
    assert!(events.iter().any(|e| matches!(
        e,
        Event::AgentNotice { message, .. } if message.contains("cannot answer questions")
    )));
    assert!(events.iter().any(|e| matches!(
        e,
        Event::AgentError { error, .. } if error == "a remote warning"
    )));
    // The mirrored MessageStart and the terminal MessageEnd both carry the local
    // session id.
    assert!(events.iter().any(|e| matches!(
        e,
        Event::MessageStart { message_id, .. } if message_id == "m-remote"
    )));
    assert!(events.iter().any(|e| matches!(
        e,
        Event::MessageEnd { reason: FinishReason::Stop, session_id: sid, .. } if sid == &session_id
    )));

    // The final assistant text is persisted from the mirrored deltas.
    assert_eq!(assistant_text(&processor, &session_id), "Hello world");
    assert_eq!(
        processor.last_message_end_reason(&session_id),
        Some(FinishReason::Stop),
        "a relayed remote turn records its terminal reason like the local loop"
    );
    handle.abort();
}

#[tokio::test]
async fn remote_turn_maps_a_non_default_finish_reason_label() {
    // `finish_reason_for` maps the terminal label; "cancelled" is not the default.
    let body = "event: text_delta\ndata: {\"text\":\"done\"}\n\n\
                event: message_end\ndata: {\"message_id\":\"m1\",\"reason\":\"cancelled\"}\n\n";
    let (url, handle) = start_mock_server(body.to_string()).await;
    let processor = make_processor(remote_config(&uid(), &url));
    let dir = crate::test_temp_dir().expect("tempdir");
    let session_id = new_session(&processor, dir.path());
    let agent = AgentInfo::new("general", "General");

    let mut rx = processor.event_bus.subscribe();
    let cancel = Arc::new(AtomicBool::new(false));
    processor
        .process_message(&session_id, "go", &agent, cancel)
        .await
        .expect("relay succeeds");

    let events = drain(&mut rx);
    assert!(events.iter().any(|e| matches!(
        e,
        Event::MessageEnd {
            reason: FinishReason::Cancelled,
            ..
        }
    )));
    handle.abort();
}

#[tokio::test]
async fn remote_turn_failure_runs_fail_turn_and_describe() {
    // FR-034: a non-2xx provisioning answer fails the turn. `fail_turn` publishes
    // the `AgentError` (through `describe`) and the terminal `MessageEnd`.
    let (url, handle) = start_error_server().await;
    let processor = make_processor(remote_config(&uid(), &url));
    let dir = crate::test_temp_dir().expect("tempdir");
    let session_id = new_session(&processor, dir.path());
    let agent = AgentInfo::new("general", "General");

    let mut rx = processor.event_bus.subscribe();
    let cancel = Arc::new(AtomicBool::new(false));
    let error = processor
        .process_message(&session_id, "go", &agent, cancel)
        .await
        .expect_err("a rejected session must fail the turn");

    let backend = error
        .downcast_ref::<BackendError>()
        .expect("structured backend failure");
    assert_eq!(backend.error_kind(), BackendErrorKind::Protocol);

    let events = drain(&mut rx);
    assert!(events.iter().any(|e| matches!(
        e,
        Event::AgentError { error, .. }
            if error == "remote backend 'Test remote': execution backend 'remote' failed (Protocol): the remote server rejected session creation (HTTP 500): session refused"
    )));
    assert!(events.iter().any(|e| matches!(
        e,
        Event::MessageEnd {
            reason: FinishReason::Stop,
            ..
        }
    )));
    // An assistant placeholder is persisted even on failure.
    assert_eq!(assistant_text(&processor, &session_id), "");
    handle.abort();
}

#[tokio::test]
async fn remote_turn_unreachable_server_is_a_provision_failure() {
    // FR-031: an unreachable server fails at provisioning, never on the host.
    let processor = make_processor(remote_config(&uid(), &dead_url()));
    let dir = crate::test_temp_dir().expect("tempdir");
    let session_id = new_session(&processor, dir.path());
    let agent = AgentInfo::new("general", "General");

    let cancel = Arc::new(AtomicBool::new(false));
    let error = processor
        .process_message(&session_id, "go", &agent, cancel)
        .await
        .expect_err("an unreachable server must fail the turn");
    let backend = error
        .downcast_ref::<BackendError>()
        .expect("structured backend failure");
    assert_eq!(backend.error_kind(), BackendErrorKind::Provision);
}

#[tokio::test]
async fn remote_turn_reports_a_stream_that_drops_mid_turn() {
    // FR-034: a stream that closes before `message_end` fails the turn, but the
    // partial update that arrived is still mirrored.
    let body = "event: text_delta\ndata: {\"text\":\"partial\"}\n\n".to_string();
    let (url, handle) = start_mock_server(body).await;
    let processor = make_processor(remote_config(&uid(), &url));
    let dir = crate::test_temp_dir().expect("tempdir");
    let session_id = new_session(&processor, dir.path());
    let agent = AgentInfo::new("general", "General");

    let mut rx = processor.event_bus.subscribe();
    let cancel = Arc::new(AtomicBool::new(false));
    let error = processor
        .process_message(&session_id, "go", &agent, cancel)
        .await
        .expect_err("a dropped stream must fail the turn");
    let backend = error
        .downcast_ref::<BackendError>()
        .expect("structured backend failure");
    assert_eq!(backend.error_kind(), BackendErrorKind::Protocol);

    let events = drain(&mut rx);
    assert!(has_text_delta(&events, "partial"));
    handle.abort();
}

#[tokio::test]
async fn remote_turn_cancellation_reports_the_cancelled_reason() {
    // FR-034: a cancelled relay is reported as a cancellation, not a hard error.
    let body = "event: text_delta\ndata: {\"text\":\"x\"}\n\n\
                event: message_end\ndata: {\"message_id\":\"m1\",\"reason\":\"stop\"}\n\n";
    let (url, handle) = start_mock_server(body.to_string()).await;
    let processor = make_processor(remote_config(&uid(), &url));
    let dir = crate::test_temp_dir().expect("tempdir");
    let session_id = new_session(&processor, dir.path());
    let agent = AgentInfo::new("general", "General");

    let mut rx = processor.event_bus.subscribe();
    let cancel = Arc::new(AtomicBool::new(true));
    processor
        .process_message(&session_id, "go", &agent, cancel)
        .await
        .expect("a cancelled remote turn takes the same success shape as a local cancel");

    let events = drain(&mut rx);
    assert!(events.iter().any(|e| matches!(
        e,
        Event::MessageEnd {
            reason: FinishReason::Cancelled,
            ..
        }
    )));
    assert!(
        !events.iter().any(|e| matches!(e, Event::AgentError { .. })),
        "a user-requested cancel must not be reported as an error"
    );
    assert_eq!(
        processor.last_message_end_reason(&session_id),
        Some(FinishReason::Cancelled)
    );
    handle.abort();
}

#[tokio::test]
async fn remote_turn_uses_a_session_backend_override() {
    // FR-033: a scheduled run confined to the `remote` backend relays its turn
    // even when the global config selects the host backend.
    let (url, handle) = start_mock_server(REMOTE_ALL_UPDATES.to_string()).await;
    let processor = make_processor(CodemasonConfig::default());
    let dir = crate::test_temp_dir().expect("tempdir");
    let session_id = new_session(&processor, dir.path());
    let agent = AgentInfo::new("general", "General");

    let descriptor = codemason_config::BackendConfig {
        id: uid(),
        name: Some("Override remote".to_string()),
        kind: "remote".to_string(),
        url: Some(url),
        api_key: Some("test-key".to_string()),
        ..codemason_config::BackendConfig::default()
    };
    register_session_backend(&session_id, descriptor);

    let cancel = Arc::new(AtomicBool::new(false));
    let result = processor
        .process_message(&session_id, "go", &agent, cancel)
        .await;
    clear_session_backend(&session_id);
    assert!(
        result.is_ok(),
        "the override must relay the turn: {result:?}"
    );
    assert_eq!(assistant_text(&processor, &session_id), "Hello world");
    handle.abort();
}

#[tokio::test]
async fn no_dispatch_when_local_and_unbound() {
    // `remote_backend_for_active` and `acp_agent_for_active` both resolve to
    // `None` for a default config with an unbound agent, so the turn falls
    // through to local preparation (which fails here for want of a model).
    let processor = make_processor(CodemasonConfig::default());
    let dir = crate::test_temp_dir().expect("tempdir");
    let session_id = new_session(&processor, dir.path());
    let agent = AgentInfo::new("general", "General");

    let cancel = Arc::new(AtomicBool::new(false));
    let error = processor
        .process_message(&session_id, "go", &agent, cancel)
        .await
        .expect_err("no model => local prep fails");
    assert!(
        error.to_string().contains("no model configured"),
        "unexpected error: {error}"
    );
}

// ---------------------------------------------------------------------------
// A failed turn says so before it ends
// ---------------------------------------------------------------------------

/// Whether `events` say of the turn that they end that it failed: once, and
/// right before the `MessageEnd` with the same message id. Only the error of the
/// turn can stand between them.
fn turn_failed(events: &[Event]) -> bool {
    let ends: Vec<usize> = (0..events.len())
        .filter(|&i| matches!(events[i], Event::MessageEnd { .. }))
        .collect();
    assert_eq!(ends.len(), 1, "one end: {events:?}");
    let failures = events
        .iter()
        .filter(|e| matches!(e, Event::TurnFailed { .. }))
        .count();
    if failures == 0 {
        return false;
    }
    assert_eq!(failures, 1, "said once: {events:?}");
    let Event::MessageEnd { message_id, .. } = &events[ends[0]] else {
        unreachable!("filtered above");
    };
    let last = ends[0] - 1;
    let at = last - usize::from(matches!(events[last], Event::AgentError { .. }));
    assert!(
        matches!(&events[at], Event::TurnFailed { message_id: id, .. } if id == message_id),
        "right before its end: {events:?}"
    );
    true
}

/// Runs one turn of `agent` under `config` and returns what it published.
async fn events_of_turn(config: CodemasonConfig, agent: AgentInfo) -> Vec<Event> {
    events_of_turn_on(&make_processor(config), agent).await
}

/// [`events_of_turn`] by `processor`.
async fn events_of_turn_on(processor: &SessionProcessor, agent: AgentInfo) -> Vec<Event> {
    let dir = crate::test_temp_dir().expect("tempdir");
    let session_id = new_session(processor, dir.path());
    let mut rx = processor.event_bus.subscribe();
    let cancel = Arc::new(AtomicBool::new(false));
    // The events are what is looked at.
    let _ = processor
        .process_message(&session_id, "go", &agent, cancel)
        .await;
    drain(&mut rx)
}

/// [`turn_failed`], with the error of the turn between that and its end.
fn failed_with_its_error(events: &[Event]) -> bool {
    turn_failed(events)
        && matches!(
            events,
            [.., Event::AgentError { .. }, Event::MessageEnd { .. }]
        )
}

#[tokio::test]
async fn every_failed_dispatch_says_that_the_turn_failed() {
    let general = || AgentInfo::new("general", "General");
    // No model: the client of a local turn cannot be made.
    let events = events_of_turn(CodemasonConfig::default(), general()).await;
    assert!(failed_with_its_error(&events), "client: {events:?}");
    let events = events_of_turn(remote_config(&uid(), &dead_url()), general()).await;
    assert!(failed_with_its_error(&events), "remote: {events:?}");
    let script = write_script("rad_fail_agent.py", "import sys\nsys.exit(7)\n");
    let agent = AgentInfo::new("rad-acp-fail", "Rad ACP");
    let events = events_of_turn(acp_config("rad-acp-fail", &script), agent).await;
    assert!(failed_with_its_error(&events), "ACP: {events:?}");
}

/// The relay itself works; it is the server's own turn that fails.
#[tokio::test]
async fn a_turn_that_failed_on_the_remote_server_has_failed_here() {
    let failed = "event: agent_error\ndata: {\"error\":\"no client\"}\n\n\
                  event: turn_failed\ndata: {\"message_id\":\"m1\"}\n\n\
                  event: message_end\ndata: {\"message_id\":\"m1\",\"reason\":\"stop\"}\n\n";
    for (body, expected) in [(failed, true), (REMOTE_ALL_UPDATES, false)] {
        let (url, handle) = start_mock_server(body.to_string()).await;
        let agent = AgentInfo::new("general", "General");
        let events = events_of_turn(remote_config(&uid(), &url), agent).await;
        assert_eq!(turn_failed(&events), expected, "{body}");
        handle.abort();
    }
}

/// It is said here as soon as the server says it, and only once, whatever ends
/// the turn then.
#[tokio::test]
async fn a_failure_on_the_remote_server_is_passed_on_at_once() {
    let start = "event: message_start\ndata: {\"message_id\":\"m1\"}\n\n\
                 event: turn_failed\ndata: {\"message_id\":\"m1\"}\n\n\
                 event: agent_error\ndata: {\"error\":\"no client\"}\n\n";
    let end = "event: message_end\ndata: {\"message_id\":\"m1\",\"reason\":\"stop\"}\n\n";
    // The stream of the second one breaks off.
    for (body, errors) in [(format!("{start}{end}"), 1), (start.to_string(), 2)] {
        let (url, handle) = start_mock_server(body).await;
        let agent = AgentInfo::new("general", "General");
        let events = events_of_turn(remote_config(&uid(), &url), agent).await;
        handle.abort();
        let is_error = |e: &&Event| matches!(e, Event::AgentError { .. });
        assert_eq!(events.iter().filter(is_error).count(), errors, "{events:?}");
        let failures: Vec<_> = (0..events.len())
            .filter(|&i| matches!(events[i], Event::TurnFailed { .. }))
            .collect();
        assert_eq!(failures.len(), 1, "said once: {events:?}");
        let rest = &events[failures[0]..];
        let Some(Event::MessageEnd { message_id, .. }) = rest.last() else {
            panic!("it ends: {events:?}");
        };
        assert!(
            matches!(&rest[0], Event::TurnFailed { message_id: id, .. } if id == message_id),
            "of this turn: {events:?}"
        );
        assert_eq!(rest.iter().filter(is_error).count(), errors, "{events:?}");
    }
}

/// A session waits for the end of a turn that has said that it failed, so that
/// comes also when the reply cannot be stored.
#[tokio::test]
async fn a_failure_on_the_remote_server_ends_when_the_reply_cannot_be_stored() {
    let body = "event: turn_failed\ndata: {\"message_id\":\"m1\"}\n\n\
                event: agent_error\ndata: {\"error\":\"no client\"}\n\n\
                event: message_end\ndata: {\"message_id\":\"m1\",\"reason\":\"stop\"}\n\n";
    let (url, handle) = start_mock_server(body.to_string()).await;
    let dir = crate::test_temp_dir().expect("tempdir");
    let path = dir.path().join("messages.db");
    let storage = Storage::open(&path).expect("storage");
    rusqlite::Connection::open(&path)
        .expect("connection")
        .execute_batch(
            "CREATE TRIGGER full BEFORE UPDATE ON messages \
             BEGIN SELECT RAISE(ABORT, 'the disk is full'); END;",
        )
        .expect("trigger");
    let processor = make_processor_on(storage, remote_config(&uid(), &url));
    let events = events_of_turn_on(&processor, AgentInfo::new("general", "General")).await;
    handle.abort();
    assert!(failed_with_its_error(&events), "{events:?}");
}

/// What the events of a turn say cut it off, right before its end.
fn cut_off(events: &[Event]) -> Option<CutOff> {
    let cuts = events.iter().enumerate().filter_map(|(at, event)| {
        let Event::TurnCutOff {
            message_id, cause, ..
        } = event
        else {
            return None;
        };
        assert!(
            matches!(&events[at + 1], Event::MessageEnd { message_id: id, .. } if id == message_id),
            "right before its end: {events:?}"
        );
        Some(*cause)
    });
    let cuts: Vec<CutOff> = cuts.collect();
    assert!(cuts.len() <= 1, "said once: {events:?}");
    cuts.first().copied()
}

#[tokio::test]
async fn a_turn_that_was_cut_off_on_the_remote_server_was_cut_off_here() {
    for (cause, expected) in [
        ("step_limit", Some(CutOff::StepLimit)),
        ("reply_length", Some(CutOff::ReplyLength)),
        ("context_window", Some(CutOff::ContextWindow)),
        ("blocked", Some(CutOff::Blocked)),
        ("a cause of a later version", Some(CutOff::ReplyLength)),
    ] {
        let body = format!(
            "event: turn_cut_off\ndata: {{\"message_id\":\"m1\",\"cause\":\"{cause}\"}}\n\n\
             event: message_end\ndata: {{\"message_id\":\"m1\",\"reason\":\"tool_use\"}}\n\n"
        );
        let (url, handle) = start_mock_server(body).await;
        let agent = AgentInfo::new("general", "General");
        let events = events_of_turn(remote_config(&uid(), &url), agent).await;
        assert_eq!(cut_off(&events), expected, "{cause}");
        assert!(!turn_failed(&events), "{cause}: it has not failed");
        handle.abort();
    }
}

/// An ACP agent that refuses says so in an event. The reason of the end stays,
/// so a sub-agent that is one has the status that it always had.
#[tokio::test]
async fn an_acp_agent_that_refuses_is_blocked_and_ends_as_before() {
    let refuses = ACP_HANGING_AGENT.replace(
        "    else:",
        "        send({\"id\": req[\"id\"], \"result\": {\"stopReason\": \"refusal\"}})\n    else:",
    );
    let script = write_script("rad_refusing_agent.py", &refuses);
    let agent = AgentInfo::new("general", "General");
    let events = events_of_turn(acp_config("general", &script), agent).await;
    assert_eq!(cut_off(&events), Some(CutOff::Blocked));
    assert!(!turn_failed(&events), "it has not failed");
    let stop =
        |e: &Event| matches!(e, Event::MessageEnd { reason, .. } if *reason == FinishReason::Stop);
    assert!(events.iter().any(stop), "{events:?}");

    let processor = Arc::new(make_processor(acp_config("general", &script)));
    let dir = crate::test_temp_dir().expect("tempdir");
    let parent = new_session(&processor, dir.path());
    let bus = Arc::clone(&processor.event_bus);
    let manager = AgentManager::new(bus, Arc::clone(&processor), 4, 300);
    let run = manager.spawn_sync(&parent, "general", "go", None, dir.path(), None);
    let entry = run.await.expect("it ends").entry;
    assert_eq!(entry.status, TaskStatus::Completed);
}

/// The reason of the end does not tell, so the status of the report does.
#[tokio::test]
async fn a_sub_agent_that_an_acp_agent_cuts_off_has_a_truncated_report() {
    for (stop_reason, expected) in [
        ("max_tokens", ReportStatus::Truncated),
        ("max_turn_requests", ReportStatus::Truncated),
        ("refusal", ReportStatus::Truncated),
        ("end_turn", ReportStatus::Complete),
    ] {
        let ends = format!(
            "        send({{\"id\": req[\"id\"], \"result\": {{\"stopReason\": \"{stop_reason}\"}}}})\n    else:"
        );
        let script = write_script(
            &format!("rad_{stop_reason}_agent.py"),
            &ACP_HANGING_AGENT.replace("    else:", &ends),
        );
        let processor = Arc::new(make_processor(acp_config("general", &script)));
        let dir = crate::test_temp_dir().expect("tempdir");
        let parent = new_session(&processor, dir.path());
        let bus = Arc::clone(&processor.event_bus);
        let manager = AgentManager::new(bus, Arc::clone(&processor), 4, 300);
        let run = manager.spawn_sync(&parent, "general", "go", None, dir.path(), None);
        let result = run.await.expect("it ends");
        assert_eq!(result.entry.report_status, expected, "{stop_reason}");
        assert_eq!(result.response, "partial", "{stop_reason}: the text stays");
    }
}

/// An ACP agent that answers the handshake, starts to reply and then hangs.
const ACP_HANGING_AGENT: &str = r#"
import sys, json

def send(obj):
    sys.stdout.write(json.dumps({"jsonrpc": "2.0", **obj}) + "\n")
    sys.stdout.flush()

for line in sys.stdin:
    req = json.loads(line)
    if req["method"] == "session/prompt":
        send({"method": "session/update", "params": {"sessionId": "s-1", "update": {
            "sessionUpdate": "agent_message_chunk",
            "content": {"type": "text", "text": "partial"}}}})
    else:
        send({"id": req["id"], "result": {"protocolVersion": 1, "sessionId": "s-1"}})
"#;

/// Waits until a turn whose agent hangs has started to reply.
async fn reply_starts(rx: &mut tokio::sync::broadcast::Receiver<Event>) {
    let started = async { while !matches!(rx.recv().await, Ok(Event::TextDelta { .. })) {} };
    tokio::time::timeout(Duration::from_secs(60), started)
        .await
        .expect("the agent starts to reply");
}

/// The user stopped it, so it is cancelled, as a local or a remote turn is.
#[tokio::test]
async fn a_stopped_acp_turn_is_cancelled_and_has_not_failed() {
    let script = write_script("rad_stopped_agent.py", ACP_HANGING_AGENT);
    let processor = make_processor(acp_config("rad-acp-stopped", &script));
    let dir = crate::test_temp_dir().expect("tempdir");
    let session_id = new_session(&processor, dir.path());
    let agent = AgentInfo::new("rad-acp-stopped", "Rad ACP Stopped");
    let mut rx = processor.event_bus.subscribe();
    let cancel = Arc::new(AtomicBool::new(false));

    let turn = processor.process_message(&session_id, "go", &agent, Arc::clone(&cancel));
    let stop = async {
        reply_starts(&mut rx).await;
        cancel.store(true, Ordering::SeqCst);
    };
    let (result, ()) = tokio::join!(turn, stop);

    let events = drain(&mut rx);
    assert!(!turn_failed(&events), "it has not failed: {events:?}");
    let errors = events
        .iter()
        .filter(|e| matches!(e, Event::AgentError { .. }))
        .count();
    assert_eq!(errors, 0, "nothing is reported as an error: {events:?}");
    let cancelled = events.iter().any(|e| {
        matches!(
            e,
            Event::MessageEnd {
                reason: FinishReason::Cancelled,
                ..
            }
        )
    });
    assert!(cancelled, "it ends as cancelled: {events:?}");
    result.expect("a stopped turn is no error");
    let last = processor.last_message_end_reason(&session_id);
    assert_eq!(last, Some(FinishReason::Cancelled));
}

/// Workflow steps and scheduled jobs read the same status.
#[tokio::test]
async fn a_stopped_acp_sub_agent_is_cancelled_and_not_completed() {
    let script = write_script("rad_stopped_sub_agent.py", ACP_HANGING_AGENT);
    let processor = Arc::new(make_processor(acp_config("general", &script)));
    let dir = crate::test_temp_dir().expect("tempdir");
    let parent = new_session(&processor, dir.path());
    let bus = Arc::clone(&processor.event_bus);
    let manager = AgentManager::new(bus, Arc::clone(&processor), 4, 300);

    let mut rx = processor.event_bus.subscribe();
    let run = manager.spawn_sync(&parent, "general", "go", None, dir.path(), None);
    let stop = async {
        reply_starts(&mut rx).await;
        manager.cancel_all(&parent).await;
    };
    let (result, ()) = tokio::join!(run, stop);
    let entry = result.expect("a stopped sub-agent is no error").entry;
    assert_eq!(entry.status, TaskStatus::Cancelled);

    let task = manager
        .spawn_background(&parent, "general", "go", None, dir.path(), None)
        .await
        .expect("spawn");
    reply_starts(&mut rx).await;
    manager.cancel_agent(&task.id).await.expect("cancel");
    let ended = async {
        loop {
            match rx.recv().await.expect("an event") {
                Event::SubagentCancelled { task_id, .. } if task_id == task.id => return true,
                Event::SubagentComplete { task_id, .. } if task_id == task.id => return false,
                _ => {}
            }
        }
    };
    let cancelled = tokio::time::timeout(Duration::from_secs(60), ended).await;
    assert!(cancelled.expect("it ends"), "it is not completed");
}

// ---------------------------------------------------------------------------
// ACP agent turn
// ---------------------------------------------------------------------------

/// A Python ACP agent that completes the handshake, then emits one of every
/// `session/update` kind before replying to `session/prompt`.
const ACP_MULTI_UPDATE_AGENT: &str = r#"
import sys, json

def send(obj):
    sys.stdout.write(json.dumps(obj) + "\n")
    sys.stdout.flush()

def update(body):
    send({"jsonrpc": "2.0", "method": "session/update",
          "params": {"sessionId": "s-1", "update": body}})

for line in sys.stdin:
    line = line.strip()
    if not line:
        continue
    req = json.loads(line)
    method = req.get("method")
    rid = req.get("id")
    if method == "initialize":
        send({"jsonrpc": "2.0", "id": rid, "result": {"protocolVersion": 1}})
    elif method == "session/new":
        send({"jsonrpc": "2.0", "id": rid, "result": {"sessionId": "s-1"}})
    elif method == "session/prompt":
        update({"sessionUpdate": "agent_message_chunk",
                "content": {"type": "text", "text": "Hello from ACP"}})
        update({"sessionUpdate": "agent_thought_chunk",
                "content": {"type": "text", "text": "reasoning"}})
        update({"sessionUpdate": "tool_call", "toolCallId": "tc-1",
                "title": "run tests", "status": "completed"})
        update({"sessionUpdate": "tool_call", "toolCallId": "tc-2",
                "title": "failing tool", "status": "failed"})
        update({"sessionUpdate": "tool_call", "toolCallId": "tc-3",
                "title": "started", "status": "in_progress"})
        update({"sessionUpdate": "tool_call_update", "toolCallId": "tc-3",
                "title": "started", "status": "completed"})
        update({"sessionUpdate": "tool_call_update", "toolCallId": "tc-3"})
        update({"sessionUpdate": "plan", "entries": [{"content": "a"}, {"content": "b"}]})
        update({"sessionUpdate": "some_new_kind", "foo": 1})
        send({"jsonrpc": "2.0", "id": rid, "result": {"stopReason": "end_turn"}})
        sys.stdout.flush()
"#;

#[tokio::test]
async fn acp_turn_renders_every_update_kind() {
    // FR-022: the turn is relayed to the bound ACP subprocess and each streamed
    // `session/update` is bridged onto the local bus.
    let script = write_script("rad_multi_update_agent.py", ACP_MULTI_UPDATE_AGENT);
    let processor = make_processor(acp_config("rad-acp", &script));
    let dir = crate::test_temp_dir().expect("tempdir");
    let session_id = new_session(&processor, dir.path());
    let agent = AgentInfo::new("rad-acp", "Rad ACP");

    let mut rx = processor.event_bus.subscribe();
    let cancel = Arc::new(AtomicBool::new(false));
    processor
        .process_message(&session_id, "hi", &agent, cancel)
        .await
        .expect("the ACP relay must succeed");

    let events = drain(&mut rx);
    assert!(has_text_delta(&events, "Hello from ACP"));
    assert!(events.iter().any(|e| matches!(
        e,
        Event::ReasoningDelta { text, .. } if text == "reasoning"
    )));
    let starts = events
        .iter()
        .filter(|e| matches!(e, Event::ToolCallStart { .. }))
        .count();
    assert_eq!(starts, 3, "three tool_call notifications start calls");
    let ends = events
        .iter()
        .filter(|e| matches!(e, Event::ToolCallEnd { .. }))
        .count();
    assert_eq!(
        ends, 3,
        "completed/failed tool calls and one status update end"
    );
    assert!(events.iter().any(|e| matches!(
        e,
        Event::ToolCallEnd { error: Some(msg), .. } if msg == "tool call failed"
    )));
    assert!(events.iter().any(|e| matches!(
        e,
        Event::AgentNotice { message, .. }
            if message == "ACP agent proposed a plan with 2 step(s)"
    )));
    assert!(events.iter().any(|e| matches!(
        e,
        Event::AgentNotice { message, .. }
            if message == "ACP agent update: some_new_kind"
    )));
    assert!(events.iter().any(|e| matches!(
        e,
        Event::MessageEnd {
            reason: FinishReason::Stop,
            ..
        }
    )));

    assert_eq!(assistant_text(&processor, &session_id), "Hello from ACP");
}

/// An ACP agent that reports one already-completed `tool_call`, then a second
/// call that is updated to `in_progress` before it completes.
const ACP_TOOL_LIFECYCLE_AGENT: &str = r#"
import sys, json

def send(obj):
    sys.stdout.write(json.dumps(obj) + "\n")
    sys.stdout.flush()

def update(body):
    send({"jsonrpc": "2.0", "method": "session/update",
          "params": {"sessionId": "s-1", "update": body}})

for line in sys.stdin:
    line = line.strip()
    if not line:
        continue
    req = json.loads(line)
    method = req.get("method")
    rid = req.get("id")
    if method == "initialize":
        send({"jsonrpc": "2.0", "id": rid, "result": {"protocolVersion": 1}})
    elif method == "session/new":
        send({"jsonrpc": "2.0", "id": rid, "result": {"sessionId": "s-1"}})
    elif method == "session/prompt":
        update({"sessionUpdate": "tool_call", "toolCallId": "tc-1",
                "title": "run tests", "status": "completed"})
        update({"sessionUpdate": "tool_call", "toolCallId": "tc-2",
                "title": "build", "status": "pending"})
        update({"sessionUpdate": "tool_call_update", "toolCallId": "tc-2",
                "title": "build", "status": "in_progress"})
        update({"sessionUpdate": "tool_call_update", "toolCallId": "tc-2",
                "status": "completed"})
        send({"jsonrpc": "2.0", "id": rid, "result": {"stopReason": "end_turn"}})
        sys.stdout.flush()
"#;

#[tokio::test]
async fn acp_turn_ends_each_tool_call_once_with_its_id() {
    // A terminal `tool_call` must end with its own call id and title (a UI pairs
    // start and end by id), and a non-terminal `tool_call_update`
    // (`in_progress`) must not end the call early.
    let script = write_script("rad_tool_lifecycle_agent.py", ACP_TOOL_LIFECYCLE_AGENT);
    let processor = make_processor(acp_config("rad-acp-life", &script));
    let dir = crate::test_temp_dir().expect("tempdir");
    let session_id = new_session(&processor, dir.path());
    let agent = AgentInfo::new("rad-acp-life", "Rad ACP lifecycle");

    let mut rx = processor.event_bus.subscribe();
    let cancel = Arc::new(AtomicBool::new(false));
    processor
        .process_message(&session_id, "hi", &agent, cancel)
        .await
        .expect("the ACP relay must succeed");

    let ends: Vec<(String, String)> = drain(&mut rx)
        .into_iter()
        .filter_map(|e| match e {
            Event::ToolCallEnd { call_id, tool, .. } => Some((call_id, tool)),
            _ => None,
        })
        .collect();
    assert_eq!(
        ends,
        vec![
            ("tc-1".to_string(), "run tests".to_string()),
            ("tc-2".to_string(), "build".to_string()),
        ],
        "each call ends once, on its terminal status, with its own id and title"
    );
}

#[tokio::test]
async fn acp_turn_failure_on_subprocess_exit_publishes_describe() {
    // FR-036: a subprocess that exits before replying fails the turn; the failure
    // is published through `describe` and the turn returns `Err`.
    let script = write_script(
        "rad_exit_agent.py",
        "import sys\nsys.stderr.write('boom\\n')\nsys.stderr.flush()\nsys.exit(7)\n",
    );
    let processor = make_processor(acp_config("rad-acp-exit", &script));
    let dir = crate::test_temp_dir().expect("tempdir");
    let session_id = new_session(&processor, dir.path());
    let agent = AgentInfo::new("rad-acp-exit", "Rad ACP Exit");

    let mut rx = processor.event_bus.subscribe();
    let cancel = Arc::new(AtomicBool::new(false));
    let error = processor
        .process_message(&session_id, "hi", &agent, cancel)
        .await
        .expect_err("an exiting subprocess must fail the turn");
    assert!(
        error
            .downcast_ref::<codemason_agent::acp::AcpError>()
            .is_some(),
        "the cause must be an AcpError: {error}"
    );

    let events = drain(&mut rx);
    assert!(events.iter().any(|e| matches!(e, Event::AgentError { .. })));
    assert!(events.iter().any(|e| matches!(
        e,
        Event::MessageEnd {
            reason: FinishReason::Stop,
            ..
        }
    )));
    assert_eq!(assistant_text(&processor, &session_id), "");
}

#[tokio::test]
async fn acp_turn_failure_on_missing_command_is_a_spawn_error() {
    // FR-036: a command that cannot be spawned fails the turn with `describe`.
    let script = write_script("rad_unused_agent.py", "pass\n");
    // Build the config with a bogus command directly.
    let mut config = acp_config("rad-acp-missing", &script);
    if let Some(acp) = config.acp.as_mut()
        && let Some(entry) = acp.agents.get_mut("rad-acp-missing")
    {
        entry.command = "/nonexistent/acp-agent-does-not-exist".to_string();
        entry.args = Vec::new();
    }
    let processor = make_processor(config);
    let dir = crate::test_temp_dir().expect("tempdir");
    let session_id = new_session(&processor, dir.path());
    let agent = AgentInfo::new("rad-acp-missing", "Rad ACP Missing");

    let cancel = Arc::new(AtomicBool::new(false));
    let error = processor
        .process_message(&session_id, "hi", &agent, cancel)
        .await
        .expect_err("a missing command must fail the turn");
    let acp_error = error
        .downcast_ref::<codemason_agent::acp::AcpError>()
        .expect("structured ACP failure");
    assert_eq!(acp_error.kind(), codemason_agent::acp::AcpErrorKind::Spawn);
}

// ---------------------------------------------------------------------------
// Session backend from project Properties (`sessions.execution_backend`)
// ---------------------------------------------------------------------------

/// A config whose global backend is `local` and whose `backends` list has a
/// `remote` entry at `url`.
fn local_config_with_remote(url: &str) -> CodemasonConfig {
    let mut config = CodemasonConfig::default();
    config.backends.push(codemason_config::BackendConfig {
        id: uid(),
        name: Some("Listed remote".to_string()),
        kind: "remote".to_string(),
        url: Some(url.to_string()),
        api_key: Some("test-key".to_string()),
        ..codemason_config::BackendConfig::default()
    });
    config
}

#[tokio::test]
async fn remote_turn_uses_the_session_stored_backend() {
    // A session created in a project set to `remote` relays even though the
    // global backend is `local`.
    let (url, handle) = start_mock_server(REMOTE_ALL_UPDATES.to_string()).await;
    let processor = make_processor(local_config_with_remote(&url));
    let dir = crate::test_temp_dir().expect("tempdir");
    let session_id = new_session(&processor, dir.path());
    processor
        .session_manager
        .storage()
        .set_session_backend(&session_id, Some("remote"))
        .expect("store backend");
    let agent = AgentInfo::new("general", "General");

    let cancel = Arc::new(AtomicBool::new(false));
    let result = processor
        .process_message(&session_id, "go", &agent, cancel)
        .await;
    assert!(result.is_ok(), "the stored backend relays: {result:?}");
    assert_eq!(assistant_text(&processor, &session_id), "Hello world");
    handle.abort();
}

#[tokio::test]
async fn remote_turn_uses_the_entry_the_session_stores() {
    // Two entries share the kind; the session names the second one. The first
    // is unreachable, so relaying to it would fail the turn.
    let (url, handle) = start_mock_server(REMOTE_ALL_UPDATES.to_string()).await;
    let mut config = local_config_with_remote("http://127.0.0.1:1");
    config
        .backends
        .extend(local_config_with_remote(&url).backends);
    let entry = config.backends[1].id.clone();
    let processor = make_processor(config);
    let dir = crate::test_temp_dir().expect("tempdir");
    let agent = AgentInfo::new("general", "General");

    // As a project stores it, and as a sandboxed job does for its sub-agents.
    for stored in [entry.clone(), format!("job:{entry}")] {
        let session_id = new_session(&processor, dir.path());
        processor
            .session_manager
            .storage()
            .set_session_backend(&session_id, Some(&stored))
            .expect("store backend");

        let cancel = Arc::new(AtomicBool::new(false));
        let result = processor
            .process_message(&session_id, "go", &agent, cancel)
            .await;
        assert!(result.is_ok(), "`{stored}` relays: {result:?}");
        assert_eq!(assistant_text(&processor, &session_id), "Hello world");
    }
    handle.abort();
}

#[tokio::test]
async fn a_turn_fails_when_the_stored_entry_is_gone() {
    // Running it on the global backend could run its tools on the host.
    let processor = make_processor(CodemasonConfig::default());
    let mut rx = processor.event_bus.subscribe();
    let dir = crate::test_temp_dir().expect("tempdir");
    let agent = AgentInfo::new("general", "General");

    for stored in ["sandbox", "job:sandbox"] {
        let session_id = new_session(&processor, dir.path());
        processor
            .session_manager
            .storage()
            .set_session_backend(&session_id, Some(stored))
            .expect("store backend");

        let cancel = Arc::new(AtomicBool::new(false));
        let error = processor
            .process_message(&session_id, "go", &agent, cancel)
            .await
            .expect_err("the backend cannot be resolved");
        assert!(error.to_string().contains("`sandbox`"), "{error}");
        let events = drain(&mut rx);
        assert!(events.iter().any(|e| matches!(e, Event::AgentError { .. })));
        assert!(events.iter().any(|e| matches!(e, Event::MessageEnd { .. })));
    }
}

#[tokio::test]
async fn no_relay_when_the_session_stored_backend_is_local() {
    // A session pinned to `local` runs locally even though the global
    // backend is `remote`: local preparation fails for want of a model.
    let (url, handle) = start_mock_server(REMOTE_ALL_UPDATES.to_string()).await;
    let processor = make_processor(remote_config(&uid(), &url));
    let dir = crate::test_temp_dir().expect("tempdir");
    let session_id = new_session(&processor, dir.path());
    processor
        .session_manager
        .storage()
        .set_session_backend(&session_id, Some("local"))
        .expect("store backend");
    let agent = AgentInfo::new("general", "General");

    let cancel = Arc::new(AtomicBool::new(false));
    let error = processor
        .process_message(&session_id, "go", &agent, cancel)
        .await
        .expect_err("no model => local prep fails");
    assert!(
        error.to_string().contains("no model configured"),
        "unexpected error: {error}"
    );
    handle.abort();
}

#[tokio::test]
async fn scheduled_override_wins_over_the_session_stored_backend() {
    // FR-033: a scheduled job's backend is kept even when the session's
    // project pins another kind.
    let (url, handle) = start_mock_server(REMOTE_ALL_UPDATES.to_string()).await;
    let processor = make_processor(CodemasonConfig::default());
    let dir = crate::test_temp_dir().expect("tempdir");
    let session_id = new_session(&processor, dir.path());
    processor
        .session_manager
        .storage()
        .set_session_backend(&session_id, Some("local"))
        .expect("store backend");
    register_session_backend(
        &session_id,
        codemason_config::BackendConfig {
            id: uid(),
            name: Some("Scheduled remote".to_string()),
            kind: "remote".to_string(),
            url: Some(url),
            api_key: Some("test-key".to_string()),
            ..codemason_config::BackendConfig::default()
        },
    );
    let agent = AgentInfo::new("general", "General");

    let cancel = Arc::new(AtomicBool::new(false));
    let result = processor
        .process_message(&session_id, "go", &agent, cancel)
        .await;
    clear_session_backend(&session_id);
    assert!(result.is_ok(), "the job's backend wins: {result:?}");
    assert_eq!(assistant_text(&processor, &session_id), "Hello world");
    handle.abort();
}

#[tokio::test]
async fn test_remote_turn_returns_the_persisted_assistant_reply() {
    // A sub-agent task or forked skill reads its result from the message
    // `process_message` returns, so a remote turn must hand back the mirrored
    // reply rather than a fresh empty message.
    let (url, handle) = start_mock_server(REMOTE_ALL_UPDATES.to_string()).await;
    let processor = make_processor(remote_config(&uid(), &url));
    let dir = crate::test_temp_dir().expect("tempdir");
    let session_id = new_session(&processor, dir.path());
    let agent = AgentInfo::new("general", "General");

    let reply = processor
        .process_message(
            &session_id,
            "say hello",
            &agent,
            Arc::new(AtomicBool::new(false)),
        )
        .await
        .expect("a healthy relay must succeed");

    assert_eq!(
        reply.text_content(),
        "Hello world",
        "the returned message carries the mirrored reply"
    );
    handle.abort();
}

#[tokio::test]
async fn test_acp_turn_returns_the_persisted_assistant_reply() {
    // Same contract as the remote turn: the caller gets the relayed text.
    let script = write_script("rad_reply_agent.py", ACP_MULTI_UPDATE_AGENT);
    let processor = make_processor(acp_config("rad-acp-reply", &script));
    let dir = crate::test_temp_dir().expect("tempdir");
    let session_id = new_session(&processor, dir.path());
    let agent = AgentInfo::new("rad-acp-reply", "Rad ACP");

    let reply = processor
        .process_message(&session_id, "hi", &agent, Arc::new(AtomicBool::new(false)))
        .await
        .expect("the ACP relay must succeed");

    assert_eq!(
        reply.text_content(),
        "Hello from ACP",
        "the returned message carries the relayed reply"
    );
    assert_eq!(
        processor.last_message_end_reason(&session_id),
        Some(FinishReason::Stop),
        "a relayed ACP turn records its terminal reason like the local loop"
    );
}

// ---------------------------------------------------------------------------
// Remote permission forwarding, attachment refusal and loop restrictions
// ---------------------------------------------------------------------------

#[derive(Clone)]
struct PermissionRelayMock {
    replies: Arc<std::sync::Mutex<Vec<(String, String, Value)>>>,
    reply_notify: Arc<tokio::sync::Notify>,
}

async fn mock_permission_reply(
    State(state): State<PermissionRelayMock>,
    axum::extract::Path((id, req_id)): axum::extract::Path<(String, String)>,
    Json(body): Json<Value>,
) -> Json<Value> {
    state
        .replies
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner)
        .push((id, req_id, body));
    state.reply_notify.notify_one();
    Json(json!({ "ok": true }))
}

async fn mock_permission_stream(State(state): State<PermissionRelayMock>) -> Response {
    let (tx, rx) = tokio::sync::mpsc::unbounded_channel::<Result<String, std::io::Error>>();
    tokio::spawn(async move {
        let _ = tx.send(Ok(
            "event: permission_requested\ndata: {\"request_id\":\"p1\",\"permission\":\"file:write\",\"description\":\"write a file\",\"options\":[\"allow\",\"deny\"]}\n\n"
                .to_string(),
        ));
        let _ = tokio::time::timeout(
            std::time::Duration::from_secs(10),
            state.reply_notify.notified(),
        )
        .await;
        let _ = tx.send(Ok(
            "event: text_delta\ndata: {\"text\":\"approved\"}\n\n".to_string()
        ));
        let _ = tx.send(Ok(
            "event: message_end\ndata: {\"message_id\":\"m1\",\"reason\":\"stop\"}\n\n".to_string(),
        ));
    });
    let stream = futures::stream::unfold(rx, |mut rx| async move {
        rx.recv().await.map(|item| (item, rx))
    });
    Response::builder()
        .header(header::CONTENT_TYPE, "text/event-stream")
        .body(axum::body::Body::from_stream(stream))
        .expect("sse response")
}

/// What the remote server is sent when a person answers its permission request with
/// `decision`: the session, the request and the body of each reply.
async fn forwarded_replies(
    decision: codemason_agent::permission::PermissionDecision,
) -> Vec<(String, String, Value)> {
    let state = PermissionRelayMock {
        replies: Arc::new(std::sync::Mutex::new(Vec::new())),
        reply_notify: Arc::new(tokio::sync::Notify::new()),
    };
    let app = Router::new()
        .route("/sessions", post(mock_create_session))
        .route("/sessions/{id}/messages", post(mock_permission_stream))
        .route(
            "/sessions/{id}/permission/{req_id}",
            post(mock_permission_reply),
        )
        .with_state(state.clone());
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0")
        .await
        .expect("bind mock server");
    let addr = listener.local_addr().expect("local addr");
    let handle = tokio::spawn(async move {
        let _ = axum::serve(listener, app).await;
    });
    let url = format!("http://{addr}");

    let processor = make_processor(remote_config(&uid(), &url));
    let dir = crate::test_temp_dir().expect("tempdir");
    let session_id = new_session(&processor, dir.path());
    let agent = AgentInfo::new("general", "General");

    let mut rx = processor.event_bus.subscribe();
    let answer_bus = processor.event_bus.clone();
    let responder = tokio::spawn(async move {
        let deadline = tokio::time::Instant::now() + std::time::Duration::from_secs(10);
        loop {
            match tokio::time::timeout_at(deadline, rx.recv()).await {
                Ok(Ok(Event::PermissionRequested {
                    session_id,
                    request_id,
                    permission,
                    ..
                })) if permission == "file:write" => {
                    answer_bus.publish(Event::PermissionReplied {
                        session_id,
                        request_id,
                        allowed: decision != codemason_agent::permission::PermissionDecision::Deny,
                        decision,
                    });
                    break;
                }
                Ok(Ok(_)) => continue,
                _ => break,
            }
        }
    });

    let outcome = processor
        .process_message(&session_id, "go", &agent, Arc::new(AtomicBool::new(false)))
        .await;
    responder.abort();
    assert!(outcome.is_ok(), "the turn should finish: {outcome:?}");

    handle.abort();
    state
        .replies
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner)
        .clone()
}

#[tokio::test]
async fn remote_permission_reply_is_forwarded_to_the_remote_server() {
    let replies = forwarded_replies(codemason_agent::permission::PermissionDecision::Once).await;
    assert_eq!(replies.len(), 1, "one permission reply must be forwarded");
    assert_eq!(replies[0].0, "remote-session-1");
    assert_eq!(replies[0].1, "p1");
    assert_eq!(replies[0].2["decision"], json!("allow"));
}

/// The remote server keeps the grant only if it is told that it is one for always.
#[tokio::test]
async fn remote_permission_reply_keeps_allow_always_and_deny() {
    use codemason_agent::permission::PermissionDecision;
    for (decision, sent) in [
        (PermissionDecision::Always, "always"),
        (PermissionDecision::Deny, "deny"),
    ] {
        let replies = forwarded_replies(decision).await;
        let sent_to_remote: Vec<_> = replies.iter().map(|it| &it.2["decision"]).collect();
        assert_eq!(sent_to_remote, [&json!(sent)]);
    }
}

#[tokio::test]
async fn remote_turn_refuses_a_message_with_an_image_attachment() {
    use codemason_agent::message::{ImageData, Message, MessagePart};

    let processor = make_processor(remote_config(&uid(), &dead_url()));
    let dir = crate::test_temp_dir().expect("tempdir");
    let session_id = new_session(&processor, dir.path());
    let agent = AgentInfo::new("general", "General");

    let mut message = Message::user_text(&session_id, "see attached");
    message.parts.push(MessagePart::Image(Box::new(ImageData {
        mime_type: "image/png".to_string(),
        path: PathBuf::from("/nonexistent/picture.png"),
    })));

    let mut rx = processor.event_bus.subscribe();
    let error = processor
        .process_user_message(
            &session_id,
            message,
            &agent,
            Arc::new(AtomicBool::new(false)),
        )
        .await
        .expect_err("a remote turn cannot relay an attachment");
    assert!(
        error.to_string().contains("relays text only"),
        "clear error naming the unsupported attachment: {error}"
    );
    let events = drain(&mut rx);
    assert!(events.iter().any(|e| matches!(
        e,
        Event::AgentError { error, .. } if error.contains("relays text only")
    )));
    assert!(events.iter().any(|e| matches!(
        e,
        Event::MessageEnd {
            reason: FinishReason::Stop,
            ..
        }
    )));
}

#[tokio::test]
async fn remote_turn_refuses_a_restricted_goal_loop() {
    let processor = make_processor(remote_config(&uid(), &dead_url()));
    let dir = crate::test_temp_dir().expect("tempdir");
    let session_id = new_session(&processor, dir.path());
    let agent = AgentInfo::new("general", "General");

    let mut spec = codemason_agent::session::loop_state::LoopSpec::new("general", "fix tests");
    spec.read_only = vec!["tests/**".to_string()];
    processor.start_loop(&session_id, spec).await;

    let mut rx = processor.event_bus.subscribe();
    let error = processor
        .process_message(&session_id, "go", &agent, Arc::new(AtomicBool::new(false)))
        .await
        .expect_err("a restricted loop must not be relayed with its restrictions dropped");
    assert!(
        error
            .to_string()
            .contains("cannot be enforced on the remote execution backend"),
        "error explains why the loop is refused: {error}"
    );
    assert!(
        !processor.loop_active(&session_id).await,
        "the local loop tracker must not be left armed after the refusal"
    );
    let events = drain(&mut rx);
    assert!(events.iter().any(|e| matches!(
        e,
        Event::LoopTerminated { status, .. } if status == "error"
    )));
    assert!(events.iter().any(|e| matches!(
        e,
        Event::AgentError { error, .. } if error.contains("cannot be enforced")
    )));
}

#[tokio::test]
async fn remote_turn_terminates_an_unrestricted_goal_loop() {
    let (url, handle) = start_mock_server(REMOTE_ALL_UPDATES.to_string()).await;
    let processor = make_processor(remote_config(&uid(), &url));
    let dir = crate::test_temp_dir().expect("tempdir");
    let session_id = new_session(&processor, dir.path());
    let agent = AgentInfo::new("general", "General");

    processor
        .start_loop(
            &session_id,
            codemason_agent::session::loop_state::LoopSpec::new("general", "finish the task"),
        )
        .await;
    let mut rx = processor.event_bus.subscribe();
    processor
        .process_message(&session_id, "go", &agent, Arc::new(AtomicBool::new(false)))
        .await
        .expect("an unrestricted loop turn is still relayed");
    assert!(
        !processor.loop_active(&session_id).await,
        "the local tracker is ended instead of left armed"
    );
    assert!(
        drain(&mut rx)
            .iter()
            .any(|e| matches!(e, Event::LoopTerminated { .. }))
    );
    handle.abort();
}

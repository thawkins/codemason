//! End-to-end mock-server suite for the OpenAI account provider (spec
//! `codexauth` T-013; FR-002, FR-003, FR-004, FR-008, FR-009, FR-010, FR-011,
//! FR-012, FR-013, FR-015, FR-017, FR-018, FR-021).
//!
//! Every test runs against loopback auth, model-list and Responses servers:
//! the App's provider selection and dialog, the agent loop's credential
//! resolution, the Codex Responses client and the encrypted credential sink
//! are exercised together with no network access to OpenAI. All published
//! events are checked in both SSE and debug form, and App logs/status/
//! transcript, for any credential or device-flow secret.

#![allow(unsafe_code)]
#![allow(clippy::await_holding_lock)]

use std::ffi::OsString;
use std::path::PathBuf;
use std::sync::atomic::AtomicBool;
use std::sync::{Arc, Mutex, MutexGuard};
use std::time::{Duration, SystemTime, UNIX_EPOCH};

use axum::Router;
use axum::body::Bytes;
use axum::extract::State;
use axum::http::{HeaderMap, StatusCode, header};
use axum::response::{IntoResponse, Response};
use axum::routing::{get, post};
use codemason_agent::agent::ModelRef;
use codemason_agent::event::Event;
use codemason_agent::provider::openai_account::{
    OPENAI_ACCOUNT_CLIENT_ID, OPENAI_ACCOUNT_DEVICE_REDIRECT_URI, OPENAI_ACCOUNT_OPENAI_BETA,
    OPENAI_ACCOUNT_ORIGINATOR, OPENAI_ACCOUNT_SCOPE, openai_account_fallback_models,
    set_auth_endpoint_override,
};
use codemason_app_core::app::{
    App, ConfiguredProvider, DeviceFlowKind, PROVIDER_LIST, ProviderSetupStep, ProviderSource,
};
use codemason_server::sse::{event_to_parts, redacted_event_debug};
use codemason_types::provider_auth::{
    ProviderAuthSink, provider_auth_sink, set_provider_auth_sink,
};
use serde_json::{Value, json};
use tokio::sync::broadcast;

use crate::term_events::{CrosstermAppExt, KeyCode, KeyEvent, KeyModifiers};

#[path = "slash_support/mod.rs"]
mod slash_support;
#[path = "support/mod.rs"]
mod support;

use slash_support::{app_with_session, enter_project};

const ACCESS_V1: &str = "eyJhbGciOiJSUzI1NiIsInR5cCI6IkpXVCJ9.eyJleHAiOjQxMDI0NDQ4MDB9.v1";
const ACCESS_V2: &str = "eyJhbGciOiJSUzI1NiIsInR5cCI6IkpXVCJ9.eyJleHAiOjQxMDI0NDQ4MDB9.v2";
const ID_TOKEN: &str = "eyJhbGciOiJSUzI1NiIsInR5cCI6IkpXVCJ9.eyJodHRwczovL2FwaS5vcGVuYWkuY29tL2F1dGgiOnsiY2hhdGdwdF9hY2NvdW50X2lkIjoiYWNjdC00MiJ9LCJzdWIiOiJ1c2VyLTEifQ.sig";
const REFRESH_V1: &str = "refresh-v1-secret";
const REFRESH_V2: &str = "refresh-v2-secret";
const USER_CODE: &str = "ABCD-1234";
const DEVICE_AUTH_ID: &str = "device-auth-secret";
const AUTH_CODE: &str = "auth-code-secret";
const CODE_VERIFIER: &str = "code-verifier-secret";
const EXPIRED_ACCESS: &str = "expired-access-secret";
const OLD_REFRESH: &str = "old-refresh-secret";
const STREAM_ANSWER: &str = "Hello from Codex.";

/// Every value that must never appear in a log line or an SSE payload.
const SECRETS: &[&str] = &[
    ACCESS_V1,
    ACCESS_V2,
    ID_TOKEN,
    REFRESH_V1,
    REFRESH_V2,
    USER_CODE,
    DEVICE_AUTH_ID,
    AUTH_CODE,
    CODE_VERIFIER,
    EXPIRED_ACCESS,
    OLD_REFRESH,
];

fn key(code: KeyCode) -> KeyEvent {
    KeyEvent::new(code, KeyModifiers::NONE)
}

fn now_unix() -> i64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|elapsed| i64::try_from(elapsed.as_secs()).unwrap_or(i64::MAX))
        .unwrap_or(0)
}

fn openai_account_index() -> usize {
    PROVIDER_LIST
        .iter()
        .position(|(pid, _)| *pid == "openai_account")
        .expect("openai_account is in PROVIDER_LIST")
}

/// Restores `CODEX_HOME` when the test ends, including on panic.
struct CodexHomeGuard(Option<OsString>);

impl CodexHomeGuard {
    fn capture() -> Self {
        Self(std::env::var_os("CODEX_HOME"))
    }
}

impl Drop for CodexHomeGuard {
    fn drop(&mut self) {
        match self.0.take() {
            // SAFETY: the test holds the crate-wide env lock for its whole body.
            Some(value) => unsafe { std::env::set_var("CODEX_HOME", value) },
            // SAFETY: the test holds the crate-wide env lock for its whole body.
            None => unsafe { std::env::remove_var("CODEX_HOME") },
        }
    }
}

/// Points the process-wide auth endpoints at the mock server, restoring the
/// production endpoints on drop.
struct AuthOverrideGuard;

impl AuthOverrideGuard {
    fn install(base: &str) -> Self {
        set_auth_endpoint_override(Some((
            format!("{base}/api/accounts/deviceauth/usercode"),
            format!("{base}/api/accounts/deviceauth/token"),
            format!("{base}/oauth/token"),
        )));
        Self
    }
}

impl Drop for AuthOverrideGuard {
    fn drop(&mut self) {
        set_auth_endpoint_override(None);
    }
}

/// Installs the App's encrypted storage as the process-wide credential sink so
/// a rotated refresh token is persisted, restoring the previous sink on drop.
struct SinkGuard(Option<Arc<dyn ProviderAuthSink>>);

impl SinkGuard {
    fn install(app: &App) -> Self {
        let previous = provider_auth_sink();
        let sink: Arc<dyn ProviderAuthSink> = app.storage.clone();
        set_provider_auth_sink(Some(sink));
        Self(previous)
    }
}

impl Drop for SinkGuard {
    fn drop(&mut self) {
        set_provider_auth_sink(self.0.take());
    }
}

/// A recorded request the mock server received.
#[derive(Clone, Debug)]
struct SeenRequest {
    method: String,
    path: String,
    headers: Vec<(String, String)>,
    body: String,
}

impl SeenRequest {
    fn header(&self, name: &str) -> Option<&str> {
        self.headers
            .iter()
            .find(|(header, _)| header == name)
            .map(|(_, value)| value.as_str())
    }
}

/// Shared state of the mock OpenAI auth/Codex server.
#[derive(Clone)]
struct MockCodex {
    inner: Arc<MockCodexInner>,
}

struct MockCodexInner {
    seen: Mutex<Vec<SeenRequest>>,
    expires_in: u64,
    models_fail: bool,
    unauthorized_first: bool,
}

impl MockCodex {
    fn new(expires_in: u64, models_fail: bool, unauthorized_first: bool) -> Self {
        Self {
            inner: Arc::new(MockCodexInner {
                seen: Mutex::new(Vec::new()),
                expires_in,
                models_fail,
                unauthorized_first,
            }),
        }
    }

    fn record(&self, method: &str, path: &str, headers: &HeaderMap, body: &[u8]) {
        let headers = headers
            .iter()
            .filter_map(|(name, value)| {
                value
                    .to_str()
                    .ok()
                    .map(|value| (name.as_str().to_ascii_lowercase(), value.to_string()))
            })
            .collect();
        self.inner
            .seen
            .lock()
            .expect("mock seen lock")
            .push(SeenRequest {
                method: method.to_string(),
                path: path.to_string(),
                headers,
                body: String::from_utf8_lossy(body).into_owned(),
            });
    }

    fn requests(&self, method: &str, path: &str) -> Vec<SeenRequest> {
        self.inner
            .seen
            .lock()
            .expect("mock seen lock")
            .iter()
            .filter(|request| request.method == method && request.path == path)
            .cloned()
            .collect()
    }

    fn paths(&self) -> Vec<String> {
        self.inner
            .seen
            .lock()
            .expect("mock seen lock")
            .iter()
            .map(|request| request.path.clone())
            .collect()
    }
}

fn form_field(body: &str, key: &str) -> Option<String> {
    body.split('&').find_map(|pair| {
        let (name, value) = pair.split_once('=')?;
        if name == key {
            Some(percent_decode(value))
        } else {
            None
        }
    })
}

fn percent_decode(value: &str) -> String {
    let bytes = value.as_bytes();
    let mut out = Vec::with_capacity(bytes.len());
    let mut i = 0;
    while i < bytes.len() {
        match bytes[i] {
            b'%' if i + 2 < bytes.len() => {
                let hex = std::str::from_utf8(&bytes[i + 1..i + 3])
                    .ok()
                    .and_then(|hex| u8::from_str_radix(hex, 16).ok());
                match hex {
                    Some(byte) => {
                        out.push(byte);
                        i += 3;
                    }
                    None => {
                        out.push(b'%');
                        i += 1;
                    }
                }
            }
            b'+' => {
                out.push(b' ');
                i += 1;
            }
            byte => {
                out.push(byte);
                i += 1;
            }
        }
    }
    String::from_utf8_lossy(&out).into_owned()
}

async fn handle_usercode(
    State(mock): State<MockCodex>,
    headers: HeaderMap,
    body: Bytes,
) -> Response {
    mock.record("POST", "/api/accounts/deviceauth/usercode", &headers, &body);
    let value: Value = serde_json::from_slice(&body).unwrap_or(Value::Null);
    if value["client_id"].as_str() != Some(OPENAI_ACCOUNT_CLIENT_ID) {
        return (StatusCode::BAD_REQUEST, "bad client id").into_response();
    }
    axum::Json(json!({
        "device_auth_id": DEVICE_AUTH_ID,
        "user_code": USER_CODE,
        "interval": 5,
        "expires_in": mock.inner.expires_in
    }))
    .into_response()
}

async fn handle_poll(State(mock): State<MockCodex>, headers: HeaderMap, body: Bytes) -> Response {
    mock.record("POST", "/api/accounts/deviceauth/token", &headers, &body);
    axum::Json(json!({
        "authorization_code": AUTH_CODE,
        "code_verifier": CODE_VERIFIER
    }))
    .into_response()
}

async fn handle_token(State(mock): State<MockCodex>, headers: HeaderMap, body: Bytes) -> Response {
    mock.record("POST", "/oauth/token", &headers, &body);
    let body_text = String::from_utf8_lossy(&body);
    let grant = form_field(&body_text, "grant_type").unwrap_or_default();
    match grant.as_str() {
        "authorization_code" => {
            let code = form_field(&body_text, "code").unwrap_or_default();
            let verifier = form_field(&body_text, "code_verifier").unwrap_or_default();
            let redirect = form_field(&body_text, "redirect_uri").unwrap_or_default();
            let client = form_field(&body_text, "client_id").unwrap_or_default();
            if code != AUTH_CODE
                || verifier != CODE_VERIFIER
                || redirect != OPENAI_ACCOUNT_DEVICE_REDIRECT_URI
                || client != OPENAI_ACCOUNT_CLIENT_ID
            {
                return (
                    StatusCode::BAD_REQUEST,
                    "unexpected authorization-code exchange",
                )
                    .into_response();
            }
            axum::Json(json!({
                "access_token": ACCESS_V1,
                "refresh_token": REFRESH_V1,
                "id_token": ID_TOKEN,
                "expires_in": 3600
            }))
            .into_response()
        }
        "refresh_token" => {
            let refresh = form_field(&body_text, "refresh_token").unwrap_or_default();
            let client = form_field(&body_text, "client_id").unwrap_or_default();
            if client != OPENAI_ACCOUNT_CLIENT_ID
                || (refresh != REFRESH_V1 && refresh != OLD_REFRESH)
            {
                return (StatusCode::BAD_REQUEST, "unexpected refresh grant").into_response();
            }
            axum::Json(json!({
                "access_token": ACCESS_V2,
                "refresh_token": REFRESH_V2,
                "id_token": ID_TOKEN,
                "expires_in": 3600
            }))
            .into_response()
        }
        _ => (StatusCode::BAD_REQUEST, "unsupported grant").into_response(),
    }
}

async fn handle_models(State(mock): State<MockCodex>, headers: HeaderMap) -> Response {
    mock.record("GET", "/backend-api/codex/models", &headers, &[]);
    if mock.inner.models_fail {
        return (
            StatusCode::INTERNAL_SERVER_ERROR,
            axum::Json(json!({"error": "models unavailable"})),
        )
            .into_response();
    }
    axum::Json(json!({
        "models": [{
            "slug": "gpt-5.1-codex",
            "display_name": "GPT-5.1 Codex",
            "supported_in_api": true,
            "visibility": "list",
            "priority": 0,
            "context_window": 272_000,
            "supported_reasoning_levels": ["low", "medium", "high"]
        }]
    }))
    .into_response()
}

fn sse_body(frames: &[Value]) -> String {
    let mut out = String::new();
    for frame in frames {
        out.push_str("data: ");
        out.push_str(&frame.to_string());
        out.push_str("\n\n");
    }
    out
}

async fn handle_responses(
    State(mock): State<MockCodex>,
    headers: HeaderMap,
    body: Bytes,
) -> Response {
    mock.record("POST", "/backend-api/codex/responses", &headers, &body);
    let auth = headers
        .get(header::AUTHORIZATION)
        .and_then(|value| value.to_str().ok())
        .unwrap_or_default();
    if mock.inner.unauthorized_first && auth == format!("Bearer {ACCESS_V1}") {
        return (
            StatusCode::UNAUTHORIZED,
            axum::Json(json!({"error": "unauthorized"})),
        )
            .into_response();
    }
    let body = sse_body(&[
        json!({"type": "response.created"}),
        json!({"type": "response.output_text.delta", "delta": STREAM_ANSWER}),
        json!({
            "type": "response.completed",
            "response": {"usage": {"input_tokens": 11, "output_tokens": 7}}
        }),
    ]);
    ([(header::CONTENT_TYPE, "text/event-stream")], body).into_response()
}

async fn spawn_mock(
    expires_in: u64,
    models_fail: bool,
    unauthorized_first: bool,
) -> (String, MockCodex) {
    let mock = MockCodex::new(expires_in, models_fail, unauthorized_first);
    let router = Router::new()
        .route("/api/accounts/deviceauth/usercode", post(handle_usercode))
        .route("/api/accounts/deviceauth/token", post(handle_poll))
        .route("/oauth/token", post(handle_token))
        .route("/backend-api/codex/models", get(handle_models))
        .route("/backend-api/codex/responses", post(handle_responses))
        .with_state(mock.clone());
    let listener = tokio::net::TcpListener::bind(("127.0.0.1", 0))
        .await
        .expect("bind mock OpenAI server");
    let addr = listener.local_addr().expect("mock address");
    tokio::spawn(async move {
        let _ = axum::serve(listener, router).await; // INTENTIONAL: test server lifetime
    });
    (format!("http://{addr}"), mock)
}

/// An isolated App with an empty `$CODEX_HOME` and a real session row in the
/// temp project directory.
fn isolated() -> (
    MutexGuard<'static, ()>,
    slash_support::EnvGuard,
    tempfile::TempDir,
    CodexHomeGuard,
    PathBuf,
    App,
) {
    let (guard, env, temp) = enter_project(r#"{ "defaultAgent": "general" }"#);
    let codex_guard = CodexHomeGuard::capture();
    let codex_home = temp.path().join(".codex");
    std::fs::create_dir_all(&codex_home).expect("create CODEX_HOME");
    // SAFETY: the test holds the crate-wide env lock for its whole body.
    unsafe { std::env::set_var("CODEX_HOME", &codex_home) };
    let mut app = app_with_session();
    let session = app
        .session_processor
        .session_manager
        .create_session(temp.path().to_path_buf())
        .expect("create turn session");
    app.session.session_id = Some(session.id);
    app.cwd_path = temp.path().to_path_buf();
    (guard, env, temp, codex_guard, codex_home, app)
}

fn credential_json(access: &str, refresh: &str, expires_at: i64) -> String {
    json!({
        "access_token": access,
        "refresh_token": refresh,
        "id_token": ID_TOKEN,
        "account_id": "acct-42",
        "expires_at": expires_at
    })
    .to_string()
}

fn write_codex_auth(codex_home: &std::path::Path) -> PathBuf {
    std::fs::create_dir_all(codex_home).expect("create CODEX_HOME");
    let path = codex_home.join("auth.json");
    let document = json!({
        "auth_mode": "chatgpt",
        "tokens": {
            "access_token": ACCESS_V1,
            "refresh_token": REFRESH_V1,
            "id_token": ID_TOKEN,
            "account_id": "acct-42"
        }
    });
    std::fs::write(
        &path,
        serde_json::to_vec(&document).expect("serialize auth.json"),
    )
    .expect("write auth.json");
    path
}

fn assert_no_secret(kind: &str, context: &str, text: &str, secrets: &[&str]) {
    for secret in secrets {
        assert!(
            !text.contains(secret),
            "{kind} {context} leaked a secret ({secret}): {text}"
        );
    }
}

type RenderedEvent = (&'static str, String, String);

/// Wait for an event matching `predicate`, checking every event's SSE payload
/// and redacted debug rendering for secrets before handing it to the App.
async fn pump_until<F>(
    app: &mut App,
    rx: &mut broadcast::Receiver<Event>,
    timeout: Duration,
    label: &str,
    secrets: &[&str],
    rendered: &mut Vec<RenderedEvent>,
    mut predicate: F,
) where
    F: FnMut(&Event) -> bool,
{
    let deadline = tokio::time::Instant::now() + timeout;
    loop {
        let remaining = deadline.saturating_duration_since(tokio::time::Instant::now());
        let event = tokio::time::timeout(remaining, rx.recv())
            .await
            .unwrap_or_else(|_| panic!("timed out waiting for {label}"))
            .expect("event bus open");
        let (name, data) = event_to_parts(&event);
        let debug = redacted_event_debug(&event);
        assert_no_secret("SSE", &name, &data, secrets);
        assert_no_secret("debug", &name, &debug, secrets);
        rendered.push((name, data, debug));
        let matched = predicate(&event);
        app.handle_event(event).await;
        if matched {
            return;
        }
    }
}

fn assert_app_clean(app: &App, rendered: &[RenderedEvent], secrets: &[&str]) {
    for (name, data, debug) in rendered {
        assert_no_secret("SSE", name, data, secrets);
        assert_no_secret("debug", name, debug, secrets);
    }
    for entry in &app.log_entries {
        assert_no_secret("log", "entry", &entry.message, secrets);
    }
    assert_no_secret("status", "status", &app.status, secrets);
    for message in &app.session.messages {
        assert_no_secret("transcript", "message", &message.text_content(), secrets);
    }
}

async fn select_openai_account(app: &mut App) {
    app.provider_setup = Some(ProviderSetupStep::SelectProvider {
        selected: openai_account_index(),
        force_key_entry: true,
    });
    app.handle_key_event(key(KeyCode::Enter)).await;
}

async fn choose_visible_model_and_close(app: &mut App) {
    app.handle_key_event(key(KeyCode::Enter)).await;
    if matches!(
        app.provider_setup,
        Some(ProviderSetupStep::SelectThinkingLevel { .. })
    ) {
        app.handle_key_event(key(KeyCode::Enter)).await;
    }
    assert!(
        matches!(app.provider_setup, Some(ProviderSetupStep::Done { .. })),
        "model selection should reach Done, got {:?}",
        app.provider_setup
    );
    app.handle_key_event(key(KeyCode::Esc)).await;
    assert_eq!(
        app.session.selected_model.as_deref(),
        Some("openai_account/gpt-5.1-codex")
    );
}

async fn run_turn(app: &App, prompt: &str, secrets: &[&str]) -> (String, Vec<RenderedEvent>) {
    let mut agent = app.session.agent_info.clone();
    agent.model = Some(ModelRef {
        provider_id: "openai_account".to_string(),
        model_id: "gpt-5.1-codex".to_string(),
    });
    let session_id = app.session.session_id.clone().expect("session id");
    let mut rx = app.event_bus.subscribe();
    let reply = app
        .session_processor
        .process_message(
            &session_id,
            prompt,
            &agent,
            Arc::new(AtomicBool::new(false)),
        )
        .await
        .expect("turn completes");
    let mut rendered = Vec::new();
    let mut saw_delta = false;
    while let Ok(event) = rx.try_recv() {
        let (name, data) = event_to_parts(&event);
        let debug = redacted_event_debug(&event);
        assert_no_secret("SSE", &name, &data, secrets);
        assert_no_secret("debug", &name, &debug, secrets);
        if let Event::TextDelta { text, .. } = &event
            && text.contains(STREAM_ANSWER)
        {
            saw_delta = true;
        }
        rendered.push((name, data, debug));
    }
    assert!(
        saw_delta,
        "the first streamed answer TextDelta was not published: {rendered:?}"
    );
    (reply.text_content(), rendered)
}

fn assert_models_request(request: &SeenRequest, token: &str) {
    let expected = format!("Bearer {token}");
    assert_eq!(request.header("authorization"), Some(expected.as_str()));
    assert_eq!(request.header("chatgpt-account-id"), Some("acct-42"));
    assert_eq!(
        request.header("openai-beta"),
        Some(OPENAI_ACCOUNT_OPENAI_BETA)
    );
    assert_eq!(
        request.header("originator"),
        Some(OPENAI_ACCOUNT_ORIGINATOR)
    );
}

fn assert_responses_request(request: &SeenRequest, token: &str) {
    let expected = format!("Bearer {token}");
    assert_eq!(request.header("authorization"), Some(expected.as_str()));
    assert_eq!(request.header("chatgpt-account-id"), Some("acct-42"));
    assert_eq!(
        request.header("openai-beta"),
        Some(OPENAI_ACCOUNT_OPENAI_BETA)
    );
    assert_eq!(
        request.header("originator"),
        Some(OPENAI_ACCOUNT_ORIGINATOR)
    );
    let body: Value = serde_json::from_str(&request.body).expect("responses request body JSON");
    assert_eq!(body["store"], false);
    assert_eq!(body["stream"], true);
    assert_eq!(
        body["include"],
        json!(["reasoning.encrypted_content"]),
        "FR-008: reasoning encrypted content must be requested"
    );
    assert_eq!(body["model"], "gpt-5.1-codex");
    assert!(
        request.body.contains("Say hello."),
        "the prompt reaches the model: {}",
        request.body
    );
}

#[tokio::test]
async fn test_device_flow_to_first_streamed_answer_and_no_secret_leaks() {
    let (base, mock) = spawn_mock(900, false, false).await;
    let (_guard, _env, _temp, _codex, _codex_home, mut app) = isolated();
    let _auth = AuthOverrideGuard::install(&base);
    let _sink = SinkGuard::install(&app);
    // The callback flow is out of scope: hold the documented callback port as
    // a sentinel so a flow that tried to bind it would fail instead of passing.
    let callback_sentinel = std::net::TcpListener::bind(("127.0.0.1", 1455)).ok();

    app.storage
        .set_setting(
            "openai_account_api_base",
            &format!("{base}/backend-api/codex"),
        )
        .expect("seed base URL");
    let mut rendered = Vec::new();
    let mut rx = app.event_bus.subscribe();

    select_openai_account(&mut app).await;
    pump_until(
        &mut app,
        &mut rx,
        Duration::from_secs(5),
        "device-flow start dialog",
        SECRETS,
        &mut rendered,
        |event| {
            matches!(
                event,
                Event::OpenAiDeviceFlowStartResult { error: None, .. }
            )
        },
    )
    .await;
    match app.provider_setup.as_ref().expect("device flow dialog") {
        ProviderSetupStep::DeviceFlowPending {
            flow,
            user_code,
            error,
            ..
        } => {
            assert_eq!(*flow, DeviceFlowKind::OpenAiAccount);
            assert_eq!(user_code, USER_CODE);
            assert_eq!(*error, None);
        }
        other => panic!("expected DeviceFlowPending, got {other:?}"),
    }

    pump_until(
        &mut app,
        &mut rx,
        Duration::from_secs(20),
        "device-flow completion",
        SECRETS,
        &mut rendered,
        |event| matches!(event, Event::OpenAiDeviceFlowComplete { .. }),
    )
    .await;
    pump_until(
        &mut app,
        &mut rx,
        Duration::from_secs(10),
        "model discovery finished",
        SECRETS,
        &mut rendered,
        |event| matches!(event, Event::ProviderLoadingFinished { .. }),
    )
    .await;
    assert!(
        matches!(
            app.provider_setup,
            Some(ProviderSetupStep::SelectModel { ref provider_id, .. })
                if provider_id == "openai_account"
        ),
        "model picker opens after discovery: {:?}",
        app.provider_setup
    );
    let stored: Value = serde_json::from_str(
        &app.storage
            .get_provider_auth("openai_account")
            .expect("read credential")
            .expect("credential stored"),
    )
    .expect("credential JSON");
    assert_eq!(stored["account_id"], "acct-42");
    assert_eq!(stored["access_token"], ACCESS_V1);
    assert_eq!(stored["refresh_token"], REFRESH_V1);
    assert_eq!(
        app.storage
            .get_setting("provider_openai_account_disabled")
            .expect("read disabled flag"),
        None
    );

    choose_visible_model_and_close(&mut app).await;
    let (answer, turn_rendered) = run_turn(&app, "Say hello.", SECRETS).await;
    assert!(
        answer.contains(STREAM_ANSWER),
        "the first streamed answer reaches the transcript: {answer}"
    );
    rendered.extend(turn_rendered);
    assert_app_clean(&app, &rendered, SECRETS);

    let usercode = mock.requests("POST", "/api/accounts/deviceauth/usercode");
    assert_eq!(usercode.len(), 1, "one device-authorization start");
    let usercode_body: Value =
        serde_json::from_str(&usercode[0].body).expect("usercode request JSON");
    assert_eq!(
        usercode_body["client_id"], OPENAI_ACCOUNT_CLIENT_ID,
        "FR-002: public client id"
    );
    assert_eq!(
        usercode_body["scope"], OPENAI_ACCOUNT_SCOPE,
        "FR-002/FR-009: request offline_access and openid scopes"
    );
    let poll = mock.requests("POST", "/api/accounts/deviceauth/token");
    assert_eq!(poll.len(), 1, "one poll returning the approval");
    let poll_body: Value = serde_json::from_str(&poll[0].body).expect("poll request JSON");
    assert_eq!(poll_body["device_auth_id"], DEVICE_AUTH_ID);
    assert_eq!(poll_body["user_code"], USER_CODE);
    let token = mock.requests("POST", "/oauth/token");
    assert_eq!(token.len(), 1, "one authorization-code exchange");
    assert_eq!(
        form_field(&token[0].body, "grant_type").as_deref(),
        Some("authorization_code")
    );
    assert_eq!(
        form_field(&token[0].body, "code").as_deref(),
        Some(AUTH_CODE)
    );
    assert_eq!(
        form_field(&token[0].body, "code_verifier").as_deref(),
        Some(CODE_VERIFIER)
    );
    assert_eq!(
        form_field(&token[0].body, "redirect_uri").as_deref(),
        Some(OPENAI_ACCOUNT_DEVICE_REDIRECT_URI)
    );
    assert_eq!(
        form_field(&token[0].body, "client_id").as_deref(),
        Some(OPENAI_ACCOUNT_CLIENT_ID)
    );
    let models = mock.requests("GET", "/backend-api/codex/models");
    assert_eq!(models.len(), 1, "one model-list request");
    assert_models_request(&models[0], ACCESS_V1);
    let responses = mock.requests("POST", "/backend-api/codex/responses");
    assert_eq!(responses.len(), 1, "one streamed inference request");
    assert_responses_request(&responses[0], ACCESS_V1);

    // Device authorization opens no callback listener and makes no local
    // callback request (FR-002, NFR-002).
    assert!(
        mock.paths().iter().all(|path| !path.contains("callback")),
        "the device-authorization flow must not call a local callback: {:?}",
        mock.paths()
    );
    if let Some(sentinel) = callback_sentinel {
        assert_eq!(
            sentinel.local_addr().expect("sentinel address").port(),
            1455,
            "the callback-port sentinel stayed bound; the flow never needed it"
        );
    }
}

#[tokio::test]
async fn test_expiring_credential_refreshes_before_discovery_and_persists() {
    let (base, mock) = spawn_mock(900, false, false).await;
    let (_guard, _env, _temp, _codex, _codex_home, mut app) = isolated();
    let _auth = AuthOverrideGuard::install(&base);
    let _sink = SinkGuard::install(&app);

    app.storage
        .set_provider_auth(
            "openai_account",
            &credential_json(EXPIRED_ACCESS, OLD_REFRESH, now_unix() + 30),
        )
        .expect("seed expiring credential");
    app.storage
        .set_setting(
            "openai_account_api_base",
            &format!("{base}/backend-api/codex"),
        )
        .expect("seed base URL");
    let mut rendered = Vec::new();
    let mut rx = app.event_bus.subscribe();

    select_openai_account(&mut app).await;
    pump_until(
        &mut app,
        &mut rx,
        Duration::from_secs(10),
        "model discovery after refresh",
        SECRETS,
        &mut rendered,
        |event| matches!(event, Event::ProviderLoadingFinished { .. }),
    )
    .await;
    assert!(matches!(
        app.provider_setup,
        Some(ProviderSetupStep::SelectModel { ref provider_id, .. })
            if provider_id == "openai_account"
    ));

    let token = mock.requests("POST", "/oauth/token");
    assert_eq!(token.len(), 1, "one proactive refresh before discovery");
    assert_eq!(
        form_field(&token[0].body, "grant_type").as_deref(),
        Some("refresh_token")
    );
    assert_eq!(
        form_field(&token[0].body, "refresh_token").as_deref(),
        Some(OLD_REFRESH)
    );
    assert_eq!(
        form_field(&token[0].body, "client_id").as_deref(),
        Some(OPENAI_ACCOUNT_CLIENT_ID)
    );
    let models = mock.requests("GET", "/backend-api/codex/models");
    assert_eq!(models.len(), 1);
    assert_models_request(&models[0], ACCESS_V2);
    assert_app_clean(&app, &rendered, SECRETS);

    let stored: Value = serde_json::from_str(
        &app.storage
            .get_provider_auth("openai_account")
            .expect("read credential")
            .expect("credential still stored"),
    )
    .expect("credential JSON");
    assert_eq!(
        stored["access_token"], ACCESS_V2,
        "FR-009: refreshed access token is persisted"
    );
    assert_eq!(
        stored["refresh_token"], REFRESH_V2,
        "FR-009: rotated refresh token is persisted"
    );
    assert_eq!(
        mock.requests("POST", "/api/accounts/deviceauth/usercode")
            .len(),
        0,
        "a stored credential does not start another device flow"
    );
}

#[tokio::test]
async fn test_401_refreshes_once_persists_and_retries_to_streamed_answer() {
    let (base, mock) = spawn_mock(900, false, true).await;
    let (_guard, _env, _temp, _codex, _codex_home, app) = isolated();
    let _auth = AuthOverrideGuard::install(&base);
    let _sink = SinkGuard::install(&app);

    app.storage
        .set_provider_auth(
            "openai_account",
            &credential_json(ACCESS_V1, REFRESH_V1, now_unix() + 3600),
        )
        .expect("seed credential");
    app.storage
        .set_setting(
            "openai_account_api_base",
            &format!("{base}/backend-api/codex"),
        )
        .expect("seed base URL");

    let (answer, rendered) = run_turn(&app, "Say hello.", SECRETS).await;
    assert!(
        answer.contains(STREAM_ANSWER),
        "the retried request streams the answer: {answer}"
    );
    assert_app_clean(&app, &rendered, SECRETS);

    let responses = mock.requests("POST", "/backend-api/codex/responses");
    assert_eq!(
        responses.len(),
        2,
        "FR-010: one 401 attempt and exactly one retry"
    );
    assert_responses_request(&responses[0], ACCESS_V1);
    assert_responses_request(&responses[1], ACCESS_V2);
    let token = mock.requests("POST", "/oauth/token");
    assert_eq!(token.len(), 1, "one refresh on the 401");
    assert_eq!(
        form_field(&token[0].body, "grant_type").as_deref(),
        Some("refresh_token")
    );
    assert_eq!(
        form_field(&token[0].body, "refresh_token").as_deref(),
        Some(REFRESH_V1)
    );

    let stored: Value = serde_json::from_str(
        &app.storage
            .get_provider_auth("openai_account")
            .expect("read credential")
            .expect("credential still stored"),
    )
    .expect("credential JSON");
    assert_eq!(stored["access_token"], ACCESS_V2);
    assert_eq!(
        stored["refresh_token"], REFRESH_V2,
        "FR-010: the rotated refresh token is persisted through the sink"
    );
    assert_eq!(
        mock.requests("POST", "/api/accounts/deviceauth/usercode")
            .len(),
        0
    );
}

#[tokio::test]
async fn test_discovery_failure_falls_back_to_builtin_catalog() {
    let (base, mock) = spawn_mock(900, true, false).await;
    let (_guard, _env, _temp, _codex, _codex_home, mut app) = isolated();
    let _auth = AuthOverrideGuard::install(&base);
    let _sink = SinkGuard::install(&app);

    app.storage
        .set_provider_auth(
            "openai_account",
            &credential_json(ACCESS_V1, REFRESH_V1, now_unix() + 3600),
        )
        .expect("seed credential");
    app.storage
        .set_setting(
            "openai_account_api_base",
            &format!("{base}/backend-api/codex"),
        )
        .expect("seed base URL");
    let mut rendered = Vec::new();
    let mut rx = app.event_bus.subscribe();

    select_openai_account(&mut app).await;
    pump_until(
        &mut app,
        &mut rx,
        Duration::from_secs(10),
        "fallback discovery finished",
        SECRETS,
        &mut rendered,
        |event| matches!(event, Event::ProviderLoadingFinished { .. }),
    )
    .await;
    let fallback_id = openai_account_fallback_models()
        .first()
        .expect("built-in fallback catalog is non-empty")
        .id
        .clone();
    match app.provider_setup.as_ref().expect("model picker") {
        ProviderSetupStep::SelectModel {
            provider_id,
            models,
            ..
        } => {
            assert_eq!(provider_id, "openai_account");
            assert!(
                models.iter().any(|model| model.id == fallback_id),
                "FR-015: a failed model list offers the built-in catalog ({fallback_id}): {models:?}"
            );
        }
        other => panic!("expected SelectModel, got {other:?}"),
    }
    let models = mock.requests("GET", "/backend-api/codex/models");
    assert_eq!(models.len(), 1);
    assert_models_request(&models[0], ACCESS_V1);
    assert_app_clean(&app, &rendered, SECRETS);
}

#[tokio::test]
async fn test_device_flow_cancel_cancels_poll_and_closes_without_credential() {
    let (base, mock) = spawn_mock(900, false, false).await;
    let (_guard, _env, _temp, _codex, _codex_home, mut app) = isolated();
    let _auth = AuthOverrideGuard::install(&base);
    let _sink = SinkGuard::install(&app);
    app.storage
        .set_setting(
            "openai_account_api_base",
            &format!("{base}/backend-api/codex"),
        )
        .expect("seed base URL");
    let mut rendered = Vec::new();
    let mut rx = app.event_bus.subscribe();

    select_openai_account(&mut app).await;
    pump_until(
        &mut app,
        &mut rx,
        Duration::from_secs(5),
        "device-flow start dialog",
        SECRETS,
        &mut rendered,
        |event| {
            matches!(
                event,
                Event::OpenAiDeviceFlowStartResult { error: None, .. }
            )
        },
    )
    .await;
    assert!(matches!(
        app.provider_setup,
        Some(ProviderSetupStep::DeviceFlowPending {
            flow: DeviceFlowKind::OpenAiAccount,
            ..
        })
    ));
    app.handle_key_event(key(KeyCode::Esc)).await;
    assert!(app.provider_setup.is_none());
    assert!(
        app.openai_account_device_flow
            .as_ref()
            .is_some_and(|cancel| cancel.is_cancelled()),
        "FR-003/FR-011: Esc cancels the background poll"
    );

    pump_until(
        &mut app,
        &mut rx,
        Duration::from_secs(5),
        "cancelled flow completion",
        SECRETS,
        &mut rendered,
        |event| matches!(event, Event::OpenAiDeviceFlowComplete { .. }),
    )
    .await;
    assert!(app.provider_setup.is_none(), "no error dialog after cancel");
    assert!(
        app.storage
            .get_provider_auth("openai_account")
            .expect("read credential")
            .is_none()
    );
    assert_eq!(
        mock.requests("POST", "/api/accounts/deviceauth/token")
            .len(),
        0,
        "the cancelled flow never polls the token endpoint"
    );
    assert_app_clean(&app, &rendered, SECRETS);
}

#[tokio::test]
async fn test_device_flow_expiry_shows_error_and_stores_no_credential() {
    let (base, mock) = spawn_mock(1, false, false).await;
    let (_guard, _env, _temp, _codex, _codex_home, mut app) = isolated();
    let _auth = AuthOverrideGuard::install(&base);
    let _sink = SinkGuard::install(&app);
    app.storage
        .set_setting(
            "openai_account_api_base",
            &format!("{base}/backend-api/codex"),
        )
        .expect("seed base URL");
    let mut rendered = Vec::new();
    let mut rx = app.event_bus.subscribe();

    select_openai_account(&mut app).await;
    pump_until(
        &mut app,
        &mut rx,
        Duration::from_secs(5),
        "device-flow start dialog",
        SECRETS,
        &mut rendered,
        |event| {
            matches!(
                event,
                Event::OpenAiDeviceFlowStartResult { error: None, .. }
            )
        },
    )
    .await;
    pump_until(
        &mut app,
        &mut rx,
        Duration::from_secs(20),
        "device-flow expiry",
        SECRETS,
        &mut rendered,
        |event| matches!(event, Event::OpenAiDeviceFlowComplete { .. }),
    )
    .await;

    match app.provider_setup.as_ref().expect("expiry error dialog") {
        ProviderSetupStep::DeviceFlowPending {
            flow,
            user_code,
            verification_uri,
            error,
        } => {
            assert_eq!(*flow, DeviceFlowKind::OpenAiAccount);
            assert_eq!(user_code, "");
            assert_eq!(verification_uri, "");
            assert!(
                error
                    .as_deref()
                    .is_some_and(|message| message.contains("expired")),
                "FR-011: expiry is shown in the setup dialog: {error:?}"
            );
        }
        other => panic!("expected DeviceFlowPending error, got {other:?}"),
    }
    assert!(
        app.storage
            .get_provider_auth("openai_account")
            .expect("read credential")
            .is_none(),
        "FR-011: an expired flow stores no credential"
    );
    assert_eq!(
        mock.requests("POST", "/api/accounts/deviceauth/token")
            .len(),
        0,
        "the lifetime elapsed before the first poll"
    );
    assert_app_clean(&app, &rendered, SECRETS);
}

#[tokio::test]
async fn test_reset_removes_credential_and_next_selection_starts_fresh_device_flow() {
    let (base, mock) = spawn_mock(900, false, false).await;
    let (_guard, _env, _temp, _codex, _codex_home, mut app) = isolated();
    let _auth = AuthOverrideGuard::install(&base);
    let _sink = SinkGuard::install(&app);

    app.storage
        .set_provider_auth(
            "openai_account",
            &credential_json(ACCESS_V1, REFRESH_V1, now_unix() + 3600),
        )
        .expect("seed credential");
    app.storage
        .set_setting(
            "openai_account_api_base",
            &format!("{base}/backend-api/codex"),
        )
        .expect("seed base URL");
    app.storage
        .set_setting("selected_model", "openai_account/gpt-5.1-codex")
        .expect("seed selected model");
    app.configured_provider = Some(ConfiguredProvider {
        id: "openai_account".to_string(),
        name: "OpenAI Account (ChatGPT)".to_string(),
        source: ProviderSource::Database,
    });
    app.session.selected_model = Some("openai_account/gpt-5.1-codex".to_string());
    app.provider_setup = Some(ProviderSetupStep::ResetProvider {
        selected: openai_account_index(),
    });

    app.handle_key_event(key(KeyCode::Enter)).await;
    assert_eq!(
        app.storage
            .get_provider_auth("openai_account")
            .expect("read credential"),
        None,
        "FR-017: reset removes the stored credential"
    );
    assert_eq!(
        app.storage
            .get_setting("provider_openai_account_disabled")
            .expect("read disabled flag")
            .as_deref(),
        Some("true"),
        "FR-017: reset marks the provider disabled"
    );
    assert_eq!(
        app.storage
            .get_setting("openai_account_api_base")
            .expect("read base URL"),
        None
    );
    assert!(app.configured_provider.is_none());
    assert!(app.session.selected_model.is_none());
    assert!(
        !App::get_configured_providers(&app.storage)
            .iter()
            .any(|provider| provider.id == "openai_account")
    );

    // Selecting it again with no credential and no Codex CLI file starts a
    // fresh device-authorization flow.
    let mut rendered = Vec::new();
    let mut rx = app.event_bus.subscribe();
    select_openai_account(&mut app).await;
    pump_until(
        &mut app,
        &mut rx,
        Duration::from_secs(5),
        "fresh device-flow start",
        SECRETS,
        &mut rendered,
        |event| {
            matches!(
                event,
                Event::OpenAiDeviceFlowStartResult { error: None, .. }
            )
        },
    )
    .await;
    assert!(matches!(
        app.provider_setup,
        Some(ProviderSetupStep::DeviceFlowPending {
            flow: DeviceFlowKind::OpenAiAccount,
            ..
        })
    ));
    assert_eq!(
        mock.requests("POST", "/api/accounts/deviceauth/usercode")
            .len(),
        1,
        "a fresh device authorization was requested"
    );
    app.handle_key_event(key(KeyCode::Esc)).await;
    pump_until(
        &mut app,
        &mut rx,
        Duration::from_secs(5),
        "fresh flow cancel completion",
        SECRETS,
        &mut rendered,
        |event| matches!(event, Event::OpenAiDeviceFlowComplete { .. }),
    )
    .await;
    assert!(app.provider_setup.is_none());
    assert_app_clean(&app, &rendered, SECRETS);
}

#[tokio::test]
async fn test_codex_import_to_first_streamed_answer_without_modifying_file() {
    let (base, mock) = spawn_mock(900, false, false).await;
    let (_guard, _env, _temp, _codex, codex_home, mut app) = isolated();
    let _auth = AuthOverrideGuard::install(&base);
    let _sink = SinkGuard::install(&app);

    let codex_path = write_codex_auth(&codex_home);
    let bytes_before = std::fs::read(&codex_path).expect("read Codex auth file");
    app.storage
        .set_setting(
            "openai_account_api_base",
            &format!("{base}/backend-api/codex"),
        )
        .expect("seed base URL");
    let mut rendered = Vec::new();
    let mut rx = app.event_bus.subscribe();

    select_openai_account(&mut app).await;
    match app.provider_setup.as_ref().expect("Codex import offer") {
        ProviderSetupStep::OfferCodexImport { path, error } => {
            assert_eq!(path, &codex_path.display().to_string());
            assert_eq!(*error, None);
        }
        other => panic!("expected OfferCodexImport, got {other:?}"),
    }
    app.handle_key_event(key(KeyCode::Enter)).await;
    pump_until(
        &mut app,
        &mut rx,
        Duration::from_secs(10),
        "imported model discovery",
        SECRETS,
        &mut rendered,
        |event| matches!(event, Event::ProviderLoadingFinished { .. }),
    )
    .await;
    assert!(matches!(
        app.provider_setup,
        Some(ProviderSetupStep::SelectModel { ref provider_id, .. })
            if provider_id == "openai_account"
    ));
    choose_visible_model_and_close(&mut app).await;
    let (answer, turn_rendered) = run_turn(&app, "Say hello.", SECRETS).await;
    assert!(
        answer.contains(STREAM_ANSWER),
        "the imported credential answers the turn: {answer}"
    );
    rendered.extend(turn_rendered);
    assert_app_clean(&app, &rendered, SECRETS);

    assert_eq!(
        std::fs::read(&codex_path).expect("read Codex auth file"),
        bytes_before,
        "FR-012: the Codex CLI file is byte-identical after import"
    );
    let usercode = mock.requests("POST", "/api/accounts/deviceauth/usercode");
    assert_eq!(usercode.len(), 0, "no device code requested for import");
    let models = mock.requests("GET", "/backend-api/codex/models");
    assert_eq!(models.len(), 1);
    assert_models_request(&models[0], ACCESS_V1);
    let responses = mock.requests("POST", "/backend-api/codex/responses");
    assert_eq!(responses.len(), 1);
    assert_responses_request(&responses[0], ACCESS_V1);
}

#[test]
fn test_openai_account_device_flow_source_binds_no_listener_or_browser() {
    let source = std::fs::read_to_string(concat!(
        env!("CARGO_MANIFEST_DIR"),
        "/../codemason-llm/src/providers/openai_account.rs"
    ))
    .expect("read openai_account provider source");
    for forbidden in [
        "TcpListener",
        "1455",
        "localhost",
        "webbrowser",
        "std::process::Command",
        "open::that",
    ] {
        assert!(
            !source.contains(forbidden),
            "NFR-002: the OpenAI account device flow must bind no listener or open a browser ({forbidden})"
        );
    }
}

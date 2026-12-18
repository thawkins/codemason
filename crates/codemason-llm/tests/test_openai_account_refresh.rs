//! Offline tests for the OpenAI account token refresh, proactive refresh at
//! resolution and the process-wide credential sink (spec `codexauth` FR-009,
//! FR-010, D-5).
//!
//! The process-wide sink is a shared global, so every test that installs one
//! holds the crate-wide env lock until its guard restores the previous sink.
//! HTTP calls are served by scripted loopback `TcpListener`s.

#![allow(clippy::await_holding_lock)]

use std::path::Path;
use std::sync::{Arc, Mutex, MutexGuard};

use base64::Engine as _;
use base64::engine::general_purpose::URL_SAFE_NO_PAD;
use codemason_llm::provider::openai_account::{
    OPENAI_ACCOUNT_CLIENT_ID, OPENAI_ACCOUNT_PROVIDER_ID, OpenAiAccountCredential,
    OpenAiAccountDeviceClient, resolve_fresh_credential_from_sources,
};
use codemason_storage::Storage;
use codemason_types::provider_auth::{
    ProviderAuthSink, provider_auth_sink, set_provider_auth_sink,
};
use serde_json::{Value, json};
use tokio::io::{AsyncReadExt, AsyncWriteExt};
use tokio::net::TcpListener;

const NOW: i64 = 1_700_000_000;

fn jwt_with_claims(claims: Value) -> String {
    let header = URL_SAFE_NO_PAD.encode(r#"{"alg":"RS256","typ":"JWT"}"#);
    let payload = URL_SAFE_NO_PAD.encode(serde_json::to_vec(&claims).expect("encode claims"));
    format!("{header}.{payload}.signature")
}

fn id_token_with_account(account_id: &str) -> String {
    jwt_with_claims(json!({
        "https://api.openai.com/auth": { "chatgpt_account_id": account_id },
        "sub": "user-1"
    }))
}

fn credential(
    access_token: &str,
    refresh_token: &str,
    id_token: &str,
    account_id: &str,
    expires_at: i64,
) -> OpenAiAccountCredential {
    OpenAiAccountCredential {
        access_token: access_token.to_string(),
        refresh_token: refresh_token.to_string(),
        id_token: id_token.to_string(),
        account_id: account_id.to_string(),
        expires_at,
    }
}

#[derive(Default)]
struct RecordingSink {
    calls: Mutex<Vec<(String, String)>>,
}

impl RecordingSink {
    fn calls(&self) -> Vec<(String, String)> {
        self.calls.lock().expect("sink lock").clone()
    }
}

impl ProviderAuthSink for RecordingSink {
    fn set_provider_auth(&self, provider_id: &str, credential: &str) -> anyhow::Result<()> {
        self.calls
            .lock()
            .expect("sink lock")
            .push((provider_id.to_string(), credential.to_string()));
        Ok(())
    }
}

struct FailingSink;

impl ProviderAuthSink for FailingSink {
    fn set_provider_auth(&self, _provider_id: &str, _credential: &str) -> anyhow::Result<()> {
        anyhow::bail!("credential store is read-only")
    }
}

/// Installs a sink for the test and restores the previous one on drop, while
/// holding the crate-wide lock so sibling tests cannot race on the global.
struct SinkScope {
    restore: Option<Arc<dyn ProviderAuthSink>>,
    _lock: MutexGuard<'static, ()>,
}

impl SinkScope {
    /// `sink` is `None` to clear the sink, or `Some` to install the given
    /// concrete sink.
    fn install(sink: Option<Arc<dyn ProviderAuthSink>>) -> Self {
        let lock = crate::global_env_lock();
        let restore = provider_auth_sink();
        set_provider_auth_sink(sink);
        Self {
            restore,
            _lock: lock,
        }
    }
}

impl Drop for SinkScope {
    fn drop(&mut self) {
        set_provider_auth_sink(self.restore.take());
    }
}

fn recording_sink(sink: &Arc<RecordingSink>) -> Arc<dyn ProviderAuthSink> {
    let concrete: Arc<RecordingSink> = Arc::clone(sink);
    concrete
}

#[derive(Debug, Clone)]
struct CapturedRequest {
    method: String,
    path: String,
    headers: String,
    body: String,
}

struct MockResponse {
    status: u16,
    body: String,
}

impl MockResponse {
    fn json(status: u16, body: Value) -> Self {
        Self {
            status,
            body: body.to_string(),
        }
    }
}

/// Read one HTTP/1.1 request (headers plus `Content-Length` body bytes).
async fn read_request(socket: &mut tokio::net::TcpStream) -> Option<CapturedRequest> {
    let mut buf: Vec<u8> = Vec::new();
    let mut chunk = [0_u8; 4096];
    loop {
        let n = socket.read(&mut chunk).await.ok()?;
        if n == 0 {
            return None;
        }
        buf.extend_from_slice(&chunk[..n]);
        let Some(pos) = buf.windows(4).position(|window| window == b"\r\n\r\n") else {
            continue;
        };
        let header_end = pos + 4;
        let headers = String::from_utf8_lossy(&buf[..header_end]).into_owned();
        let content_length = headers
            .lines()
            .find_map(|line| {
                let (name, value) = line.split_once(':')?;
                if name.eq_ignore_ascii_case("content-length") {
                    value.trim().parse::<usize>().ok()
                } else {
                    None
                }
            })
            .unwrap_or(0);
        while buf.len() < header_end + content_length {
            let n = socket.read(&mut chunk).await.ok()?;
            if n == 0 {
                break;
            }
            buf.extend_from_slice(&chunk[..n]);
        }
        let body_end = (header_end + content_length).min(buf.len());
        let request_line = headers.lines().next().unwrap_or_default();
        let mut parts = request_line.split_whitespace();
        let method = parts.next().unwrap_or_default().to_string();
        let path = parts.next().unwrap_or_default().to_string();
        return Some(CapturedRequest {
            method,
            path,
            headers,
            body: String::from_utf8_lossy(&buf[header_end..body_end]).into_owned(),
        });
    }
}

async fn spawn_server(responses: Vec<MockResponse>) -> (String, Arc<Mutex<Vec<CapturedRequest>>>) {
    let listener = TcpListener::bind("127.0.0.1:0").await.expect("bind");
    let addr = listener.local_addr().expect("addr");
    let captured = Arc::new(Mutex::new(Vec::new()));
    let captured_server = Arc::clone(&captured);
    tokio::spawn(async move {
        for MockResponse { status, body } in responses {
            let Ok((mut socket, _)) = listener.accept().await else {
                return;
            };
            if let Some(request) = read_request(&mut socket).await {
                captured_server.lock().expect("capture lock").push(request);
            }
            let response = format!(
                "HTTP/1.1 {status} X\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}",
                body.len()
            );
            let _ = socket.write_all(response.as_bytes()).await;
            let _ = socket.shutdown().await;
        }
    });
    (format!("http://{addr}"), captured)
}

fn captured_requests(captured: &Arc<Mutex<Vec<CapturedRequest>>>) -> Vec<CapturedRequest> {
    captured.lock().expect("capture lock").clone()
}

fn client_for(base: &str) -> OpenAiAccountDeviceClient {
    OpenAiAccountDeviceClient::with_endpoints(
        format!("{base}/api/accounts/deviceauth/usercode"),
        format!("{base}/api/accounts/deviceauth/token"),
        format!("{base}/oauth/token"),
    )
}

/// Decode one `application/x-www-form-urlencoded` field value.
fn form_value(body: &str, key: &str) -> Option<String> {
    body.split('&').find_map(|pair| {
        let (name, value) = pair.split_once('=')?;
        if name != key {
            return None;
        }
        let mut decoded = String::new();
        let bytes = value.as_bytes();
        let mut i = 0;
        while i < bytes.len() {
            match bytes[i] {
                b'%' if i + 2 < bytes.len() => {
                    let hex = &value[i + 1..i + 3];
                    decoded.push(u8::from_str_radix(hex, 16).ok().map(char::from)?);
                    i += 3;
                }
                b'+' => {
                    decoded.push(' ');
                    i += 1;
                }
                other => {
                    decoded.push(other as char);
                    i += 1;
                }
            }
        }
        Some(decoded)
    })
}

fn write_codex_file(path: &Path, value: Value) {
    let document = serde_json::to_string(&value).expect("serialize codex auth file");
    std::fs::write(path, document).expect("write codex auth file");
}

#[tokio::test]
async fn test_refresh_posts_refresh_grant_rotates_tokens_and_persists() {
    let recorder = Arc::new(RecordingSink::default());
    let _scope = SinkScope::install(Some(recording_sink(&recorder)));

    let new_id_token = id_token_with_account("acct-1");
    let (base, captured) = spawn_server(vec![MockResponse::json(
        200,
        json!({
            "access_token": "new-access-secret",
            "refresh_token": "new-refresh-secret",
            "id_token": new_id_token,
            "expires_in": 3600
        }),
    )])
    .await;
    let client = client_for(&base);
    let current = credential(
        "old-access-secret",
        "old-refresh-secret",
        &id_token_with_account("acct-1"),
        "acct-1",
        NOW + 10,
    );

    let refreshed = client
        .refresh_credential(&current, NOW)
        .await
        .expect("refresh succeeds");
    assert_eq!(refreshed.access_token, "new-access-secret");
    assert_eq!(refreshed.refresh_token, "new-refresh-secret");
    assert_eq!(refreshed.id_token, new_id_token);
    assert_eq!(refreshed.account_id, "acct-1");
    assert_eq!(refreshed.expires_at, NOW + 3600);

    let requests = captured_requests(&captured);
    assert_eq!(requests.len(), 1);
    assert_eq!(requests[0].method, "POST");
    assert_eq!(requests[0].path, "/oauth/token");
    assert!(
        requests[0]
            .headers
            .to_ascii_lowercase()
            .contains("content-type: application/x-www-form-urlencoded"),
        "refresh must post a form: {}",
        requests[0].headers
    );
    assert_eq!(
        form_value(&requests[0].body, "grant_type").as_deref(),
        Some("refresh_token")
    );
    assert_eq!(
        form_value(&requests[0].body, "refresh_token").as_deref(),
        Some("old-refresh-secret")
    );
    assert_eq!(
        form_value(&requests[0].body, "client_id").as_deref(),
        Some(OPENAI_ACCOUNT_CLIENT_ID)
    );

    let calls = recorder.calls();
    assert_eq!(calls.len(), 1, "the refreshed credential is persisted once");
    assert_eq!(calls[0].0, OPENAI_ACCOUNT_PROVIDER_ID);
    let stored = OpenAiAccountCredential::from_json(&calls[0].1).expect("stored document parses");
    assert_eq!(stored, refreshed);
}

#[tokio::test]
async fn test_refresh_preserves_old_tokens_when_the_response_omits_them() {
    let recorder = Arc::new(RecordingSink::default());
    let _scope = SinkScope::install(Some(recording_sink(&recorder)));

    let (base, _captured) = spawn_server(vec![MockResponse::json(
        200,
        json!({ "access_token": "access-only", "expires_in": 600 }),
    )])
    .await;
    let client = client_for(&base);
    let old_id_token = id_token_with_account("acct-kept");
    let current = credential(
        "old-access",
        "keep-refresh",
        &old_id_token,
        "acct-kept",
        NOW,
    );

    let refreshed = client
        .refresh_credential(&current, NOW)
        .await
        .expect("refresh succeeds");
    assert_eq!(refreshed.access_token, "access-only");
    assert_eq!(refreshed.refresh_token, "keep-refresh");
    assert_eq!(refreshed.id_token, old_id_token);
    assert_eq!(refreshed.account_id, "acct-kept");
    assert_eq!(refreshed.expires_at, NOW + 600);

    let calls = recorder.calls();
    assert_eq!(calls.len(), 1);
    let stored = OpenAiAccountCredential::from_json(&calls[0].1).expect("stored document parses");
    assert_eq!(stored, refreshed);

    // With no id_token claim to derive from, the stored account id is kept.
    let opaque_current = credential(
        "old-access",
        "keep-refresh",
        "opaque-id-token",
        "acct-fallback",
        NOW,
    );
    let (base, _captured) = spawn_server(vec![MockResponse::json(
        200,
        json!({ "access_token": "access-only-2", "expires_in": 600 }),
    )])
    .await;
    let refreshed = client_for(&base)
        .refresh_credential(&opaque_current, NOW)
        .await
        .expect("refresh succeeds");
    assert_eq!(refreshed.account_id, "acct-fallback");
    assert_eq!(refreshed.refresh_token, "keep-refresh");
}

#[tokio::test]
async fn test_refresh_failures_name_provider_and_command_without_secrets() {
    let recorder = Arc::new(RecordingSink::default());
    let scope = SinkScope::install(Some(recording_sink(&recorder)));

    // HTTP failure: error names /provider and the provider, never the token.
    let (base, _captured) = spawn_server(vec![MockResponse::json(
        400,
        json!({ "error": "invalid_grant" }),
    )])
    .await;
    let client = client_for(&base);
    let current = credential(
        "old-access-secret",
        "refresh-token-SENSITIVE",
        &id_token_with_account("acct-1"),
        "acct-1",
        NOW,
    );
    let err = client
        .refresh_credential(&current, NOW)
        .await
        .expect_err("HTTP 400 must fail the refresh");
    let text = format!("{err:#}");
    assert!(text.contains("/provider"), "error names /provider: {text}");
    assert!(
        text.contains(OPENAI_ACCOUNT_PROVIDER_ID),
        "error names the provider: {text}"
    );
    assert!(text.contains("invalid_grant"), "{text}");
    assert!(
        !text.contains("refresh-token-SENSITIVE") && !text.contains("old-access-secret"),
        "error must not carry credential material: {text}"
    );
    assert!(
        recorder.calls().is_empty(),
        "a failed refresh must not persist anything"
    );

    // No refresh token in the credential: refused before any request.
    let no_refresh = credential(
        "old-access",
        "   ",
        &id_token_with_account("acct-1"),
        "acct-1",
        NOW,
    );
    let err = client
        .refresh_credential(&no_refresh, NOW)
        .await
        .expect_err("a credential with no refresh token must fail");
    let text = format!("{err:#}");
    assert!(text.contains("no refresh token"), "{text}");
    assert!(text.contains("/provider"), "{text}");

    // Network failure.
    let unreachable = OpenAiAccountDeviceClient::with_endpoints(
        "http://127.0.0.1:9/usercode",
        "http://127.0.0.1:9/poll",
        "http://127.0.0.1:9/token",
    );
    let err = unreachable
        .refresh_credential(&current, NOW)
        .await
        .expect_err("unreachable token endpoint must fail");
    let text = format!("{err:#}");
    assert!(text.contains("request failed"), "{text}");
    assert!(text.contains("/provider"), "{text}");
    assert!(!text.contains("refresh-token-SENSITIVE"));

    // A sink write failure is reported, not swallowed (D-5).
    drop(scope);
    let _failing_scope = SinkScope::install(Some(Arc::new(FailingSink)));
    let (base, _captured) = spawn_server(vec![MockResponse::json(
        200,
        json!({
            "access_token": "new-access-secret",
            "refresh_token": "new-refresh-secret",
            "expires_in": 3600
        }),
    )])
    .await;
    let err = client_for(&base)
        .refresh_credential(&current, NOW)
        .await
        .expect_err("a refused sink write must fail the refresh");
    let text = format!("{err:#}");
    assert!(text.contains("persist the refreshed"), "{text}");
    assert!(text.contains("/provider"), "{text}");
    assert!(!text.contains("new-access-secret") && !text.contains("new-refresh-secret"));
}

#[tokio::test]
async fn test_proactive_refresh_runs_only_within_sixty_seconds_of_expiry() {
    let recorder = Arc::new(RecordingSink::default());
    let _scope = SinkScope::install(Some(recording_sink(&recorder)));

    let (base, captured) = spawn_server(vec![MockResponse::json(
        200,
        json!({
            "access_token": "proactive-access",
            "refresh_token": "proactive-refresh",
            "id_token": id_token_with_account("acct-proactive"),
            "expires_in": 3600
        }),
    )])
    .await;
    let client = client_for(&base);
    let id_token = id_token_with_account("acct-proactive");

    // 61 seconds left: outside the 60 s margin, returned as is, no request.
    let outside = credential(
        "still-good",
        "refresh-1",
        &id_token,
        "acct-proactive",
        NOW + 61,
    );
    let document = outside.to_json().expect("serialize");
    let resolved = resolve_fresh_credential_from_sources(&client, Some(&document), None, NOW)
        .await
        .expect("resolution succeeds without refresh");
    assert_eq!(resolved, outside);
    assert!(
        captured_requests(&captured).is_empty(),
        "a token outside the 60 s margin is not refreshed"
    );

    // Exactly 60 seconds left: within the margin, refreshed and persisted.
    let inside = credential(
        "expiring",
        "refresh-2",
        &id_token,
        "acct-proactive",
        NOW + 60,
    );
    let document = inside.to_json().expect("serialize");
    let resolved = resolve_fresh_credential_from_sources(&client, Some(&document), None, NOW)
        .await
        .expect("resolution refreshes inside the margin");
    assert_eq!(resolved.access_token, "proactive-access");
    assert_eq!(resolved.refresh_token, "proactive-refresh");
    assert_eq!(resolved.expires_at, NOW + 3600);
    assert_eq!(
        captured_requests(&captured).len(),
        1,
        "exactly one refresh call inside the margin"
    );
    assert_eq!(recorder.calls().len(), 1);
}

#[tokio::test]
async fn test_proactive_refresh_also_applies_to_the_codex_cli_source() {
    let recorder = Arc::new(RecordingSink::default());
    let _scope = SinkScope::install(Some(recording_sink(&recorder)));

    let dir = crate::test_temp_dir().expect("temp dir");
    let codex_path = dir.path().join("auth.json");
    write_codex_file(
        &codex_path,
        json!({
            "auth_mode": "chatgpt",
            "tokens": {
                "access_token": jwt_with_claims(json!({ "exp": NOW + 30 })),
                "refresh_token": "codex-old-refresh",
                "id_token": id_token_with_account("acct-codex")
            }
        }),
    );

    let (base, captured) = spawn_server(vec![MockResponse::json(
        200,
        json!({
            "access_token": "codex-new-access",
            "refresh_token": "codex-new-refresh",
            "expires_in": 900
        }),
    )])
    .await;
    let client = client_for(&base);

    let resolved = resolve_fresh_credential_from_sources(&client, None, Some(&codex_path), NOW)
        .await
        .expect("Codex credential inside the margin refreshes");
    assert_eq!(resolved.access_token, "codex-new-access");
    assert_eq!(resolved.refresh_token, "codex-new-refresh");
    assert_eq!(resolved.account_id, "acct-codex");
    assert_eq!(resolved.expires_at, NOW + 900);

    let requests = captured_requests(&captured);
    assert_eq!(requests.len(), 1);
    assert_eq!(
        form_value(&requests[0].body, "refresh_token").as_deref(),
        Some("codex-old-refresh")
    );
    assert_eq!(
        recorder.calls().len(),
        1,
        "refreshed Codex credential is persisted"
    );
}

/// Concurrent resolution/refresh callers that observed the same expiring
/// credential must send only one rotating grant: the loser reuses the winner's
/// persisted credential instead of replaying a spent refresh token.
#[tokio::test]
async fn test_concurrent_refresh_is_single_flight_and_reuses_rotated_credential() {
    let recorder = Arc::new(RecordingSink::default());
    let _scope = SinkScope::install(Some(recording_sink(&recorder)));

    let id_token = id_token_with_account("acct-single-flight");
    let stale = credential(
        "expired-access",
        "spent-refresh",
        &id_token,
        "acct-single-flight",
        NOW + 10,
    );
    let document = stale.to_json().expect("serialize stale credential");
    let (base, captured) = spawn_server(vec![MockResponse::json(
        200,
        json!({
            "access_token": "rotated-access",
            "refresh_token": "rotated-refresh",
            "expires_in": 3600
        }),
    )])
    .await;
    let client_a = client_for(&base);
    let client_b = client_for(&base);

    let (first, second) = tokio::join!(
        resolve_fresh_credential_from_sources(&client_a, Some(&document), None, NOW),
        resolve_fresh_credential_from_sources(&client_b, Some(&document), None, NOW),
    );
    let first = first.expect("first concurrent resolution succeeds");
    let second = second.expect("second concurrent resolution succeeds");

    for resolved in [&first, &second] {
        assert_eq!(resolved.access_token, "rotated-access");
        assert_eq!(resolved.refresh_token, "rotated-refresh");
        assert_eq!(resolved.account_id, "acct-single-flight");
        assert_eq!(resolved.expires_at, NOW + 3600);
    }
    assert_eq!(
        captured_requests(&captured).len(),
        1,
        "only one refresh grant may be sent for the same stale refresh token"
    );
    assert_eq!(
        recorder.calls().len(),
        1,
        "the rotated credential is persisted once"
    );
}

#[test]
fn test_provider_auth_sink_setter_and_storage_impl() {
    let _scope = SinkScope::install(None);
    assert!(
        provider_auth_sink().is_none(),
        "clearing the sink leaves none installed"
    );

    let storage = Arc::new(Storage::open_in_memory().expect("in-memory storage"));
    let sink: Arc<dyn ProviderAuthSink> = storage.clone();
    set_provider_auth_sink(Some(sink));

    let installed = provider_auth_sink().expect("sink is installed");
    installed
        .set_provider_auth(OPENAI_ACCOUNT_PROVIDER_ID, "{\"probe\":1}")
        .expect("storage sink writes");
    assert_eq!(
        storage
            .get_provider_auth(OPENAI_ACCOUNT_PROVIDER_ID)
            .expect("read stored credential")
            .as_deref(),
        Some("{\"probe\":1}")
    );

    set_provider_auth_sink(None);
    assert!(provider_auth_sink().is_none());
}

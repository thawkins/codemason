//! Offline tests for the OpenAI account device-authorization client (spec
//! `codexauth` FR-002, FR-003, FR-004, FR-011, FR-020).
//!
//! Every HTTP call is served by a scripted loopback `TcpListener`; no request
//! reaches OpenAI and no real time is spent beyond one five-second backoff
//! check.

use std::sync::{Arc, Mutex};
use std::time::Duration;

use base64::Engine as _;
use base64::engine::general_purpose::URL_SAFE_NO_PAD;
use codemason_llm::provider::openai_account::{
    DEFAULT_DEVICE_CODE_LIFETIME_SECS, DeviceAuthorizationStart, DeviceFlowCancel, DevicePoll,
    MIN_DEVICE_POLL_INTERVAL_SECS, OPENAI_ACCOUNT_CLIENT_ID, OPENAI_ACCOUNT_DEVICE_APPROVAL_URL,
    OPENAI_ACCOUNT_DEVICE_POLL_URL, OPENAI_ACCOUNT_DEVICE_REDIRECT_URI,
    OPENAI_ACCOUNT_DEVICE_USERCODE_URL, OPENAI_ACCOUNT_OAUTH_TOKEN_URL, OPENAI_ACCOUNT_PROVIDER_ID,
    OPENAI_ACCOUNT_SCOPE, OpenAiAccountCredential, OpenAiAccountDeviceClient,
    SLOW_DOWN_BACKOFF_SECS, next_device_poll_interval,
};
use codemason_storage::Storage;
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

    fn text(status: u16, body: &str) -> Self {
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

/// Serve `responses` in order, one connection each, capturing the requests.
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

fn client_for(base: &str) -> OpenAiAccountDeviceClient {
    OpenAiAccountDeviceClient::with_endpoints(
        format!("{base}/api/accounts/deviceauth/usercode"),
        format!("{base}/api/accounts/deviceauth/token"),
        format!("{base}/oauth/token"),
    )
}

fn captured_requests(captured: &Arc<Mutex<Vec<CapturedRequest>>>) -> Vec<CapturedRequest> {
    captured.lock().expect("capture lock").clone()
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

#[test]
fn test_device_flow_constants_match_the_specification() {
    assert_eq!(OPENAI_ACCOUNT_CLIENT_ID, "app_EMoamEEZ73f0CkXaXp7hrann");
    assert_eq!(
        OPENAI_ACCOUNT_DEVICE_USERCODE_URL,
        "https://auth.openai.com/api/accounts/deviceauth/usercode"
    );
    assert_eq!(
        OPENAI_ACCOUNT_DEVICE_POLL_URL,
        "https://auth.openai.com/api/accounts/deviceauth/token"
    );
    assert_eq!(
        OPENAI_ACCOUNT_OAUTH_TOKEN_URL,
        "https://auth.openai.com/oauth/token"
    );
    assert_eq!(
        OPENAI_ACCOUNT_DEVICE_APPROVAL_URL,
        "https://auth.openai.com/codex/device"
    );
    assert_eq!(
        OPENAI_ACCOUNT_DEVICE_REDIRECT_URI,
        "https://auth.openai.com/deviceauth/callback"
    );
    assert_eq!(MIN_DEVICE_POLL_INTERVAL_SECS, 5);
    assert_eq!(SLOW_DOWN_BACKOFF_SECS, 5);

    let start = DeviceAuthorizationStart::new(
        "device-id",
        "ABCD-1234",
        Duration::from_secs(5),
        Duration::from_secs(60),
    );
    assert_eq!(start.approval_url(), OPENAI_ACCOUNT_DEVICE_APPROVAL_URL);
    let debug = format!("{start:?}");
    assert!(!debug.contains("device-id"), "device id leaked: {debug}");
    assert!(!debug.contains("ABCD-1234"), "user code leaked: {debug}");
    assert!(debug.contains("device_auth_id_present: true"), "{debug}");
    assert!(debug.contains("user_code_present: true"), "{debug}");
}

#[test]
fn test_next_device_poll_interval_widens_by_five_seconds_on_slow_down() {
    let interval = Duration::from_secs(5);
    assert_eq!(
        next_device_poll_interval(interval, false),
        Duration::from_secs(5)
    );
    assert_eq!(
        next_device_poll_interval(interval, true),
        Duration::from_secs(10)
    );
    assert_eq!(
        next_device_poll_interval(Duration::from_secs(10), true),
        Duration::from_secs(15)
    );
}

#[tokio::test]
async fn test_start_posts_client_id_and_returns_user_code() {
    let (base, captured) = spawn_server(vec![MockResponse::json(
        200,
        json!({
            "device_auth_id": "dai-secret-123",
            "user_code": "ABCD-1234",
            "interval": 8,
            "expires_in": 600
        }),
    )])
    .await;
    let client = client_for(&base);
    let start = client
        .start_device_authorization()
        .await
        .expect("device authorization starts");
    assert_eq!(start.device_auth_id, "dai-secret-123");
    assert_eq!(start.user_code, "ABCD-1234");
    assert_eq!(start.interval, Duration::from_secs(8));
    assert_eq!(start.expires_in, Duration::from_secs(600));

    let requests = captured_requests(&captured);
    assert_eq!(requests.len(), 1);
    assert_eq!(requests[0].method, "POST");
    assert_eq!(requests[0].path, "/api/accounts/deviceauth/usercode");
    assert!(
        requests[0]
            .headers
            .to_ascii_lowercase()
            .contains("content-type: application/json"),
        "start must post JSON: {}",
        requests[0].headers
    );
    let body: Value = serde_json::from_str(&requests[0].body).expect("JSON body");
    assert_eq!(body["client_id"], OPENAI_ACCOUNT_CLIENT_ID);
    assert_eq!(
        body["scope"], OPENAI_ACCOUNT_SCOPE,
        "FR-002/FR-009: the device-authorization start must request the scopes needed for refresh and id tokens"
    );
}

#[tokio::test]
async fn test_start_clamps_interval_to_five_seconds_and_defaults_lifetime() {
    let (base, _captured) = spawn_server(vec![
        MockResponse::json(
            200,
            json!({ "device_auth_id": "d1", "user_code": "U1", "interval": 1 }),
        ),
        MockResponse::json(
            200,
            json!({ "device_auth_id": "d2", "user_code": "U2", "interval": 10, "expires_in": 120 }),
        ),
    ])
    .await;
    let client = client_for(&base);

    let first = client
        .start_device_authorization()
        .await
        .expect("start with too-small interval");
    assert_eq!(
        first.interval,
        Duration::from_secs(MIN_DEVICE_POLL_INTERVAL_SECS),
        "FR-003: poll never faster than five seconds"
    );
    assert_eq!(
        first.expires_in,
        Duration::from_secs(DEFAULT_DEVICE_CODE_LIFETIME_SECS)
    );

    let second = client
        .start_device_authorization()
        .await
        .expect("start with named values");
    assert_eq!(second.interval, Duration::from_secs(10));
    assert_eq!(second.expires_in, Duration::from_secs(120));
}

#[tokio::test]
async fn test_start_reports_http_and_parse_failures() {
    let (base, _captured) = spawn_server(vec![
        MockResponse::text(500, "upstream exploded"),
        MockResponse::text(200, "not json"),
        MockResponse::json(200, json!({ "device_auth_id": "", "user_code": "U" })),
    ])
    .await;
    let client = client_for(&base);

    let err = client
        .start_device_authorization()
        .await
        .expect_err("HTTP 500 must fail");
    let text = format!("{err:#}");
    assert!(text.contains("500"), "error carries status: {text}");

    let err = client
        .start_device_authorization()
        .await
        .expect_err("non-JSON must fail");
    assert!(format!("{err:#}").contains("unexpected response"));

    let err = client
        .start_device_authorization()
        .await
        .expect_err("missing device id must fail");
    assert!(format!("{err:#}").contains("device id"));
}

#[tokio::test]
async fn test_poll_handles_pending_slow_down_and_approval() {
    let (base, captured) = spawn_server(vec![
        MockResponse::json(403, json!({ "error": "authorization_pending" })),
        MockResponse::json(403, json!({ "error": "slow_down" })),
        MockResponse::json(
            200,
            json!({ "authorization_code": "auth-code-secret", "code_verifier": "verifier-secret" }),
        ),
    ])
    .await;
    let client = client_for(&base);

    let first = client
        .poll_device_authorization("dai-1", "ABCD-1234")
        .await
        .expect("pending is not an error");
    assert!(matches!(first, DevicePoll::Pending), "{first:?}");

    let second = client
        .poll_device_authorization("dai-1", "ABCD-1234")
        .await
        .expect("slow_down is a poll outcome");
    assert!(matches!(second, DevicePoll::SlowDown), "{second:?}");

    let third = client
        .poll_device_authorization("dai-1", "ABCD-1234")
        .await
        .expect("approval completes the poll");
    match third {
        DevicePoll::Approved {
            authorization_code,
            code_verifier,
        } => {
            assert_eq!(authorization_code, "auth-code-secret");
            assert_eq!(code_verifier, "verifier-secret");
        }
        other => panic!("expected Approved, got {other:?}"),
    }

    let requests = captured_requests(&captured);
    assert_eq!(requests.len(), 3);
    for request in &requests {
        assert_eq!(request.method, "POST");
        assert_eq!(request.path, "/api/accounts/deviceauth/token");
        let body: Value = serde_json::from_str(&request.body).expect("JSON body");
        assert_eq!(body["device_auth_id"], "dai-1");
        assert_eq!(body["user_code"], "ABCD-1234");
    }
}

#[tokio::test]
async fn test_poll_reports_expiry_denial_and_unexpected_answers() {
    let (base, _captured) = spawn_server(vec![
        MockResponse::json(400, json!({ "error": "expired_token" })),
        MockResponse::json(400, json!({ "error": "access_denied" })),
        MockResponse::json(403, json!({ "error": "something_else" })),
        MockResponse::json(200, json!({ "unexpected": true })),
        MockResponse::text(502, "bad gateway"),
    ])
    .await;
    let client = client_for(&base);

    let err = client
        .poll_device_authorization("dai", "CODE")
        .await
        .expect_err("expired code must fail");
    assert!(err.to_string().contains("expired"), "{err:#}");

    let err = client
        .poll_device_authorization("dai", "CODE")
        .await
        .expect_err("denial must fail");
    assert!(err.to_string().contains("denied"), "{err:#}");

    let err = client
        .poll_device_authorization("dai", "CODE")
        .await
        .expect_err("unknown OAuth error must fail");
    let text = format!("{err:#}");
    assert!(text.contains("something_else"), "{text}");
    assert!(
        !text.contains("CODE"),
        "error must not carry user code: {text}"
    );

    let err = client
        .poll_device_authorization("dai", "CODE")
        .await
        .expect_err("unexpected success body must fail");
    assert!(format!("{err:#}").contains("unexpected response"));

    let err = client
        .poll_device_authorization("dai", "CODE")
        .await
        .expect_err("HTTP 502 must fail");
    assert!(format!("{err:#}").contains("502"));
}

#[tokio::test]
async fn test_poll_network_failure_is_an_error_not_a_panic() {
    // Port 9 (discard) on loopback: nothing listens, so the connect fails fast.
    let client = OpenAiAccountDeviceClient::with_endpoints(
        "http://127.0.0.1:9/usercode",
        "http://127.0.0.1:9/poll",
        "http://127.0.0.1:9/token",
    );
    let err = client
        .poll_device_authorization("dai-secret", "CODE-SECRET")
        .await
        .expect_err("unreachable endpoint must fail");
    let text = format!("{err:#}");
    assert!(text.contains("poll failed"), "{text}");
    assert!(!text.contains("dai-secret") && !text.contains("CODE-SECRET"));
}

#[tokio::test]
async fn test_exchange_posts_grant_fields_and_returns_credential() {
    let id_token = id_token_with_account("acct-claim");
    let (base, captured) = spawn_server(vec![MockResponse::json(
        200,
        json!({
            "access_token": "access-1",
            "refresh_token": "refresh-1",
            "id_token": id_token,
            "expires_in": 3600
        }),
    )])
    .await;
    let client = client_for(&base);
    let credential = client
        .exchange_device_authorization("auth-code", "verifier-1", NOW)
        .await
        .expect("exchange yields credential");
    assert_eq!(credential.access_token, "access-1");
    assert_eq!(credential.refresh_token, "refresh-1");
    assert_eq!(credential.account_id, "acct-claim");
    assert_eq!(credential.expires_at, NOW + 3600);

    let requests = captured_requests(&captured);
    assert_eq!(requests.len(), 1);
    assert_eq!(requests[0].method, "POST");
    assert_eq!(requests[0].path, "/oauth/token");
    assert!(
        requests[0]
            .headers
            .to_ascii_lowercase()
            .contains("content-type: application/x-www-form-urlencoded"),
        "exchange must post a form: {}",
        requests[0].headers
    );
    assert_eq!(
        form_value(&requests[0].body, "grant_type").as_deref(),
        Some("authorization_code")
    );
    assert_eq!(
        form_value(&requests[0].body, "code").as_deref(),
        Some("auth-code")
    );
    assert_eq!(
        form_value(&requests[0].body, "redirect_uri").as_deref(),
        Some(OPENAI_ACCOUNT_DEVICE_REDIRECT_URI)
    );
    assert_eq!(
        form_value(&requests[0].body, "client_id").as_deref(),
        Some(OPENAI_ACCOUNT_CLIENT_ID)
    );
    assert_eq!(
        form_value(&requests[0].body, "code_verifier").as_deref(),
        Some("verifier-1")
    );
}

#[tokio::test]
async fn test_exchange_refuses_empty_codes_and_reports_http_failure() {
    let (base, captured) = spawn_server(vec![MockResponse::json(
        400,
        json!({ "error": "invalid_grant" }),
    )])
    .await;
    let client = client_for(&base);

    assert!(
        client
            .exchange_device_authorization("", "verifier", NOW)
            .await
            .is_err()
    );
    assert!(
        client
            .exchange_device_authorization("code", "  ", NOW)
            .await
            .is_err()
    );
    assert!(
        captured_requests(&captured).is_empty(),
        "blank codes must not reach the token endpoint"
    );

    let err = client
        .exchange_device_authorization("auth-code", "verifier", NOW)
        .await
        .expect_err("HTTP 400 must fail");
    let text = format!("{err:#}");
    assert!(text.contains("400"), "{text}");
    assert!(text.contains("invalid_grant"), "{text}");
}

#[tokio::test]
async fn test_run_polls_until_approved_then_exchanges() {
    let id_token = id_token_with_account("acct-run");
    let (base, captured) = spawn_server(vec![
        MockResponse::json(403, json!({ "error": "authorization_pending" })),
        MockResponse::json(
            200,
            json!({ "authorization_code": "auth-code", "code_verifier": "verifier" }),
        ),
        MockResponse::json(
            200,
            json!({
                "access_token": "access-run",
                "refresh_token": "refresh-run",
                "id_token": id_token,
                "expires_in": 600
            }),
        ),
    ])
    .await;
    let client = client_for(&base);
    let start = DeviceAuthorizationStart::new(
        "dai-run",
        "RUN-1234",
        Duration::from_millis(10),
        Duration::from_secs(10),
    );
    let cancel = DeviceFlowCancel::new();
    let before = codemason_llm::provider::openai_account::now_unix_secs();
    let credential = client
        .run_device_authorization(&start, &cancel)
        .await
        .expect("pending then approved completes");
    let after = codemason_llm::provider::openai_account::now_unix_secs();
    assert_eq!(credential.access_token, "access-run");
    assert_eq!(credential.account_id, "acct-run");
    assert!(
        credential.expires_at >= before + 600 && credential.expires_at <= after + 600,
        "expires_at is anchored at the exchange time"
    );

    let requests = captured_requests(&captured);
    assert_eq!(requests.len(), 3);
    assert_eq!(requests[0].path, "/api/accounts/deviceauth/token");
    assert_eq!(requests[1].path, "/api/accounts/deviceauth/token");
    assert_eq!(requests[2].path, "/oauth/token");
}

#[tokio::test]
async fn test_run_widens_the_interval_after_slow_down() {
    let id_token = id_token_with_account("acct-slow");
    let (base, captured) = spawn_server(vec![
        MockResponse::json(403, json!({ "error": "slow_down" })),
        MockResponse::json(
            200,
            json!({ "authorization_code": "auth-code", "code_verifier": "verifier" }),
        ),
        MockResponse::json(
            200,
            json!({
                "access_token": "access-slow",
                "refresh_token": "refresh-slow",
                "id_token": id_token,
                "expires_in": 600
            }),
        ),
    ])
    .await;
    let client = client_for(&base);
    let start = DeviceAuthorizationStart::new(
        "dai-slow",
        "SLOW-1234",
        Duration::from_millis(10),
        Duration::from_secs(30),
    );
    let cancel = DeviceFlowCancel::new();
    let started = tokio::time::Instant::now();
    let credential = client
        .run_device_authorization(&start, &cancel)
        .await
        .expect("slow_down then approved completes");
    assert_eq!(credential.access_token, "access-slow");
    assert!(
        started.elapsed() >= Duration::from_millis(SLOW_DOWN_BACKOFF_SECS * 1000 - 50),
        "FR-020: slow_down must widen the interval by five seconds, elapsed {:?}",
        started.elapsed()
    );
    assert_eq!(captured_requests(&captured).len(), 3);
}

#[tokio::test]
async fn test_device_flow_failures_leave_a_stored_credential_unchanged() {
    let storage = Storage::open_in_memory().expect("in-memory storage");
    let existing = OpenAiAccountCredential {
        access_token: "stored-access-secret".to_string(),
        refresh_token: "stored-refresh-secret".to_string(),
        id_token: id_token_with_account("stored-acct"),
        account_id: "stored-acct".to_string(),
        expires_at: NOW + 3600,
    };
    let existing_document = existing.to_json().expect("serialize existing credential");
    storage
        .set_provider_auth(OPENAI_ACCOUNT_PROVIDER_ID, &existing_document)
        .expect("store existing credential");
    let stored_before = storage
        .get_provider_auth(OPENAI_ACCOUNT_PROVIDER_ID)
        .expect("read stored credential");

    // Cancelled before the first poll.
    let cancel = DeviceFlowCancel::new();
    cancel.cancel();
    let start = DeviceAuthorizationStart::new(
        "dai",
        "CODE",
        Duration::from_millis(10),
        Duration::from_secs(10),
    );
    let dummy = OpenAiAccountDeviceClient::with_endpoints(
        "http://127.0.0.1:9/usercode",
        "http://127.0.0.1:9/poll",
        "http://127.0.0.1:9/token",
    );
    let err = dummy
        .run_device_authorization(&start, &cancel)
        .await
        .expect_err("cancelled flow fails");
    assert!(err.to_string().contains("cancelled"), "{err:#}");
    assert_eq!(
        storage
            .get_provider_auth(OPENAI_ACCOUNT_PROVIDER_ID)
            .expect("read stored credential"),
        stored_before
    );

    // The code's lifetime elapses before approval.
    let expired_start =
        DeviceAuthorizationStart::new("dai", "CODE", Duration::from_millis(10), Duration::ZERO);
    let err = dummy
        .run_device_authorization(&expired_start, &DeviceFlowCancel::new())
        .await
        .expect_err("lifetime elapse fails");
    assert!(err.to_string().contains("expired"), "{err:#}");
    assert_eq!(
        storage
            .get_provider_auth(OPENAI_ACCOUNT_PROVIDER_ID)
            .expect("read stored credential"),
        stored_before
    );

    // Poll reports the code expired.
    let (base, captured) = spawn_server(vec![MockResponse::json(
        400,
        json!({ "error": "expired_token" }),
    )])
    .await;
    let client = client_for(&base);
    let err = client
        .run_device_authorization(
            &DeviceAuthorizationStart::new(
                "dai",
                "CODE",
                Duration::from_millis(10),
                Duration::from_secs(10),
            ),
            &DeviceFlowCancel::new(),
        )
        .await
        .expect_err("poll expiry fails");
    assert!(err.to_string().contains("expired"), "{err:#}");
    assert_eq!(captured_requests(&captured).len(), 1);
    assert_eq!(
        storage
            .get_provider_auth(OPENAI_ACCOUNT_PROVIDER_ID)
            .expect("read stored credential"),
        stored_before
    );

    // Network failure during the poll.
    let err = dummy
        .run_device_authorization(&start, &DeviceFlowCancel::new())
        .await
        .expect_err("network failure fails");
    let text = format!("{err:#}");
    assert!(text.contains("poll failed"), "{text}");
    assert!(!text.contains("stored-access-secret"));
    assert_eq!(
        storage
            .get_provider_auth(OPENAI_ACCOUNT_PROVIDER_ID)
            .expect("read stored credential"),
        stored_before
    );

    // Exchange failure after approval.
    let (base, captured) = spawn_server(vec![
        MockResponse::json(
            200,
            json!({ "authorization_code": "auth-code", "code_verifier": "verifier" }),
        ),
        MockResponse::json(400, json!({ "error": "invalid_grant" })),
    ])
    .await;
    let client = client_for(&base);
    let err = client
        .run_device_authorization(
            &DeviceAuthorizationStart::new(
                "dai",
                "CODE",
                Duration::from_millis(10),
                Duration::from_secs(10),
            ),
            &DeviceFlowCancel::new(),
        )
        .await
        .expect_err("exchange failure fails");
    assert!(format!("{err:#}").contains("invalid_grant"));
    assert_eq!(captured_requests(&captured).len(), 2);
    assert_eq!(
        storage
            .get_provider_auth(OPENAI_ACCOUNT_PROVIDER_ID)
            .expect("read stored credential"),
        stored_before
    );
}

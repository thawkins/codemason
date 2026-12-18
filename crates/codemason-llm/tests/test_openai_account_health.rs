//! Offline tests for the OpenAI account provider health check (spec `codexauth`
//! FR-021, NFR-003).
//!
//! The check requests the model list with the stored credential inside an
//! eight-second budget and reports the provider unavailable when that request
//! fails. Every HTTP call is served by a scripted loopback `TcpListener`.

use std::sync::{Arc, Mutex};

use codemason_llm::provider::openai_account::{
    OPENAI_ACCOUNT_CODEX_BASE_URL, OPENAI_ACCOUNT_CODEX_CLIENT_VERSION,
    OPENAI_ACCOUNT_CODEX_MODELS_URL, OPENAI_ACCOUNT_HEALTH_TIMEOUT, OPENAI_ACCOUNT_OPENAI_BETA,
    OPENAI_ACCOUNT_ORIGINATOR, check_openai_account_health,
};
use serde_json::json;
use tokio::io::{AsyncReadExt, AsyncWriteExt};
use tokio::net::TcpListener;

fn credential_json() -> String {
    let now = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|elapsed| i64::try_from(elapsed.as_secs()).unwrap_or(i64::MAX))
        .unwrap_or(0);
    json!({
        "access_token": "access-secret",
        "refresh_token": "refresh-secret",
        "id_token": "id-token",
        "account_id": "acct-42",
        "expires_at": now + 3600
    })
    .to_string()
}

#[derive(Debug, Clone)]
struct CapturedRequest {
    method: String,
    path: String,
    headers: String,
}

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
        let headers = String::from_utf8_lossy(&buf[..pos]).into_owned();
        let first_line = headers.lines().next().unwrap_or_default();
        let mut parts = first_line.split_whitespace();
        let method = parts.next().unwrap_or_default().to_string();
        let path = parts.next().unwrap_or_default().to_string();
        return Some(CapturedRequest {
            method,
            path,
            headers,
        });
    }
}

async fn spawn_server(
    status: u16,
    body: &'static str,
) -> (String, Arc<Mutex<Vec<CapturedRequest>>>) {
    let listener = TcpListener::bind("127.0.0.1:0").await.expect("bind");
    let addr = listener.local_addr().expect("addr");
    let captured = Arc::new(Mutex::new(Vec::new()));
    let captured_server = Arc::clone(&captured);
    tokio::spawn(async move {
        let Ok((mut socket, _)) = listener.accept().await else {
            return;
        };
        if let Some(request) = read_request(&mut socket).await {
            captured_server.lock().expect("capture lock").push(request);
        }
        let reply = format!(
            "HTTP/1.1 {status} X\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}",
            body.len()
        );
        let _ = socket.write_all(reply.as_bytes()).await;
        let _ = socket.shutdown().await;
    });
    (format!("http://{addr}"), captured)
}

fn header(request: &CapturedRequest, name: &str) -> Option<String> {
    request.headers.lines().find_map(|line| {
        let (key, value) = line.split_once(':')?;
        key.eq_ignore_ascii_case(name)
            .then(|| value.trim().to_string())
    })
}

#[test]
fn test_openai_account_health_constants_and_timeout() {
    assert_eq!(
        OPENAI_ACCOUNT_CODEX_MODELS_URL,
        "https://chatgpt.com/backend-api/codex/models"
    );
    assert_eq!(
        OPENAI_ACCOUNT_CODEX_MODELS_URL,
        format!("{OPENAI_ACCOUNT_CODEX_BASE_URL}/models")
    );
    assert_eq!(OPENAI_ACCOUNT_HEALTH_TIMEOUT.as_secs(), 8);
}

#[tokio::test]
async fn test_openai_account_health_requests_the_model_list_with_account_headers() {
    let (base, captured) = spawn_server(200, r#"{"data":[]}"#).await;
    let document = credential_json();
    let base_url = format!("{base}/backend-api/codex");
    assert!(
        check_openai_account_health(Some(&document), Some(&base_url)).await,
        "HTTP 200 model list must report available"
    );

    let requests = captured.lock().expect("capture lock").clone();
    assert_eq!(requests.len(), 1);
    assert_eq!(requests[0].method, "GET");
    assert_eq!(
        requests[0].path,
        format!("/backend-api/codex/models?client_version={OPENAI_ACCOUNT_CODEX_CLIENT_VERSION}")
    );
    assert_eq!(
        header(&requests[0], "authorization").as_deref(),
        Some("Bearer access-secret")
    );
    assert_eq!(
        header(&requests[0], "chatgpt-account-id").as_deref(),
        Some("acct-42")
    );
    assert_eq!(
        header(&requests[0], "openai-beta").as_deref(),
        Some(OPENAI_ACCOUNT_OPENAI_BETA)
    );
    assert_eq!(
        header(&requests[0], "originator").as_deref(),
        Some(OPENAI_ACCOUNT_ORIGINATOR)
    );
}

#[tokio::test]
async fn test_openai_account_health_reports_unavailable_when_the_model_list_fails() {
    let (base, _captured) = spawn_server(401, r#"{"error":"unauthorized"}"#).await;
    let document = credential_json();
    let base_url = format!("{base}/backend-api/codex");
    assert!(
        !check_openai_account_health(Some(&document), Some(&base_url)).await,
        "a non-success status must report unavailable"
    );

    // A malformed stored document is a failed resolution, not a panic.
    assert!(!check_openai_account_health(Some("not-a-credential"), Some(&base_url)).await);
}

#[tokio::test]
async fn test_openai_account_health_network_failure_reports_unavailable() {
    // Port 9 is closed on loopback: the request fails without leaving the host.
    assert!(
        !check_openai_account_health(
            Some(&credential_json()),
            Some("http://127.0.0.1:9/backend-api/codex"),
        )
        .await
    );
}

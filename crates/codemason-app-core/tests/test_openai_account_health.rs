//! Provider health-check coverage for `openai_account` (spec `codexauth`
//! FR-021, NFR-003).
//!
//! Drives `App::check_provider_health` against a loopback model-list server:
//! the configured provider's health latch moves from unknown (0) to available
//! (1) on a successful model list and to unavailable (2) when the check fails.

#![allow(unsafe_code)]
#![allow(clippy::await_holding_lock)]

use std::sync::atomic::Ordering;
use std::sync::{Arc, Mutex};
use std::time::Duration;

use codemason_app_core::app::App;
use codemason_app_core::app::{ConfiguredProvider, ProviderSource};
use serde_json::json;
use tokio::io::{AsyncReadExt, AsyncWriteExt};
use tokio::net::TcpListener;

#[path = "slash_support/mod.rs"]
mod slash_support;
#[path = "support/mod.rs"]
mod support;

fn isolated(
    config: &str,
) -> (
    std::sync::MutexGuard<'static, ()>,
    slash_support::EnvGuard,
    tempfile::TempDir,
    App,
) {
    let (guard, env, temp) = slash_support::enter_project(config);
    let app = slash_support::app_with_session();
    (guard, env, temp, app)
}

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

/// Bind a loopback server that answers one model-list request with `status`
/// and captures its request line and headers.
async fn spawn_models_server(status: u16) -> (String, Arc<Mutex<String>>) {
    let listener = TcpListener::bind("127.0.0.1:0").await.expect("bind");
    let addr = listener.local_addr().expect("addr");
    let captured = Arc::new(Mutex::new(String::new()));
    let captured_server = Arc::clone(&captured);
    tokio::spawn(async move {
        let Ok((mut socket, _)) = listener.accept().await else {
            return;
        };
        let mut raw = Vec::new();
        let mut chunk = [0_u8; 4096];
        loop {
            let n = socket.read(&mut chunk).await.unwrap_or(0);
            if n == 0 {
                break;
            }
            raw.extend_from_slice(&chunk[..n]);
            if raw.windows(4).any(|window| window == b"\r\n\r\n") {
                break;
            }
        }
        *captured_server.lock().expect("capture lock") = String::from_utf8_lossy(&raw).into_owned();
        let body = r#"{"data":[]}"#;
        let reply = format!(
            "HTTP/1.1 {status} X\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}",
            body.len()
        );
        let _ = socket.write_all(reply.as_bytes()).await;
        let _ = socket.shutdown().await;
    });
    (format!("http://{addr}"), captured)
}

fn configure_openai_account(app: &mut App, base_url: &str) {
    app.configured_provider = Some(ConfiguredProvider {
        id: "openai_account".to_string(),
        name: "OpenAI Account (ChatGPT)".to_string(),
        source: ProviderSource::Database,
    });
    app.session.selected_model = Some("openai_account/gpt-5.1-codex".to_string());
    app.storage
        .set_provider_auth("openai_account", &credential_json())
        .expect("store credential");
    app.storage
        .set_setting("openai_account_api_base", base_url)
        .expect("store base URL override");
}

async fn wait_for_health(app: &App) -> u8 {
    for _ in 0..200 {
        let state = app.session.provider_health.load(Ordering::Relaxed);
        if state != 0 {
            return state;
        }
        tokio::time::sleep(Duration::from_millis(10)).await;
    }
    app.session.provider_health.load(Ordering::Relaxed)
}

fn project_config() -> &'static str {
    r#"{ "defaultAgent": "general" }"#
}

#[tokio::test]
async fn test_openai_account_health_check_marks_provider_available() {
    let (base, captured) = spawn_models_server(200).await;
    let (_guard, _env, _temp, mut app) = isolated(project_config());
    configure_openai_account(&mut app, &format!("{base}/backend-api/codex"));

    app.check_provider_health();
    let state = wait_for_health(&app).await;
    assert_eq!(state, 1, "a successful model list must report available");
    assert_eq!(app.provider_health_status(), Some(true));

    let request = captured.lock().expect("capture lock").to_ascii_lowercase();
    assert!(
        request.starts_with("get /backend-api/codex/models?client_version="),
        "health check must request the model list: {request}"
    );
    assert!(
        request.contains("authorization: bearer access-secret"),
        "stored access token must be sent: {request}"
    );
    assert!(
        request.contains("chatgpt-account-id: acct-42"),
        "stored account id must be sent: {request}"
    );
}

#[tokio::test]
async fn test_openai_account_health_check_marks_provider_unavailable_on_failure() {
    let (base, _captured) = spawn_models_server(401).await;
    let (_guard, _env, _temp, mut app) = isolated(project_config());
    configure_openai_account(&mut app, &format!("{base}/backend-api/codex"));

    app.check_provider_health();
    let state = wait_for_health(&app).await;
    assert_eq!(
        state, 2,
        "a failed model list must report the provider unavailable"
    );
    assert_eq!(app.provider_health_status(), Some(false));
}

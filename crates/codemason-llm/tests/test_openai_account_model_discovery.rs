//! Offline tests for OpenAI account model discovery (spec `codexauth`
//! FR-015, FR-016, FR-021).
//!
//! Every HTTP call is served by a scripted loopback `TcpListener`; no request
//! reaches OpenAI.

#![allow(clippy::await_holding_lock)]

use std::sync::{Arc, Mutex};

use codemason_llm::Provider;
use codemason_llm::provider::openai_account::{
    OPENAI_ACCOUNT_CODEX_CLIENT_VERSION, OPENAI_ACCOUNT_CODEX_MODELS_URL,
    OPENAI_ACCOUNT_OPENAI_BETA, OPENAI_ACCOUNT_ORIGINATOR, OPENAI_ACCOUNT_PROVIDER_ID,
    OpenAiAccountCredential, OpenAiAccountProvider, discover_openai_account_models,
    openai_account_fallback_models, parse_openai_account_models,
};
use codemason_storage::Storage;
use codemason_types::thinking::ThinkingLevel;
use serde_json::{Value, json};
use tokio::io::{AsyncReadExt, AsyncWriteExt};
use tokio::net::TcpListener;

fn now_unix() -> i64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|elapsed| i64::try_from(elapsed.as_secs()).unwrap_or(i64::MAX))
        .unwrap_or(0)
}

fn credential() -> OpenAiAccountCredential {
    OpenAiAccountCredential {
        access_token: "access-secret".to_string(),
        refresh_token: "refresh-secret".to_string(),
        id_token: "id-token".to_string(),
        account_id: "acct-42".to_string(),
        expires_at: now_unix() + 3600,
    }
}

fn credential_json() -> String {
    credential().to_json().expect("serialize credential")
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

fn sample_payload() -> Value {
    json!({
        "models": [
            {
                "slug": "gpt-5.1-codex",
                "display_name": "GPT-5.1 Codex",
                "supported_in_api": true,
                "visibility": "list",
                "priority": 2,
                "context_window": 272_000,
                "max_output_tokens": 128_000,
                "supported_reasoning_levels": [
                    {"effort": "low"},
                    {"effort": "medium"},
                    {"effort": "high"}
                ]
            },
            {
                "slug": "hidden-model",
                "display_name": "Hidden",
                "supported_in_api": true,
                "visibility": "hide",
                "priority": 0,
                "context_window": 999
            },
            {
                "slug": "not-in-api",
                "display_name": "Not in API",
                "supported_in_api": false,
                "visibility": "list",
                "priority": 0
            },
            {
                "slug": "gpt-5-codex",
                "display_name": "GPT-5 Codex",
                "supported_in_api": true,
                "visibility": "list",
                "priority": 1,
                "context_window": 200_000,
                "supported_reasoning_levels": ["minimal", "high"]
            },
            {
                "slug": "gpt-5.1-codex-mini",
                "supported_in_api": true,
                "visibility": "list",
                "priority": 2,
                "context_window": 128_000
            }
        ]
    })
}

#[test]
fn test_openai_account_models_constant_matches_base() {
    assert_eq!(
        OPENAI_ACCOUNT_CODEX_MODELS_URL,
        "https://chatgpt.com/backend-api/codex/models"
    );
}

#[tokio::test]
async fn test_model_discovery_filters_orders_and_maps_models() {
    let payload = sample_payload().to_string();
    let leaked: &'static str = Box::leak(payload.into_boxed_str());
    let (base, captured) = spawn_server(200, leaked).await;
    let base_url = format!("{base}/backend-api/codex");

    let models = discover_openai_account_models(&credential(), Some(&base_url)).await;
    let ids: Vec<&str> = models.iter().map(|model| model.id.as_str()).collect();
    assert_eq!(
        ids,
        vec!["gpt-5-codex", "gpt-5.1-codex", "gpt-5.1-codex-mini"],
        "FR-015: filtered to visible API models, ordered by priority"
    );
    assert!(
        models.iter().all(|model| !model.capabilities.vision),
        "the shared Responses encoder cannot carry images, so models must not declare vision"
    );

    let codex = &models[0];
    assert_eq!(codex.context_window, 200_000);
    assert_eq!(
        codex.capabilities.thinking_levels,
        vec![ThinkingLevel::Off, ThinkingLevel::High],
        "FR-016: supported_reasoning_levels map onto thinking levels"
    );

    let latest = &models[1];
    assert_eq!(latest.name, "GPT-5.1 Codex");
    assert_eq!(latest.context_window, 272_000);
    assert_eq!(latest.max_output, Some(128_000));
    assert_eq!(
        latest.capabilities.thinking_levels,
        vec![
            ThinkingLevel::Low,
            ThinkingLevel::Medium,
            ThinkingLevel::High
        ]
    );

    let mini = &models[2];
    assert_eq!(
        mini.name, "gpt-5.1-codex-mini",
        "display name falls back to id"
    );
    assert!(
        mini.capabilities
            .thinking_levels
            .contains(&ThinkingLevel::High),
        "undeclared reasoning levels fall back to the model's standard levels"
    );

    let requests = captured.lock().expect("capture lock").clone();
    assert_eq!(requests.len(), 1);
    assert_eq!(requests[0].method, "GET");
    assert_eq!(
        requests[0].path,
        format!("/backend-api/codex/models?client_version={OPENAI_ACCOUNT_CODEX_CLIENT_VERSION}"),
        "the Codex backend prunes the catalog by client_version"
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
async fn test_model_discovery_falls_back_on_http_failure_and_malformed_payload() {
    let (base, _captured) = spawn_server(401, r#"{"error":"unauthorized"}"#).await;
    let base_url = format!("{base}/backend-api/codex");
    let models = discover_openai_account_models(&credential(), Some(&base_url)).await;
    assert_eq!(
        models.len(),
        openai_account_fallback_models().len(),
        "FR-015: an HTTP failure yields the built-in catalog"
    );
    assert!(models.iter().any(|model| model.id == "gpt-6.3-astra"));

    let (base, _captured) = spawn_server(200, r#"{"not_models":true}"#).await;
    let base_url = format!("{base}/backend-api/codex");
    let models = discover_openai_account_models(&credential(), Some(&base_url)).await;
    assert_eq!(
        models.len(),
        openai_account_fallback_models().len(),
        "FR-015: a malformed payload yields the built-in catalog"
    );

    let empty = parse_openai_account_models(&json!({"models": []})).expect("empty is valid");
    assert!(empty.is_empty());
    assert!(parse_openai_account_models(&json!({"not_models": true})).is_err());
}

#[tokio::test]
async fn test_provider_default_models_and_discover_without_storage_use_the_fallback_catalog() {
    let provider = OpenAiAccountProvider::new();
    let defaults = provider.default_models();
    assert!(
        !defaults.is_empty(),
        "FR-015: the fallback catalog is never empty"
    );
    assert!(
        defaults
            .iter()
            .all(|model| model.provider_id == OPENAI_ACCOUNT_PROVIDER_ID)
    );
    assert!(
        defaults.iter().all(|model| !model.capabilities.vision),
        "fallback models must not declare vision while the Responses encoder refuses images"
    );
    assert!(defaults.iter().any(|model| model.id == "gpt-6.3-astra"));

    let discovered = provider
        .discover_models()
        .await
        .expect("discovery without a stored credential falls back");
    assert_eq!(discovered.len(), defaults.len());
}

#[tokio::test]
async fn test_provider_discover_models_uses_stored_credential_and_base_url_setting() {
    let payload = json!({
        "models": [{
            "slug": "gpt-5.2-codex",
            "display_name": "GPT-5.2 Codex",
            "supported_in_api": true,
            "visibility": "list",
            "priority": 0,
            "context_window": 300_000,
            "supported_reasoning_levels": ["low", "high"]
        }]
    })
    .to_string();
    let leaked: &'static str = Box::leak(payload.into_boxed_str());
    let (base, captured) = spawn_server(200, leaked).await;
    let base_url = format!("{base}/backend-api/codex");

    let storage = Arc::new(Storage::open_in_memory().expect("in-memory storage"));
    storage
        .set_provider_auth(OPENAI_ACCOUNT_PROVIDER_ID, &credential_json())
        .expect("store credential");
    storage
        .set_setting("openai_account_api_base", &base_url)
        .expect("store base URL override");

    let provider = OpenAiAccountProvider::new();
    provider.set_storage(Arc::clone(&storage));

    let models = provider
        .discover_models()
        .await
        .expect("discovery succeeds");
    assert_eq!(models.len(), 1);
    assert_eq!(models[0].id, "gpt-5.2-codex");
    assert_eq!(models[0].context_window, 300_000);

    let requests = captured.lock().expect("capture lock").clone();
    assert_eq!(requests.len(), 1);
    assert_eq!(
        requests[0].path,
        format!("/backend-api/codex/models?client_version={OPENAI_ACCOUNT_CODEX_CLIENT_VERSION}")
    );
    assert_eq!(
        header(&requests[0], "authorization").as_deref(),
        Some("Bearer access-secret")
    );
}

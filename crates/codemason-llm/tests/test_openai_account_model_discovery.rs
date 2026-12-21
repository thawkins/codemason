//! Offline tests for OpenAI account model discovery (spec `codexauth`
//! FR-015, FR-016, FR-021).
//!
//! Every HTTP call is served by a scripted loopback `TcpListener`; no request
//! reaches OpenAI.

#![allow(clippy::await_holding_lock)]
#![allow(unsafe_code)]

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

/// Restores `CODEX_HOME` when the test ends, including on panic.
struct CodexHomeRestore(Option<std::ffi::OsString>);

impl Drop for CodexHomeRestore {
    fn drop(&mut self) {
        match self.0.take() {
            // SAFETY: the owning test holds the crate-wide env lock for its whole body.
            Some(value) => unsafe { std::env::set_var("CODEX_HOME", value) },
            // SAFETY: the owning test holds the crate-wide env lock for its whole body.
            None => unsafe { std::env::remove_var("CODEX_HOME") },
        }
    }
}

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
                "max_context_window": 400_000,
                "max_output_tokens": 128_000,
                "input_modalities": ["text", "image"],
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
                "input_modalities": ["text", "image"],
                "supported_reasoning_levels": ["minimal", "high"]
            },
            {
                "slug": "gpt-5.1-codex-mini",
                "supported_in_api": true,
                "visibility": "list",
                "priority": 2,
                "context_window": 128_000,
                "input_modalities": ["text", "image"]

            }
        ]
    })
}

#[test]
fn test_parse_account_models_sets_vision_from_input_modalities() {
    let payload = json!({
        "models": [
            {
                "slug": "vision-model",
                "supported_in_api": true,
                "visibility": "list",
                "context_window": 1000,
                "input_modalities": ["text", "image"]
            },
            {
                "slug": "text-only-model",
                "supported_in_api": true,
                "visibility": "list",
                "context_window": 1000,
                "input_modalities": ["text"]
            },
            {
                "slug": "undeclared-model",
                "supported_in_api": true,
                "visibility": "list",
                "context_window": 1000
            }
        ]
    });
    let models = parse_openai_account_models(&payload).expect("payload parses");
    let vision = |id: &str| {
        models
            .iter()
            .find(|model| model.id == id)
            .unwrap_or_else(|| panic!("missing model {id}"))
            .capabilities
            .vision
    };
    assert!(
        vision("vision-model"),
        "image in input_modalities means vision"
    );
    assert!(
        !vision("text-only-model"),
        "text-only input means no vision"
    );
    assert!(
        vision("undeclared-model"),
        "absent input_modalities keeps the fallback catalogue's vision"
    );
}

#[test]
fn test_fallback_catalog_gpt_5_6_carries_no_advertised_maximum() {
    let models = openai_account_fallback_models();
    for id in ["gpt-5.6-sol", "gpt-5.6-terra", "gpt-5.6-luna"] {
        let model = models
            .iter()
            .find(|model| model.id == id)
            .unwrap_or_else(|| panic!("{id} is in the fallback catalog"));
        assert_eq!(model.context_window, 272_000);
        assert_eq!(
            model.max_context_window, None,
            "{id}: no advertised maximum is recorded until live discovery reports one"
        );
        assert_eq!(model.display_context_window(), 272_000);
    }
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
        models.iter().all(|model| model.capabilities.vision),
        "the Responses encoder carries image parts and the catalog lists image input, so models declare vision"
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
    assert_eq!(
        latest.context_window, 272_000,
        "the runtime budget stays the Codex context_window"
    );
    assert_eq!(
        latest.max_context_window,
        Some(400_000),
        "the Codex max_context_window is carried separately"
    );
    assert_eq!(
        latest.display_context_window(),
        400_000,
        "display surfaces show the advertised maximum, not the runtime budget"
    );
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
    // Without stored storage the provider falls back to the importable Codex CLI
    // sign-in, so a developer's real `~/.codex/auth.json` would turn this into a
    // live request. Point CODEX_HOME at an empty scratch dir for the test.
    let _env = crate::global_env_lock();
    let codex_home = std::path::Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("../../target/temp/openai-account-discovery-no-codex-home");
    std::fs::create_dir_all(&codex_home).expect("create scratch CODEX_HOME");
    let previous = std::env::var_os("CODEX_HOME");
    // SAFETY: the crate-wide env lock is held until the end of the test body.
    unsafe { std::env::set_var("CODEX_HOME", &codex_home) };
    let _restore = CodexHomeRestore(previous);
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
        defaults.iter().all(|model| model.capabilities.vision),
        "fallback models accept images and the Responses encoder carries input_image parts"
    );
    assert!(defaults.iter().any(|model| model.id == "gpt-6.3-astra"));

    let discovered = provider
        .discover_models()
        .await
        .expect("discovery without a stored credential falls back");
    assert_eq!(discovered.len(), defaults.len());
}

#[test]
fn test_fallback_catalog_advertises_the_codex_max_context_window() {
    let models = openai_account_fallback_models();
    let astra = models
        .iter()
        .find(|model| model.id == "gpt-6.3-astra")
        .expect("gpt-6.3-astra is in the fallback catalog");
    assert_eq!(
        astra.context_window, 272_000,
        "the runtime budget is the Codex catalog's context_window"
    );
    assert_eq!(
        astra.max_context_window,
        Some(872_000),
        "the advertised maximum is the Codex catalog's max_context_window"
    );
    assert_eq!(
        astra.display_context_window(),
        872_000,
        "display surfaces show 872K, not the 272K runtime budget"
    );

    let sol = models
        .iter()
        .find(|model| model.id == "gpt-6.2-sol")
        .expect("gpt-6.2-sol is in the fallback catalog");
    assert_eq!(sol.context_window, 500_000);
    assert_eq!(sol.display_context_window(), 872_000);

    let legacy = models
        .iter()
        .find(|model| model.id == "gpt-5.5")
        .expect("gpt-5.5 is in the fallback catalog");
    assert_eq!(legacy.context_window, 272_000, "gpt-5.5 reports one window");
    assert_eq!(legacy.max_context_window, None);
    assert_eq!(legacy.display_context_window(), 272_000);
}

#[test]
fn test_model_discovery_falls_back_to_max_context_window_for_the_runtime_budget() {
    let payload = json!({
        "models": [{
            "slug": "gpt-6.3-astra",
            "display_name": "GPT-6.3-Astra",
            "supported_in_api": true,
            "visibility": "list",
            "priority": 1,
            "max_context_window": 872_000
        }]
    });
    let models = parse_openai_account_models(&payload).expect("parse payload");
    assert_eq!(models.len(), 1);
    assert_eq!(
        models[0].context_window, 872_000,
        "without context_window, Codex resolves max_context_window as the window"
    );
    assert_eq!(models[0].max_context_window, Some(872_000));
    assert_eq!(models[0].display_context_window(), 872_000);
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

//! Credential-resolution tests for the `openai_account` provider
//! (spec `codexauth` FR-007, FR-009, FR-014).
//!
//! Covers:
//! - `send_one_shot`'s credential resolver returning the stored document whole,
//! - the not-configured guidance naming `/provider` and `openai_account`,
//! - the processor's turn path reaching `create_client` with a stored document
//!   and failing at credential resolution when none exists.

#![allow(unsafe_code)]
#![allow(clippy::await_holding_lock)]

use std::collections::HashMap;
use std::ffi::OsString;
use std::pin::Pin;
use std::sync::{Arc, Mutex};

use anyhow::Result;
use codemason_agent::agent::{AgentInfo, ModelRef};
use codemason_agent::event::EventBus;
use codemason_agent::llm::{ChatRequest, LlmClient, LlmFinishReason, StreamEvent};
use codemason_agent::permission::PermissionChecker;
use codemason_agent::provider::{ModelInfo, Provider, ProviderRegistry};
use codemason_agent::send_one_shot;
use codemason_agent::session::SessionManager;
use codemason_agent::session::processor::SessionProcessor;
use codemason_agent::storage::Storage;
use codemason_agent::tool;
use codemason_config::Config as CodemasonConfig;
use futures::stream;
use serde_json::{Value, json};
use tokio::io::{AsyncReadExt, AsyncWriteExt};
use tokio::net::TcpListener;

#[path = "support/processor_fixture.rs"]
mod processor_fixture;

const PROVIDER_ID: &str = "openai_account";

fn credential_document(access: &str, account: &str, expires_at: i64) -> String {
    json!({
        "access_token": access,
        "refresh_token": "refresh-value",
        "id_token": "id-token-value",
        "account_id": account,
        "expires_at": expires_at
    })
    .to_string()
}

fn future_document() -> String {
    let now = codemason_llm::provider::openai_account::now_unix_secs();
    credential_document("access-value", "acct-1", now + 3600)
}

/// Removes `CODEX_HOME` (or points it at `dir`) for the test's duration.
struct CodexHomeGuard {
    previous: Option<OsString>,
}

impl CodexHomeGuard {
    fn point_at(dir: &std::path::Path) -> Self {
        let previous = std::env::var_os("CODEX_HOME");
        // SAFETY: process-global mutation, serialised by the crate-wide env lock.
        unsafe { std::env::set_var("CODEX_HOME", dir) };
        Self { previous }
    }
}

impl Drop for CodexHomeGuard {
    fn drop(&mut self) {
        // SAFETY: restoring the value captured while the env lock is held.
        unsafe {
            match self.previous.take() {
                Some(value) => std::env::set_var("CODEX_HOME", value),
                None => std::env::remove_var("CODEX_HOME"),
            }
        }
    }
}

// -- send_one_shot credential resolution -----------------------------------

struct CaptureProvider {
    captured: Arc<Mutex<Vec<(String, Option<String>)>>>,
}

#[async_trait::async_trait]
impl Provider for CaptureProvider {
    fn id(&self) -> &str {
        PROVIDER_ID
    }

    fn name(&self) -> &'static str {
        "OpenAI Account (ChatGPT)"
    }

    fn default_models(&self) -> Vec<ModelInfo> {
        Vec::new()
    }

    fn as_any_static(&self) -> &(dyn std::any::Any + 'static) {
        self
    }

    async fn create_client(
        &self,
        api_key: &str,
        base_url: Option<&str>,
        _options: &HashMap<String, Value>,
    ) -> Result<Box<dyn LlmClient>> {
        self.captured
            .lock()
            .expect("capture lock")
            .push((api_key.to_string(), base_url.map(str::to_string)));
        Ok(Box::new(CaptureClient))
    }
}

struct CaptureClient;

#[async_trait::async_trait]
impl LlmClient for CaptureClient {
    async fn chat(
        &self,
        _request: ChatRequest,
    ) -> Result<Pin<Box<dyn futures::Stream<Item = StreamEvent> + Send>>> {
        Ok(Box::pin(stream::iter([
            StreamEvent::TextDelta {
                text: "ok".to_string(),
            },
            StreamEvent::Finish {
                reason: LlmFinishReason::Stop,
            },
        ])))
    }
}

fn model() -> ModelRef {
    ModelRef {
        provider_id: PROVIDER_ID.to_string(),
        model_id: "gpt-5.1-codex".to_string(),
    }
}

#[tokio::test]
async fn test_one_shot_returns_the_stored_openai_account_document_whole() {
    let storage = Arc::new(Storage::open_in_memory().expect("in-memory storage"));
    let document = future_document();
    storage
        .set_provider_auth(PROVIDER_ID, &document)
        .expect("store credential");

    let captured = Arc::new(Mutex::new(Vec::new()));
    let mut registry = ProviderRegistry::new();
    registry.register(Box::new(CaptureProvider {
        captured: Arc::clone(&captured),
    }));

    let reply = send_one_shot(
        Arc::new(registry),
        Some(storage),
        model(),
        None,
        "hello".to_string(),
        None,
    )
    .await
    .expect("stored document resolves and dispatches");
    assert_eq!(reply, "ok");

    let calls = captured.lock().expect("capture lock").clone();
    assert_eq!(calls.len(), 1);
    assert_eq!(
        calls[0].0, document,
        "FR-007: the stored document is returned whole (access token and account id)"
    );
}

#[tokio::test]
async fn test_one_shot_not_configured_names_provider_and_command() {
    let _env_guard = crate::global_env_lock();
    let tmp = crate::test_temp_dir().expect("temp dir");
    let _codex_home = CodexHomeGuard::point_at(tmp.path());

    // Register the provider so dispatch reaches credential resolution rather
    // than failing on an unknown provider.
    let mut registry = ProviderRegistry::new();
    registry.register(Box::new(CaptureProvider {
        captured: Arc::new(Mutex::new(Vec::new())),
    }));
    let err = send_one_shot(
        Arc::new(registry),
        None,
        model(),
        None,
        "hello".to_string(),
        None,
    )
    .await
    .expect_err("no credential must fail resolution");
    let text = format!("{err:#}");
    assert!(text.contains("/provider"), "error names /provider: {text}");
    assert!(
        text.contains(PROVIDER_ID),
        "error names the provider: {text}"
    );
}

// -- processor turn path ---------------------------------------------------

fn make_processor(storage: Arc<Storage>, base_url: Option<&str>) -> SessionProcessor {
    let event_bus = Arc::new(EventBus::new(64));
    let session_manager = Arc::new(SessionManager::new(storage, event_bus.clone()));
    let config_json = match base_url {
        Some(base) => json!({
            "provider": {
                "openai_account": {
                    "api": { "base_url": base }
                }
            }
        }),
        None => json!({}),
    };
    let config: CodemasonConfig = serde_json::from_value(config_json).expect("valid config JSON");
    processor_fixture::processor(
        session_manager,
        Arc::new(codemason_agent::provider::create_default_registry()),
        Arc::new(tool::create_default_registry()),
        Arc::new(parking_lot::RwLock::new(PermissionChecker::new(vec![]))),
        event_bus,
        Some(config),
    )
}

fn account_agent() -> AgentInfo {
    let mut agent = AgentInfo::new("general", "General agent");
    agent.model = Some(model());
    agent
}

fn working_dir() -> (tempfile::TempDir, std::path::PathBuf) {
    let tmp = crate::test_temp_dir().expect("temp dir");
    let dir = tmp.path().join("project");
    std::fs::create_dir_all(&dir).expect("create project dir");
    (tmp, dir)
}

async fn spawn_sse_server(body: String) -> (String, Arc<Mutex<String>>) {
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
            if let Some(pos) = raw.windows(4).position(|w| w == b"\r\n\r\n") {
                let headers = String::from_utf8_lossy(&raw[..pos]).to_ascii_lowercase();
                let content_length = headers
                    .lines()
                    .find_map(|line| {
                        let (name, value) = line.split_once(':')?;
                        name.trim()
                            .eq("content-length")
                            .then(|| value.trim().parse::<usize>().ok())
                            .flatten()
                    })
                    .unwrap_or(0);
                if raw.len() >= pos + 4 + content_length {
                    break;
                }
            }
        }
        *captured_server.lock().expect("capture lock") = String::from_utf8_lossy(&raw).into_owned();
        let response = format!(
            "HTTP/1.1 200 OK\r\nContent-Type: text/event-stream\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}",
            body.len()
        );
        let _ = socket.write_all(response.as_bytes()).await;
        let _ = socket.shutdown().await;
    });
    (format!("http://{addr}"), captured)
}

#[tokio::test]
async fn test_processor_resolves_stored_document_and_dispatches_to_client() {
    let storage = Arc::new(Storage::open_in_memory().expect("in-memory storage"));
    let document = future_document();
    storage
        .set_provider_auth(PROVIDER_ID, &document)
        .expect("store credential");
    let sse = "data: {\"type\":\"response.output_text.delta\",\"delta\":\"ok\"}\n\n\
               data: {\"type\":\"response.completed\",\"response\":{}}\n\n";
    let (base, captured) = spawn_sse_server(sse.to_string()).await;
    let processor = make_processor(storage, Some(&format!("{base}/backend-api/codex")));
    let (_tmp, dir) = working_dir();
    let session = processor
        .session_manager
        .create_session(dir)
        .expect("create session");

    let reply = processor
        .process_message(
            &session.id,
            "hi",
            &account_agent(),
            Arc::new(std::sync::atomic::AtomicBool::new(false)),
        )
        .await
        .expect("the stored credential drives a real Codex request");
    assert_eq!(reply.text_content(), "ok");

    let request = captured.lock().expect("capture lock").to_ascii_lowercase();
    assert!(
        request.contains("authorization: bearer access-value"),
        "stored access token must reach the Codex endpoint: {request}"
    );
    assert!(
        request.contains("chatgpt-account-id: acct-1"),
        "stored account id must reach the Codex endpoint: {request}"
    );
    assert!(
        request.contains("\"store\":false"),
        "request body must set store to false: {request}"
    );
}

#[tokio::test]
async fn test_processor_not_configured_names_provider_and_command() {
    let _env_guard = crate::global_env_lock();
    let tmp = crate::test_temp_dir().expect("temp dir");
    let _codex_home = CodexHomeGuard::point_at(tmp.path());

    let storage = Arc::new(Storage::open_in_memory().expect("in-memory storage"));
    let processor = make_processor(storage, None);
    let (_tmp, dir) = working_dir();
    let session = processor
        .session_manager
        .create_session(dir)
        .expect("create session");

    let err = processor
        .process_message(
            &session.id,
            "hi",
            &account_agent(),
            Arc::new(std::sync::atomic::AtomicBool::new(false)),
        )
        .await
        .expect_err("no stored or Codex credential must fail");
    let text = format!("{err:#}");
    assert!(text.contains("/provider"), "error names /provider: {text}");
    assert!(
        text.contains(PROVIDER_ID),
        "error names the provider: {text}"
    );
}

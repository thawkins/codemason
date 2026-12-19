//! App wiring coverage for the OpenAI account provider flow (spec `codexauth`
//! FR-002, FR-004, FR-006, FR-013, FR-017).
//!
//! Drives the provider-setup state machine and the device-flow event handlers
//! through the public `App` surfaces, with the model list served by a scripted
//! loopback `TcpListener`.

#![allow(unsafe_code)]
#![allow(clippy::await_holding_lock)]

use std::ffi::OsString;
use std::sync::{Arc, Mutex};
use std::time::Duration;

use codemason_agent::event::Event;
use codemason_app_core::app::{
    ConfiguredProvider, DeviceFlowKind, PROVIDER_LIST, ProviderSetupStep, ProviderSource,
};
use serde_json::json;
use tokio::io::{AsyncReadExt, AsyncWriteExt};
use tokio::net::TcpListener;

use crate::term_events::{CrosstermAppExt, KeyCode, KeyEvent, KeyModifiers};

#[path = "slash_support/mod.rs"]
mod slash_support;
#[path = "support/mod.rs"]
mod support;

use slash_support::{app_with_session, enter_project};

const MODELS_JSON: &str = r#"{
  "models": [
    {
      "slug": "gpt-5.1-codex",
      "display_name": "GPT-5.1 Codex",
      "supported_in_api": true,
      "visibility": "list",
      "priority": 0,
      "context_window": 272000,
      "max_context_window": 872000,
      "supported_reasoning_levels": ["low", "medium", "high"]
    }
  ]
}"#;

/// A syntactically valid access-token JWT that expires in 2100, so importing
/// it never triggers the refresh path during a test.
const CODEX_ACCESS_TOKEN: &str =
    "eyJhbGciOiJSUzI1NiIsInR5cCI6IkpXVCJ9.eyJleHAiOjQxMDI0NDQ4MDB9.signature";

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

fn write_codex_auth(codex_home: &std::path::Path, auth_mode: &str) -> std::path::PathBuf {
    std::fs::create_dir_all(codex_home).expect("create CODEX_HOME");
    let path = codex_home.join("auth.json");
    let document = json!({
        "auth_mode": auth_mode,
        "tokens": {
            "access_token": CODEX_ACCESS_TOKEN,
            "refresh_token": "codex-refresh-token",
            "id_token": "codex-id-token",
            "account_id": "acct-codex-7"
        }
    });
    std::fs::write(
        &path,
        serde_json::to_vec(&document).expect("serialize auth.json"),
    )
    .expect("write auth.json");
    path
}

fn key(code: KeyCode) -> KeyEvent {
    KeyEvent::new(code, KeyModifiers::NONE)
}

fn isolated() -> (
    std::sync::MutexGuard<'static, ()>,
    slash_support::EnvGuard,
    tempfile::TempDir,
    codemason_app_core::app::App,
) {
    let (guard, env, temp) = enter_project(r#"{ "defaultAgent": "general" }"#);
    let app = app_with_session();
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

fn openai_account_index() -> usize {
    PROVIDER_LIST
        .iter()
        .position(|(pid, _)| *pid == "openai_account")
        .expect("openai_account is in PROVIDER_LIST")
}

/// Bind a loopback server that answers one model-list request with 200.
async fn spawn_models_server() -> (String, Arc<Mutex<String>>) {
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
        let body = MODELS_JSON;
        let reply = format!(
            "HTTP/1.1 200 OK\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}",
            body.len()
        );
        let _ = socket.write_all(reply.as_bytes()).await;
        let _ = socket.shutdown().await;
    });
    (format!("http://{addr}"), captured)
}

async fn wait_for_provider_loading_finished(
    rx: &mut tokio::sync::broadcast::Receiver<Event>,
) -> Event {
    let deadline = tokio::time::Instant::now() + Duration::from_secs(5);
    loop {
        let remaining = deadline.saturating_duration_since(tokio::time::Instant::now());
        let event = tokio::time::timeout(remaining, rx.recv())
            .await
            .expect("provider discovery event within timeout")
            .expect("event bus open");
        if matches!(event, Event::ProviderLoadingFinished { .. }) {
            return event;
        }
    }
}

#[tokio::test]
async fn test_openai_device_flow_start_result_opens_dialog_and_error_shows_failure() {
    let (_guard, _env, _temp, mut app) = isolated();

    app.handle_event(Event::OpenAiDeviceFlowStartResult {
        flow_id: 1,
        user_code: Some("ABCD-1234".to_string()),
        verification_uri: Some("https://auth.openai.com/codex/device".to_string()),
        device_auth_id: Some("device-auth-secret".to_string()),
        interval: Some(5),
        expires_in: Some(900),
        error: None,
    })
    .await;
    match app.provider_setup.as_ref().expect("dialog opened") {
        ProviderSetupStep::DeviceFlowPending {
            flow,
            user_code,
            verification_uri,
            error,
        } => {
            assert_eq!(*flow, DeviceFlowKind::OpenAiAccount);
            assert_eq!(user_code, "ABCD-1234");
            assert_eq!(verification_uri, "https://auth.openai.com/codex/device");
            assert_eq!(*error, None);
        }
        other => panic!("expected DeviceFlowPending, got {other:?}"),
    }
    assert!(
        app.log_entries
            .iter()
            .any(|entry| entry.message.contains("OpenAI account sign-in started")),
        "the flow start is logged"
    );

    app.provider_setup = None;
    app.handle_event(Event::OpenAiDeviceFlowStartResult {
        flow_id: 1,
        user_code: None,
        verification_uri: None,
        device_auth_id: None,
        interval: None,
        expires_in: None,
        error: Some("authorization start failed".to_string()),
    })
    .await;
    match app.provider_setup.as_ref().expect("error dialog") {
        ProviderSetupStep::DeviceFlowPending {
            flow,
            user_code,
            verification_uri,
            error,
        } => {
            assert_eq!(*flow, DeviceFlowKind::OpenAiAccount);
            assert_eq!(user_code, "");
            assert_eq!(verification_uri, "");
            assert_eq!(error.as_deref(), Some("authorization start failed"));
        }
        other => panic!("expected DeviceFlowPending error, got {other:?}"),
    }
}

#[tokio::test]
async fn test_openai_device_flow_pending_cancel_cancels_flow_and_closes_dialog() {
    let (_guard, _env, _temp, mut app) = isolated();
    let cancel = codemason_agent::provider::openai_account::DeviceFlowCancel::new();
    app.openai_account_device_flow = Some(cancel.clone());
    app.provider_setup = Some(ProviderSetupStep::DeviceFlowPending {
        flow: DeviceFlowKind::OpenAiAccount,
        user_code: "ABCD-1234".to_string(),
        verification_uri: "https://auth.openai.com/codex/device".to_string(),
        error: None,
    });

    app.handle_key_event(key(KeyCode::Esc)).await;
    assert!(app.provider_setup.is_none(), "Esc closes the dialog");
    assert!(cancel.is_cancelled(), "FR-003: Esc cancels the poll");

    // The cancellation completion must not reopen a failure dialog.
    app.handle_event(Event::OpenAiDeviceFlowComplete {
        flow_id: 1,
        credential: None,
        error: Some("OpenAI account sign-in was cancelled.".to_string()),
    })
    .await;
    assert!(app.provider_setup.is_none());
    assert!(app.openai_account_device_flow.is_none());
    assert!(
        app.status.to_ascii_lowercase().contains("cancel"),
        "status: {}",
        app.status
    );
}

/// A completion from an older flow must not clear the current flow's cancel
/// handle or overwrite its dialog/credential with stale data.
#[tokio::test]
async fn test_stale_openai_device_flow_events_do_not_touch_a_newer_flow() {
    let (_guard, _env, _temp, mut app) = isolated();
    let newer_cancel = codemason_agent::provider::openai_account::DeviceFlowCancel::new();
    app.openai_account_device_flow = Some(newer_cancel.clone());
    app.openai_account_device_flow_id = Some(2);
    app.provider_setup = Some(ProviderSetupStep::DeviceFlowPending {
        flow: DeviceFlowKind::OpenAiAccount,
        user_code: "NEW-CODE".to_string(),
        verification_uri: "https://auth.openai.com/codex/device".to_string(),
        error: None,
    });

    app.handle_event(Event::OpenAiDeviceFlowStartResult {
        flow_id: 1,
        user_code: Some("OLD-CODE".to_string()),
        verification_uri: Some("https://auth.openai.com/codex/device".to_string()),
        device_auth_id: Some("old-device".to_string()),
        interval: Some(5),
        expires_in: Some(900),
        error: None,
    })
    .await;
    match app.provider_setup.as_ref().expect("newer dialog") {
        ProviderSetupStep::DeviceFlowPending { user_code, .. } => {
            assert_eq!(
                user_code, "NEW-CODE",
                "stale start must not replace the dialog"
            );
        }
        other => panic!("expected DeviceFlowPending, got {other:?}"),
    }

    app.handle_event(Event::OpenAiDeviceFlowComplete {
        flow_id: 1,
        credential: Some(credential_json()),
        error: None,
    })
    .await;
    assert!(
        !newer_cancel.is_cancelled(),
        "stale completion must not cancel the newer flow"
    );
    assert!(
        app.openai_account_device_flow.is_some(),
        "stale completion must not clear the newer cancel handle"
    );
    assert_eq!(app.openai_account_device_flow_id, Some(2));
    assert!(
        matches!(
            app.provider_setup,
            Some(ProviderSetupStep::DeviceFlowPending { ref user_code, .. })
                if user_code == "NEW-CODE"
        ),
        "stale completion must not stomp the newer dialog"
    );
    assert!(
        app.storage
            .get_provider_auth("openai_account")
            .expect("read stored credential")
            .is_none(),
        "stale completion must not store a credential"
    );
}

#[tokio::test]
async fn test_openai_device_flow_complete_failure_keeps_stored_credential() {
    let (_guard, _env, _temp, mut app) = isolated();
    let existing = credential_json();
    app.storage
        .set_provider_auth("openai_account", &existing)
        .expect("seed credential");
    app.provider_setup = Some(ProviderSetupStep::DeviceFlowPending {
        flow: DeviceFlowKind::OpenAiAccount,
        user_code: "ABCD-1234".to_string(),
        verification_uri: "https://auth.openai.com/codex/device".to_string(),
        error: None,
    });

    app.handle_event(Event::OpenAiDeviceFlowComplete {
        flow_id: 1,
        credential: None,
        error: Some("The sign-in code expired.".to_string()),
    })
    .await;

    assert_eq!(
        app.storage
            .get_provider_auth("openai_account")
            .expect("read stored credential"),
        Some(existing),
        "FR-011: a failed flow leaves the stored credential unchanged"
    );
    match app.provider_setup.as_ref().expect("dialog remains") {
        ProviderSetupStep::DeviceFlowPending { error, .. } => {
            assert_eq!(error.as_deref(), Some("The sign-in code expired."));
        }
        other => panic!("expected DeviceFlowPending error, got {other:?}"),
    }
}

#[tokio::test]
async fn test_openai_device_flow_complete_stores_credential_clears_disabled_and_opens_picker() {
    let (base, captured) = spawn_models_server().await;
    let (_guard, _env, _temp, mut app) = isolated();
    app.storage
        .set_setting(
            "openai_account_api_base",
            &format!("{base}/backend-api/codex"),
        )
        .expect("seed base URL");
    app.storage
        .set_setting("provider_openai_account_disabled", "true")
        .expect("seed disabled flag");
    app.provider_setup = Some(ProviderSetupStep::DeviceFlowPending {
        flow: DeviceFlowKind::OpenAiAccount,
        user_code: "ABCD-1234".to_string(),
        verification_uri: "https://auth.openai.com/codex/device".to_string(),
        error: None,
    });
    let document = credential_json();
    let mut rx = app.event_bus.subscribe();

    app.handle_event(Event::OpenAiDeviceFlowComplete {
        flow_id: 1,
        credential: Some(document.clone()),
        error: None,
    })
    .await;

    assert_eq!(
        app.storage
            .get_provider_auth("openai_account")
            .expect("read stored credential"),
        Some(document),
        "FR-004/FR-005: the credential document is stored"
    );
    assert_eq!(
        app.storage
            .get_setting("provider_openai_account_disabled")
            .expect("read disabled flag"),
        None,
        "FR-004: a new sign-in clears the disabled mark"
    );
    assert_eq!(
        app.configured_provider
            .as_ref()
            .map(|provider| provider.id.as_str()),
        Some("openai_account"),
        "the provider is now configured"
    );
    assert!(matches!(
        app.provider_setup,
        Some(ProviderSetupStep::LoadingModels { ref provider_id, .. })
            if provider_id == "openai_account"
    ));

    let event = wait_for_provider_loading_finished(&mut rx).await;
    app.handle_event(event).await;
    match app.provider_setup.as_ref().expect("model picker opened") {
        ProviderSetupStep::SelectModel {
            provider_id,
            models,
            ..
        } => {
            assert_eq!(provider_id, "openai_account");
            let entry = models
                .iter()
                .find(|model| model.id == "gpt-5.1-codex")
                .unwrap_or_else(|| {
                    panic!("FR-006/FR-015: the discovered model is offered: {models:?}")
                });
            assert_eq!(
                entry.context_window, 272_000,
                "the runtime budget stays the Codex context_window"
            );
            assert_eq!(
                entry.max_context_window,
                Some(872_000),
                "the Codex max_context_window reaches the picker"
            );
            assert_eq!(
                entry.display_context_window(),
                872_000,
                "the picker shows the model's advertised maximum"
            );
        }
        other => panic!("expected SelectModel, got {other:?}"),
    }
    // Selecting the model keeps the runtime budget for compaction even though
    // the picker showed the larger advertised maximum.
    app.handle_key_event(key(KeyCode::Enter)).await;
    app.handle_key_event(key(KeyCode::Enter)).await;
    assert_eq!(
        app.session.selected_model_ctx_window,
        Some(272_000),
        "compaction keeps the runtime budget, not the advertised maximum"
    );
    let request = captured.lock().expect("capture lock").clone();
    assert!(
        request.starts_with("GET /backend-api/codex/models?client_version="),
        "model discovery requested the Codex model list: {request}"
    );
    assert!(
        app.log_entries
            .iter()
            .any(|entry| entry.message.contains("OpenAI account authorised")),
        "the credential storage is logged"
    );
}

#[tokio::test]
async fn test_openai_account_offer_codex_import_copies_tokens_without_touching_file() {
    let (base, _captured) = spawn_models_server().await;
    let (_guard, _env, temp, mut app) = isolated();
    let _codex_guard = CodexHomeGuard::capture();
    let codex_home = temp.path().join(".codex");
    // SAFETY: the test holds the crate-wide env lock for its whole body.
    unsafe { std::env::set_var("CODEX_HOME", &codex_home) };
    let codex_path = write_codex_auth(&codex_home, "chatgpt");
    let bytes_before = std::fs::read(&codex_path).expect("read codex auth bytes");
    app.storage
        .set_setting(
            "openai_account_api_base",
            &format!("{base}/backend-api/codex"),
        )
        .expect("seed base URL");
    app.storage
        .set_setting("provider_openai_account_disabled", "true")
        .expect("seed disabled flag");
    app.provider_setup = Some(ProviderSetupStep::SelectProvider {
        selected: openai_account_index(),
        force_key_entry: true,
    });

    app.handle_key_event(key(KeyCode::Enter)).await;
    match app.provider_setup.as_ref().expect("import offer dialog") {
        ProviderSetupStep::OfferCodexImport { path, error } => {
            assert_eq!(path, &codex_path.display().to_string());
            assert_eq!(*error, None);
        }
        other => panic!("expected OfferCodexImport, got {other:?}"),
    }
    assert!(
        app.openai_account_device_flow.is_none(),
        "FR-012: the offer does not start a device code request"
    );

    let mut rx = app.event_bus.subscribe();
    app.handle_key_event(key(KeyCode::Enter)).await;
    let stored = app
        .storage
        .get_provider_auth("openai_account")
        .expect("read stored credential")
        .expect("credential imported");
    let parsed: serde_json::Value = serde_json::from_str(&stored).expect("credential JSON");
    assert_eq!(parsed["access_token"], CODEX_ACCESS_TOKEN);
    assert_eq!(parsed["refresh_token"], "codex-refresh-token");
    assert_eq!(parsed["id_token"], "codex-id-token");
    assert_eq!(parsed["account_id"], "acct-codex-7");
    assert_eq!(
        std::fs::read(&codex_path).expect("read codex auth bytes"),
        bytes_before,
        "FR-012: the Codex CLI auth file is byte-identical after import"
    );
    assert_eq!(
        app.storage
            .get_setting("provider_openai_account_disabled")
            .expect("read disabled flag"),
        None,
        "a successful import clears the disabled mark"
    );
    assert_eq!(
        app.configured_provider
            .as_ref()
            .map(|provider| provider.id.as_str()),
        Some("openai_account")
    );
    assert!(matches!(
        app.provider_setup,
        Some(ProviderSetupStep::LoadingModels { ref provider_id, .. })
            if provider_id == "openai_account"
    ));

    let event = wait_for_provider_loading_finished(&mut rx).await;
    app.handle_event(event).await;
    assert!(
        matches!(
            app.provider_setup,
            Some(ProviderSetupStep::SelectModel { ref provider_id, .. })
                if provider_id == "openai_account"
        ),
        "FR-012: the model picker follows the import: {:?}",
        app.provider_setup
    );
    assert!(
        app.log_entries
            .iter()
            .any(|entry| entry.message.contains("imported from Codex CLI")),
        "the import is logged"
    );
}

#[tokio::test]
async fn test_openai_account_codex_import_missing_file_shows_error_without_storing() {
    let (_guard, _env, temp, mut app) = isolated();
    let missing = temp.path().join("missing-auth.json");
    app.provider_setup = Some(ProviderSetupStep::OfferCodexImport {
        path: missing.display().to_string(),
        error: None,
    });

    app.handle_key_event(key(KeyCode::Enter)).await;
    match app.provider_setup.as_ref().expect("import offer remains") {
        ProviderSetupStep::OfferCodexImport { error, .. } => {
            assert!(
                error
                    .as_deref()
                    .is_some_and(|message| message.contains("no longer available")),
                "the failure is shown in the dialog: {error:?}"
            );
        }
        other => panic!("expected OfferCodexImport error, got {other:?}"),
    }
    assert_eq!(
        app.storage
            .get_provider_auth("openai_account")
            .expect("read credential"),
        None
    );
}

#[tokio::test]
async fn test_select_openai_account_with_stored_credential_skips_device_flow_and_runs_discovery() {
    let (base, captured) = spawn_models_server().await;
    let (_guard, _env, _temp, mut app) = isolated();
    app.storage
        .set_provider_auth("openai_account", &credential_json())
        .expect("seed stored credential");
    app.storage
        .set_setting(
            "openai_account_api_base",
            &format!("{base}/backend-api/codex"),
        )
        .expect("seed base URL");
    app.provider_setup = Some(ProviderSetupStep::SelectProvider {
        selected: openai_account_index(),
        force_key_entry: true,
    });
    let mut rx = app.event_bus.subscribe();

    app.handle_key_event(key(KeyCode::Enter)).await;

    assert!(
        app.openai_account_device_flow.is_none(),
        "FR-013: a stored credential skips device authorization"
    );
    assert!(matches!(
        app.provider_setup,
        Some(ProviderSetupStep::LoadingModels { ref provider_id, .. })
            if provider_id == "openai_account"
    ));

    let event = wait_for_provider_loading_finished(&mut rx).await;
    app.handle_event(event).await;
    match app.provider_setup.as_ref().expect("model picker opened") {
        ProviderSetupStep::SelectModel {
            provider_id,
            models,
            ..
        } => {
            assert_eq!(provider_id, "openai_account");
            assert!(models.iter().any(|model| model.id == "gpt-5.1-codex"));
        }
        other => panic!("expected SelectModel, got {other:?}"),
    }
    let request = captured.lock().expect("capture lock").clone();
    assert!(
        request.starts_with("GET /backend-api/codex/models?client_version="),
        "model discovery requested the Codex model list: {request}"
    );
}

#[tokio::test]
async fn test_reset_openai_account_removes_credential_and_disables_provider() {
    let (_guard, _env, _temp, mut app) = isolated();
    app.storage
        .set_provider_auth("openai_account", &credential_json())
        .expect("seed credential");
    app.storage
        .set_setting("openai_account_api_base", "http://127.0.0.1:1/codex")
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
        "FR-017: reset deletes the stored credential"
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
        None,
        "the provider-specific base URL setting is cleared"
    );
    assert!(app.configured_provider.is_none());
    assert!(app.session.selected_model.is_none());
    assert_eq!(
        app.storage
            .get_setting("selected_model")
            .expect("read selected model"),
        None
    );
    assert!(
        app.status
            .contains("Provider OpenAI Account (ChatGPT) reset"),
        "status: {}",
        app.status
    );
}

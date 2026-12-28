//! GUI coverage for the OpenAI account sign-in dialog and Codex CLI import
//! offer (spec `codexauth` FR-002, FR-012, FR-013).
//!
//! Every test drives the real [`Shell`] frame, so the dialog, app-core's key
//! router and the window clipboard are exercised together.

#![allow(unsafe_code)]

#[path = "support/mod.rs"]
mod support;

use codemason_agent::event::Event;
use codemason_app_core::app::{App, DeviceFlowKind, PROVIDER_LIST, ProviderSetupStep};
use codemason_app_core::log_channel::tui_log_channel;
use codemason_app_core::status_text;
use codemason_gui::Shell;
use codemason_gui::dialogs::model_picker::MODEL_PICKER_TITLE;
use codemason_gui::keys::default_keymap;
use craft_keymap::Platform;
use egui::OutputCommand;
use egui::accesskit::Role;
use egui_kittest::Harness;
use egui_kittest::kittest::Queryable;
use serde_json::json;
use tokio::sync::mpsc::UnboundedSender;

const OPENAI_SIGN_IN_TITLE: &str = "OpenAI account sign in";
const APPROVAL_URL: &str = "https://auth.openai.com/codex/device";
const CODEX_IMPORT_TITLE: &str = "Import Codex CLI sign-in";

/// A syntactically valid access-token JWT that expires in 2100, so importing
/// it never triggers the refresh path during a test.
const CODEX_ACCESS_TOKEN: &str =
    "eyJhbGciOiJSUzI1NiIsInR5cCI6IkpXVCJ9.eyJleHAiOjQxMDI0NDQ4MDB9.signature";

/// A shell over `app` with sources attached, the sender of its agent-event
/// queue, and the runtime driving it.
fn rig(
    configure: impl FnOnce(&mut App),
) -> (
    tokio::runtime::Runtime,
    UnboundedSender<Event>,
    Harness<'static, Shell>,
) {
    let runtime = tokio::runtime::Runtime::new().expect("tokio runtime");
    let app = {
        let _enter = runtime.enter();
        let mut app = support::make_app();
        app.session.session_id = Some("session-openai-account".to_string());
        configure(&mut app);
        app
    };
    let (events_tx, events) = tokio::sync::mpsc::unbounded_channel();
    let (_logs_tx, logs) = tui_log_channel(16);
    let shell = Shell::new(app)
        .with_keymap(default_keymap(Platform::Linux))
        .with_sources(events, logs, runtime.handle().clone());
    let harness = Harness::builder()
        .with_size(egui::vec2(1000.0, 800.0))
        .build_ui_state(|ui, shell: &mut Shell| shell.update(ui), shell);
    (runtime, events_tx, harness)
}

fn approval_step(flow: DeviceFlowKind) -> ProviderSetupStep {
    ProviderSetupStep::DeviceFlowPending {
        flow,
        user_code: "ABCD-1234".to_string(),
        verification_uri: APPROVAL_URL.to_string(),
        error: None,
    }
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

fn openai_account_fallback_model_json() -> serde_json::Value {
    let models = codemason_agent::provider::openai_account::openai_account_fallback_models();
    serde_json::to_value(&models[0]).expect("serialize fallback model")
}

#[test]
fn test_every_device_flow_kind_has_its_sign_in_title() {
    // Enumerates every DeviceFlowKind so a newly added sign-in flow must name
    // its dialog title here.
    let kinds = [
        (DeviceFlowKind::Copilot, "Copilot sign in"),
        (DeviceFlowKind::GitHub, "GitHub sign in"),
        (DeviceFlowKind::OpenAiAccount, OPENAI_SIGN_IN_TITLE),
    ];
    for (kind, title) in kinds {
        let (_rt, _events, mut harness) = rig(|app| app.provider_setup = Some(approval_step(kind)));
        harness.run();
        assert!(
            harness
                .query_by_role_and_label(Role::Dialog, title)
                .is_some(),
            "each DeviceFlowKind names its own dialog title: {title}"
        );
    }
}

#[test]
fn test_openai_account_sign_in_dialog_shows_code_and_copy_code_reaches_clipboard() {
    let (_rt, _events, mut harness) = rig(|app| {
        app.provider_setup = Some(approval_step(DeviceFlowKind::OpenAiAccount));
    });
    harness.run();

    assert!(
        harness
            .query_by_role_and_label(Role::Dialog, OPENAI_SIGN_IN_TITLE)
            .is_some(),
        "FR-002: the OpenAI sign-in dialog uses its own title"
    );
    assert!(
        harness.query_by_label_contains(APPROVAL_URL).is_some(),
        "FR-002: the approval URL is shown"
    );
    assert!(
        harness.query_by_label_contains("ABCD-1234").is_some(),
        "FR-002: the returned user code is shown"
    );
    assert!(
        harness.query_by_label("Copy code").is_some(),
        "FR-002: the dialog offers a copy-code action"
    );
    assert!(
        harness.query_by_label("Cancel").is_some(),
        "FR-002: the dialog offers a cancel action"
    );

    harness.get_by_label("Copy code").click();
    harness.step();
    let copied: Vec<&OutputCommand> = harness
        .output()
        .platform_output
        .commands
        .iter()
        .filter(|command| matches!(command, OutputCommand::CopyText(_)))
        .collect();
    assert_eq!(
        copied,
        vec![&OutputCommand::CopyText("ABCD-1234".to_string())],
        "the copy-code action puts the user code on the window clipboard"
    );
    assert_eq!(
        harness.state().app().status,
        status_text::DEVICE_CODE_COPIED
    );
    assert!(matches!(
        harness.state().app().provider_setup,
        Some(ProviderSetupStep::DeviceFlowPending {
            flow: DeviceFlowKind::OpenAiAccount,
            ..
        })
    ));

    harness.get_by_label("Cancel").click();
    harness.run();
    assert!(harness.state().app().provider_setup.is_none());
    assert!(
        harness
            .query_by_role_and_label(Role::Dialog, OPENAI_SIGN_IN_TITLE)
            .is_none(),
        "Cancel closes the dialog"
    );
}

#[test]
fn test_signed_in_openai_account_selection_skips_device_flow_and_opens_model_picker() {
    let (_rt, events, mut harness) = rig(|app| {
        app.storage
            .set_provider_auth("openai_account", &credential_json())
            .expect("seed stored credential");
        app.storage
            .set_setting(
                "openai_account_api_base",
                "http://127.0.0.1:1/backend-api/codex",
            )
            .expect("seed local base URL");
        // The first configured provider counts, and credentials in the
        // environment (such as AWS_ACCESS_KEY_ID) configure one too.
        for (id, _) in PROVIDER_LIST
            .iter()
            .filter(|(id, _)| *id != "openai_account")
        {
            app.storage
                .set_setting(&format!("provider_{id}_disabled"), "true")
                .expect("opt out of the other providers");
        }
        let selected = PROVIDER_LIST
            .iter()
            .position(|(pid, _)| *pid == "openai_account")
            .expect("openai_account is listed");
        app.provider_setup = Some(ProviderSetupStep::SelectProvider {
            selected,
            force_key_entry: true,
        });
    });
    harness.run();

    harness.get_by_label("Continue").click();
    harness.run();

    let app = harness.state().app();
    assert!(
        matches!(
            app.provider_setup,
            Some(ProviderSetupStep::LoadingModels { ref provider_id, .. })
                if provider_id == "openai_account"
        ),
        "FR-013: a stored credential goes straight to model discovery, not the flow: {:?}",
        app.provider_setup
    );
    assert!(
        app.openai_account_device_flow.is_none(),
        "FR-013: no device-authorization flow is started while signed in"
    );

    // The discovery result then opens the model picker for the signed-in
    // provider.
    events
        .send(Event::ProviderLoadingFinished {
            provider_id: "openai_account".to_string(),
            provider_name: "OpenAI Account (ChatGPT)".to_string(),
            models: vec![openai_account_fallback_model_json()],
            error: None,
        })
        .expect("send discovery result");
    harness.run();

    assert!(
        harness
            .query_by_role_and_label(Role::Dialog, MODEL_PICKER_TITLE)
            .is_some(),
        "FR-013: the model picker opens once discovery finishes"
    );
    let app = harness.state().app();
    assert!(
        matches!(
            app.provider_setup,
            Some(ProviderSetupStep::SelectModel { ref provider_id, .. })
                if provider_id == "openai_account"
        ),
        "the picker is for openai_account: {:?}",
        app.provider_setup
    );
    assert!(
        matches!(
            app.configured_provider.as_ref(),
            Some(provider) if provider.id == "openai_account"
        ),
        "the signed-in provider is configured"
    );
}

#[test]
fn test_codex_import_offer_renders_and_imports_without_modifying_the_file() {
    let dir = crate::test_temp_dir().expect("temp dir");
    let path = dir.path().join("auth.json");
    let document = json!({
        "auth_mode": "chatgpt",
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
    let bytes_before = std::fs::read(&path).expect("read auth.json");
    let path_string = path.display().to_string();

    let (_rt, _events, mut harness) = rig(move |app| {
        app.storage
            .set_setting(
                "openai_account_api_base",
                "http://127.0.0.1:1/backend-api/codex",
            )
            .expect("seed base URL");
        app.provider_setup = Some(ProviderSetupStep::OfferCodexImport {
            path: path_string,
            error: None,
        });
    });
    harness.run();

    assert!(
        harness
            .query_by_role_and_label(Role::Dialog, CODEX_IMPORT_TITLE)
            .is_some(),
        "FR-012: the Codex CLI import offer has its own dialog"
    );
    assert!(harness.query_by_label_contains("auth.json").is_some());
    assert!(harness.query_by_label("Import sign-in").is_some());
    assert!(harness.query_by_label("Use device code").is_some());
    assert!(harness.query_by_label("Cancel").is_some());

    harness.get_by_label("Import sign-in").click();
    harness.run();

    let app = harness.state().app();
    let stored = app
        .storage
        .get_provider_auth("openai_account")
        .expect("read credential")
        .expect("credential imported");
    let parsed: serde_json::Value = serde_json::from_str(&stored).expect("credential JSON");
    assert_eq!(parsed["access_token"], CODEX_ACCESS_TOKEN);
    assert_eq!(parsed["refresh_token"], "codex-refresh-token");
    assert_eq!(parsed["id_token"], "codex-id-token");
    assert_eq!(parsed["account_id"], "acct-codex-7");
    assert_eq!(
        std::fs::read(&path).expect("read auth.json"),
        bytes_before,
        "FR-012: the Codex CLI file is left byte-identical"
    );
    assert!(matches!(
        app.provider_setup,
        Some(ProviderSetupStep::LoadingModels { ref provider_id, .. })
            if provider_id == "openai_account"
    ));
    assert!(app.openai_account_device_flow.is_none());
}

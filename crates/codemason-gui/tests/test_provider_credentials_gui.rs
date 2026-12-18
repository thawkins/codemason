//! The provider list's stored-credential marker and its Clear confirmation.
//!
//! A provider whose credential is in the credential store is marked in the
//! Select provider list and carries a Clear button; a provider with no stored
//! credential carries neither. Clear asks first: Confirm removes the stored
//! credential and returns to the list, while Cancel or Esc keeps it.
//!
//! Every test drives the whole [`Shell`] frame, so the dialog dispatch, the key
//! router and app-core's key handling are exercised together.

#[path = "support/mod.rs"]
mod support;

use codemason_app_core::app::{App, ProviderSetupStep};
use codemason_app_core::log_channel::tui_log_channel;
use codemason_gui::Shell;
use codemason_gui::dialogs::provider::{
    CANCEL, CLEAR, CLEAR_CONFIRM_TITLE, CONFIRM_CLEAR, SELECT_PROVIDER_TITLE, STORED_CREDENTIAL,
};
use codemason_gui::keys::default_keymap;
use craft_keymap::Platform;
use egui::accesskit::Role;
use egui_kittest::Harness;
use egui_kittest::kittest::{NodeT, Queryable};

/// A shell over an App with the Select provider list open, its Anthropic key
/// stored in the credential store.
fn rig(configure: impl FnOnce(&mut App)) -> (tokio::runtime::Runtime, Harness<'static, Shell>) {
    let runtime = tokio::runtime::Runtime::new().expect("tokio runtime");
    let app = {
        let _enter = runtime.enter();
        let mut app = support::make_app();
        app.provider_setup = Some(ProviderSetupStep::SelectProvider {
            selected: 0,
            force_key_entry: false,
        });
        configure(&mut app);
        app
    };
    let (_events_tx, events) = tokio::sync::mpsc::unbounded_channel();
    let (_logs_tx, logs) = tui_log_channel(16);
    let shell = Shell::new(app)
        .with_keymap(default_keymap(Platform::Linux))
        .with_sources(events, logs, runtime.handle().clone());
    let mut harness = Harness::builder()
        .with_size(egui::vec2(1000.0, 800.0))
        .build_ui_state(|ui, shell: &mut Shell| shell.update(ui), shell);
    harness.run();
    (runtime, harness)
}

/// Store `key` as `provider_id`'s credential.
fn store(app: &App, provider_id: &str, key: &str) {
    app.storage
        .set_provider_auth(provider_id, key)
        .expect("store credential");
}

/// The stored credential of `provider_id`, if any.
fn stored(harness: &Harness<'static, Shell>, provider_id: &str) -> Option<String> {
    harness
        .state()
        .app()
        .storage
        .get_provider_auth(provider_id)
        .expect("read credential")
}

/// The accessible name of `provider`'s Clear button.
fn clear_label(provider: &str) -> String {
    format!("{CLEAR} {provider}")
}

/// The stored-credential marker of the list row labelled `provider`.
fn marker(harness: &Harness<'static, Shell>, provider: &str) -> Option<String> {
    harness
        .get_by_role_and_label(Role::ListItem, provider)
        .accesskit_node()
        .description()
}

#[test]
fn test_a_provider_with_a_stored_credential_is_marked_and_clearable() {
    let (_runtime, harness) = rig(|app| store(app, "anthropic", "sk-ant-test"));

    assert_eq!(
        marker(&harness, "Anthropic (Claude)").as_deref(),
        Some(STORED_CREDENTIAL),
        "the row names the stored credential"
    );
    assert!(
        harness
            .query_by_label(&clear_label("Anthropic (Claude)"))
            .is_some(),
        "a stored credential offers Clear"
    );

    assert_eq!(
        marker(&harness, "OpenAI (GPT)"),
        None,
        "a provider with no stored credential is not marked"
    );
    assert!(
        harness
            .query_by_label(&clear_label("OpenAI (GPT)"))
            .is_none(),
        "a provider with no stored credential offers no Clear"
    );
}

#[test]
fn test_clear_asks_before_it_clears() {
    let (_runtime, mut harness) = rig(|app| store(app, "anthropic", "sk-ant-test"));

    harness
        .get_by_label(&clear_label("Anthropic (Claude)"))
        .click();
    harness.run();

    assert!(
        harness
            .query_by_role_and_label(Role::Dialog, CLEAR_CONFIRM_TITLE)
            .is_some(),
        "Clear asks before it clears"
    );
    assert_eq!(
        stored(&harness, "anthropic").as_deref(),
        Some("sk-ant-test"),
        "the credential is still stored while the question is open"
    );
}

#[test]
fn test_cancel_keeps_the_stored_credential() {
    let (_runtime, mut harness) = rig(|app| store(app, "anthropic", "sk-ant-test"));
    harness
        .get_by_label(&clear_label("Anthropic (Claude)"))
        .click();
    harness.run();

    harness.get_by_label(CANCEL).click();
    harness.run();

    assert_eq!(
        stored(&harness, "anthropic").as_deref(),
        Some("sk-ant-test"),
        "Cancel leaves the credential stored"
    );
    assert!(
        harness
            .query_by_role_and_label(Role::Dialog, SELECT_PROVIDER_TITLE)
            .is_some(),
        "Cancel returns to the provider list"
    );
    assert!(
        harness
            .query_by_label(&clear_label("Anthropic (Claude)"))
            .is_some(),
        "the credential is still offered for Clear"
    );
}

#[test]
fn test_esc_keeps_the_stored_credential_and_the_flow() {
    let (_runtime, mut harness) = rig(|app| store(app, "anthropic", "sk-ant-test"));
    harness
        .get_by_label(&clear_label("Anthropic (Claude)"))
        .click();
    harness.run();

    harness.key_press(egui::Key::Escape);
    harness.run();

    assert_eq!(
        stored(&harness, "anthropic").as_deref(),
        Some("sk-ant-test"),
        "Esc leaves the credential stored"
    );
    assert!(
        matches!(
            harness.state().app().provider_setup,
            Some(ProviderSetupStep::SelectProvider { .. })
        ),
        "Esc returns to the provider list rather than closing the flow: {:?}",
        harness.state().app().provider_setup
    );
}

#[test]
fn test_confirm_clears_the_stored_credential() {
    let (_runtime, mut harness) = rig(|app| store(app, "anthropic", "sk-ant-test"));
    harness
        .get_by_label(&clear_label("Anthropic (Claude)"))
        .click();
    harness.run();

    harness.get_by_label(CONFIRM_CLEAR).click();
    harness.run();

    assert_eq!(
        stored(&harness, "anthropic"),
        None,
        "Confirm removes the stored credential"
    );
    assert!(
        harness
            .query_by_role_and_label(Role::Dialog, SELECT_PROVIDER_TITLE)
            .is_some(),
        "Confirm returns to the provider list"
    );
    assert_eq!(
        marker(&harness, "Anthropic (Claude)"),
        None,
        "the cleared provider is no longer marked"
    );
    assert!(
        harness
            .query_by_label(&clear_label("Anthropic (Claude)"))
            .is_none(),
        "the cleared provider offers no Clear"
    );
}

/// Index of `provider_id` in [`codemason_app_core::app::PROVIDER_LIST`].
fn provider_index(provider_id: &str) -> usize {
    codemason_app_core::app::PROVIDER_LIST
        .iter()
        .position(|(id, _)| *id == provider_id)
        .expect("provider is in PROVIDER_LIST")
}

/// A shell with the provider list highlighted on `provider_id`.
fn rig_on(
    provider_id: &'static str,
    configure: impl FnOnce(&mut App),
) -> (tokio::runtime::Runtime, Harness<'static, Shell>) {
    rig(move |app| {
        configure(app);
        app.provider_setup = Some(ProviderSetupStep::SelectProvider {
            selected: provider_index(provider_id),
            force_key_entry: false,
        });
    })
}

#[test]
fn test_c_opens_the_clear_confirmation_and_enter_clears_it() {
    let (_runtime, mut harness) = rig_on("anthropic", |app| store(app, "anthropic", "sk-ant-test"));

    harness.key_press(egui::Key::C);
    harness.run();

    assert!(
        harness
            .query_by_role_and_label(Role::Dialog, CLEAR_CONFIRM_TITLE)
            .is_some(),
        "c is the keyboard path to the row's Clear button"
    );
    assert_eq!(
        stored(&harness, "anthropic").as_deref(),
        Some("sk-ant-test"),
        "c asks before it clears"
    );

    harness.key_press(egui::Key::Enter);
    harness.run();

    assert_eq!(
        stored(&harness, "anthropic"),
        None,
        "Enter on the question clears the stored credential"
    );
    assert!(
        harness
            .query_by_role_and_label(Role::Dialog, SELECT_PROVIDER_TITLE)
            .is_some(),
        "the question returns to the provider list"
    );
}

#[test]
fn test_the_hint_names_c_only_while_the_highlighted_row_has_a_stored_credential() {
    let (_stored_runtime, stored_harness) =
        rig_on("anthropic", |app| store(app, "anthropic", "sk-ant-test"));
    assert!(
        stored_harness
            .query_by_label_contains("c clear credential")
            .is_some(),
        "the hint names the key that clears the highlighted stored credential"
    );

    let (_plain_runtime, plain_harness) = rig_on("openai", |_| {});
    assert!(
        plain_harness
            .query_by_label_contains("c clear credential")
            .is_none(),
        "a row with no stored credential has nothing for c to clear"
    );
}

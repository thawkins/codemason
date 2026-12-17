//! The `Agent > Setup > Reviews` dialog: the entry that opens it, the
//! provider/model choice (undefined means the main model), the Auto-Review
//! switch, and the save that writes both into the config file.

#[path = "support/mod.rs"]
mod support;

use codemason_app_core::app::{App, ReviewSettings};
use codemason_app_core::log_channel::tui_log_channel;
use codemason_app_core::theme_tokens::{ThemeCatalog, ThemeSelection};
use codemason_config::ReviewModelRef;
use codemason_gui::Shell;
use codemason_gui::dialogs::reviews::{
    AUTO_REVIEW, CANCEL, MODEL_LABEL, SAVE, TITLE, is_open, open,
};
use codemason_gui::keys::default_keymap;
use codemason_gui::platform::menu::MenuAction;
use codemason_gui::ribbon::{RibbonAction, TABS};
use craft_keymap::Platform;
use egui::accesskit::Role;
use egui_kittest::Harness;
use egui_kittest::kittest::{NodeT, Queryable};

/// A snapshot the dialog can edit, with two configured models and a main model.
fn settings(enabled: bool, model: Option<(&str, &str)>) -> ReviewSettings {
    ReviewSettings {
        enabled,
        model: model.map(|(provider_id, model_id)| ReviewModelRef {
            provider_id: provider_id.to_string(),
            model_id: model_id.to_string(),
        }),
        models: vec![
            "anthropic/claude-opus-4".to_string(),
            "openai/gpt-5".to_string(),
        ],
        main_model: Some("anthropic/claude-sonnet-4".to_string()),
    }
}

/// A running window on the built-in light theme, with the window frame drawn by
/// egui (no native menu) so the ribbon is what a click reaches.
fn rig_configured(
    configure: impl FnOnce(&mut App),
) -> (tokio::runtime::Runtime, Harness<'static, Shell>) {
    let runtime = tokio::runtime::Runtime::new().expect("tokio runtime");
    let mut app = {
        let _enter = runtime.enter();
        support::make_app()
    };
    app.themes = ThemeCatalog::builtin();
    app.theme = ThemeSelection::Named("codemason-light".to_string());
    configure(&mut app);
    let (_events_tx, events) = tokio::sync::mpsc::unbounded_channel();
    let (_logs_tx, logs) = tui_log_channel(64);
    let shell = Shell::new(app)
        .with_keymap(default_keymap(Platform::Linux))
        .with_sources(events, logs, runtime.handle().clone());
    let mut harness = Harness::builder()
        .with_size(egui::vec2(1400.0, 900.0))
        .allow_missing_glyphs()
        .build_ui_state(|ui, shell: &mut Shell| shell.update(ui), shell);
    harness.run();
    (runtime, harness)
}

/// A running window with the dialog open on `settings`.
fn rig_open(settings: ReviewSettings) -> (tokio::runtime::Runtime, Harness<'static, Shell>) {
    let (runtime, mut harness) = rig_configured(|_| {});
    let ctx = harness.ctx.clone();
    open(&ctx, settings);
    harness.run();
    (runtime, harness)
}

#[test]
fn test_agent_tab_setup_group_carries_reviews() {
    let agent = TABS
        .iter()
        .find(|tab| tab.label == "Agent")
        .expect("Agent tab");
    let setup = agent
        .groups
        .iter()
        .find(|group| group.label == "Setup")
        .expect("the Agent tab's Setup group");
    let item = setup
        .items
        .iter()
        .find(|item| item.label == "Reviews")
        .expect("a Reviews entry in Setup");
    assert!(
        matches!(item.action, RibbonAction::Menu(MenuAction::Reviews)),
        "the entry opens the Reviews dialog"
    );
}

#[test]
fn test_the_agent_tab_opens_the_reviews_dialog() {
    let _config = support::scratch_config_target();
    let (_runtime, mut harness) = rig_configured(|_| {});
    assert!(!is_open(&harness.ctx), "the dialog starts closed");

    harness.get_by_label("Agent").click();
    harness.run();
    harness.get_by_label("Reviews").click();
    harness.run();

    assert!(is_open(&harness.ctx), "the entry opens the dialog");
    assert!(
        harness
            .query_by_role_and_label(Role::Dialog, TITLE)
            .is_some(),
        "the dialog is titled {TITLE}"
    );
}

#[test]
fn test_the_dialog_shows_the_undefined_model_and_auto_review_off() {
    let (_runtime, harness) = rig_open(settings(false, None));

    let field = harness.get_by_role_and_label(Role::ComboBox, MODEL_LABEL);
    assert_eq!(
        field.accesskit_node().value(),
        Some("Same as main model (anthropic/claude-sonnet-4)".to_string()),
        "leaving the model undefined says reviews use the main model"
    );
    let toggled = harness
        .get_by_label(AUTO_REVIEW)
        .accesskit_node()
        .toggled()
        .map(|t| t == egui::accesskit::Toggled::True);
    assert_eq!(toggled, Some(false), "Auto-Review starts off");
    assert!(
        harness.get_by_label(SAVE).accesskit_node().is_disabled(),
        "an untouched snapshot has nothing to save"
    );
}

#[test]
fn test_a_stored_model_no_longer_configured_stays_selected() {
    let (_runtime, harness) = rig_open(settings(true, Some(("custom", "gone-model"))));
    let field = harness.get_by_role_and_label(Role::ComboBox, MODEL_LABEL);
    assert_eq!(
        field.accesskit_node().value(),
        Some("custom/gone-model".to_string()),
        "opening the dialog does not lose a choice the provider list no longer holds"
    );
}

#[test]
fn test_save_writes_auto_review_and_the_chosen_model() {
    let config = support::scratch_config_target();
    std::fs::write(config.path(), r#"{"username":"alice","theme":"nord"}"#)
        .expect("seed the config file");

    let (_runtime, mut harness) = rig_open(settings(false, None));

    harness.get_by_label(AUTO_REVIEW).click();
    harness.run();
    harness
        .get_by_role_and_label(Role::ComboBox, MODEL_LABEL)
        .click();
    harness.run();
    harness
        .get_by_role_and_label(Role::MenuItem, "openai/gpt-5")
        .click();
    harness.run();
    harness.get_by_label(SAVE).click();
    harness.run();
    assert!(!is_open(&harness.ctx), "Save closes the dialog");

    let written: serde_json::Value = serde_json::from_str(
        &std::fs::read_to_string(config.path()).expect("read the saved config"),
    )
    .expect("parse the saved config");
    assert_eq!(
        written["vcs"]["review"]["enabled"], true,
        "Auto-Review is stored: {written}"
    );
    assert_eq!(
        written["vcs"]["review"]["model"]["provider_id"], "openai",
        "the chosen provider is stored: {written}"
    );
    assert_eq!(
        written["vcs"]["review"]["model"]["model_id"], "gpt-5",
        "the chosen model is stored: {written}"
    );
    assert_eq!(written["username"], "alice", "unrelated keys survive");
    assert_eq!(written["theme"], "nord", "unrelated keys survive");
}

#[test]
fn test_choosing_the_main_model_removes_the_stored_choice() {
    let config = support::scratch_config_target();
    std::fs::write(
        config.path(),
        r#"{"vcs":{"review":{"enabled":true,"model":{"provider_id":"openai","model_id":"gpt-5"}}}}"#,
    )
    .expect("seed the config file");

    let (_runtime, mut harness) = rig_open(settings(true, Some(("openai", "gpt-5"))));
    harness
        .get_by_role_and_label(Role::ComboBox, MODEL_LABEL)
        .click();
    harness.run();
    harness
        .get_by_role_and_label(
            Role::MenuItem,
            "Same as main model (anthropic/claude-sonnet-4)",
        )
        .click();
    harness.run();
    harness.get_by_label(SAVE).click();
    harness.run();
    assert!(!is_open(&harness.ctx), "Save closes the dialog");

    let written: serde_json::Value = serde_json::from_str(
        &std::fs::read_to_string(config.path()).expect("read the saved config"),
    )
    .expect("parse the saved config");
    assert_eq!(written["vcs"]["review"]["enabled"], true);
    assert!(
        written["vcs"]["review"].get("model").is_none(),
        "the undefined choice removes `model` so reviews use the main model: {written}"
    );
}

#[test]
fn test_cancel_closes_without_writing() {
    let config = support::scratch_config_target();
    std::fs::write(config.path(), r#"{"username":"alice"}"#).expect("seed the config file");

    let (_runtime, mut harness) = rig_open(settings(false, None));
    harness.get_by_label(AUTO_REVIEW).click();
    harness.run();
    harness.get_by_label(CANCEL).click();
    harness.run();
    assert!(!is_open(&harness.ctx), "Cancel closes the dialog");
    let written: serde_json::Value = serde_json::from_str(
        &std::fs::read_to_string(config.path()).expect("the seeded file is still there"),
    )
    .expect("parse the config file");
    assert!(
        written.get("vcs").is_none(),
        "Cancel writes nothing: {written}"
    );
}

#[test]
fn test_an_unreadable_config_opens_read_only_with_its_reason() {
    let config = support::scratch_config_target();
    std::fs::write(config.path(), r#"{"vcs": {"review": "#).expect("seed a broken config");

    let (_runtime, mut harness) = rig_configured(|_| {});
    harness.get_by_label("Agent").click();
    harness.run();
    harness.get_by_label("Reviews").click();
    harness.run();

    assert!(
        is_open(&harness.ctx),
        "the dialog opens so the reason can be read"
    );
    assert!(
        harness.query_by_label_contains("cannot read").is_some(),
        "the dialog names the file it could not read"
    );
    assert!(
        harness.get_by_label(SAVE).accesskit_node().is_disabled(),
        "Save is refused: there is no snapshot it could write"
    );
    assert!(
        harness
            .get_by_label(AUTO_REVIEW)
            .accesskit_node()
            .is_disabled(),
        "the controls are read-only while the file cannot be read"
    );
    assert_eq!(
        std::fs::read_to_string(config.path()).expect("read the config"),
        r#"{"vcs": {"review": "#,
        "nothing was written over the unreadable file"
    );
}

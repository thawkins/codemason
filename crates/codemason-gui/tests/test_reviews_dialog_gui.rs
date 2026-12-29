//! The `Agent > Setup > Reviews` dialog: the entry that opens it, the
//! provider/model choice (undefined means the main model), the Auto-Review
//! switch, and the save that writes both into the config file.

#[path = "support/mod.rs"]
mod support;

use codemason_app_core::app::{App, ModelPickerEntry, ProviderSetupStep, ReviewSettings};
use codemason_app_core::log_channel::tui_log_channel;
use codemason_app_core::theme_tokens::{ThemeCatalog, ThemeSelection};
use codemason_config::ReviewModelRef;
use codemason_gui::Shell;
use codemason_gui::dialogs::model_picker::SELECT as SELECT_MODEL;
use codemason_gui::dialogs::reviews::{
    AUTO_REVIEW, AUTOFIX, CANCEL, CHOOSE_MODEL, MODEL_LABEL, SAVE, TITLE, USE_MAIN_MODEL, is_open,
    open,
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
        autofix_default: true,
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

/// A model-picker entry for `provider_id`/`id`.
fn model_entry(provider_id: &str, id: &str, name: &str) -> ModelPickerEntry {
    ModelPickerEntry {
        provider_id: provider_id.to_string(),
        id: id.to_string(),
        name: name.to_string(),
        context_window: 128_000,
        max_output: Some(16_384),
        cost_input: 0.0,
        cost_output: 0.0,
        reasoning: false,
        vision: false,
        tool_use: true,
        thinking_levels: Vec::new(),
        thinking_config: None,
        cost_tier: "Free".to_string(),
        cost_multiplier: "0x".to_string(),
        max_context_window: None,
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

    assert!(
        harness
            .query_by_label("Same as main model (anthropic/claude-sonnet-4)")
            .is_some(),
        "leaving the model undefined says reviews use the main model"
    );
    assert!(
        harness.query_by_label(MODEL_LABEL).is_some(),
        "the card labels the review-model section"
    );
    assert!(
        harness
            .get_by_label(USE_MAIN_MODEL)
            .accesskit_node()
            .is_disabled(),
        "there is no stored model to clear"
    );
    assert!(
        !harness
            .get_by_label(CHOOSE_MODEL)
            .accesskit_node()
            .is_disabled(),
        "a model can still be chosen"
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
    assert!(
        harness.query_by_label("custom/gone-model").is_some(),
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
    harness.get_by_label(CHOOSE_MODEL).click();
    harness.run();
    assert!(
        matches!(
            harness.state().app().provider_setup,
            Some(ProviderSetupStep::SelectProvider { .. })
        ),
        "Choose model opens the provider picker: {:?}",
        harness.state().app().provider_setup
    );
    // The provider step discovers models asynchronously; put the model picker
    // on the model to choose, as the flow lands there.
    harness.state_mut().app_mut().provider_setup = Some(ProviderSetupStep::SelectModel {
        provider_id: "openai".to_string(),
        provider_name: "OpenAI (GPT)".to_string(),
        models: vec![model_entry("openai", "gpt-5", "GPT-5")],
        selected: 0,
    });
    harness.run();
    let session_before = harness.state().app().session.selected_model.clone();
    harness.get_by_label(SELECT_MODEL).click();
    harness.run();
    harness.run();
    assert!(
        harness.query_by_label("openai/gpt-5").is_some(),
        "the chosen model is shown in the Reviews dialog"
    );
    assert_eq!(
        harness.state().app().session.selected_model,
        session_before,
        "choosing the review model does not change the session model"
    );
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
fn test_choosing_a_model_alone_enables_save() {
    let (_runtime, mut harness) = rig_open(settings(false, None));
    assert!(
        harness.get_by_label(SAVE).accesskit_node().is_disabled(),
        "an untouched snapshot has nothing to save"
    );
    harness.get_by_label(CHOOSE_MODEL).click();
    harness.run();
    harness.state_mut().app_mut().provider_setup = Some(ProviderSetupStep::SelectModel {
        provider_id: "openai".to_string(),
        provider_name: "OpenAI (GPT)".to_string(),
        models: vec![model_entry("openai", "gpt-5", "GPT-5")],
        selected: 0,
    });
    harness.run();
    harness.get_by_label(SELECT_MODEL).click();
    harness.run();
    harness.run();
    assert!(
        harness.query_by_label("openai/gpt-5").is_some(),
        "the chosen model is shown in the Reviews dialog"
    );
    assert!(
        !harness.get_by_label(SAVE).accesskit_node().is_disabled(),
        "choosing a model alone is a change to save"
    );
}

#[test]
fn test_a_run_cost_banner_does_not_swallow_the_model_pick() {
    let (_runtime, mut harness) = rig_open(settings(false, None));
    harness.get_by_label(CHOOSE_MODEL).click();
    harness.run();
    harness.state_mut().app_mut().provider_setup = Some(ProviderSetupStep::SelectModel {
        provider_id: "openai".to_string(),
        provider_name: "OpenAI (GPT)".to_string(),
        models: vec![model_entry("openai", "gpt-5", "GPT-5")],
        selected: 0,
    });
    harness.run();
    // A finished turn's run-cost banner is up when the model is chosen.
    harness.state_mut().app_mut().session.run_cost_banner = Some("turn cost $0.02".to_string());
    harness.run();
    harness.get_by_label(SELECT_MODEL).click();
    harness.run();
    harness.run();
    assert!(
        harness.state().app().provider_setup.is_none(),
        "the pick closes the model picker even with the banner up: {:?}",
        harness.state().app().provider_setup
    );
    assert!(
        harness.query_by_label("openai/gpt-5").is_some(),
        "the chosen model is shown in the Reviews dialog"
    );
    assert!(
        !harness.get_by_label(SAVE).accesskit_node().is_disabled(),
        "the pick is a change to save"
    );
}

#[test]
fn test_the_provider_step_keeps_the_review_model_pick() {
    let (runtime, mut harness) = rig_configured(|_| {});
    harness.get_by_label("Agent").click();
    harness.run();
    harness.get_by_label("Reviews").click();
    harness.run();
    assert!(is_open(&harness.ctx), "the Reviews dialog opens");
    harness
        .state()
        .app()
        .storage
        .set_provider_auth("openai", "sk-test")
        .expect("configure openai");
    harness.get_by_label(CHOOSE_MODEL).click();
    harness.run();
    assert!(matches!(
        harness.state().app().provider_setup,
        Some(ProviderSetupStep::SelectProvider { .. })
    ));
    let index = codemason_app_core::app::PROVIDER_LIST
        .iter()
        .position(|(id, _)| *id == "openai")
        .expect("openai in PROVIDER_LIST");
    if let Some(ProviderSetupStep::SelectProvider { selected, .. }) =
        harness.state_mut().app_mut().provider_setup.as_mut()
    {
        *selected = index;
    }
    harness.run();
    codemason_gui::dialogs::send_key(
        &harness.ctx,
        codemason_app_core::input_event::KeyInput {
            key: codemason_app_core::input_event::Key::Enter,
            mods: codemason_app_core::input_event::Modifiers::NONE,
        },
    );
    harness.run();
    assert!(
        matches!(
            harness.state().app().provider_setup,
            Some(ProviderSetupStep::LoadingModels { .. })
        ),
        "choosing the configured provider starts model discovery: {:?}",
        harness.state().app().provider_setup
    );
    // Discovery finishes asynchronously; deliver the completion event as the
    // bridge does.
    let discovered = serde_json::to_value(codemason_agent::provider::ModelInfo::catalog(
        "openai",
        "gpt-5",
        "GPT-5",
        (0.0, 0.0),
        128_000,
        Some(16_384),
        codemason_agent::provider::streaming_caps(false, false, true, Vec::new()),
    ))
    .expect("serialize the discovered model");
    runtime.block_on(harness.state_mut().app_mut().handle_event(
        codemason_agent::event::Event::ProviderLoadingFinished {
            provider_id: "openai".to_string(),
            provider_name: "OpenAI (GPT)".to_string(),
            models: vec![discovered],
            error: None,
        },
    ));
    harness.run();
    assert!(
        matches!(
            harness.state().app().provider_setup,
            Some(ProviderSetupStep::SelectModel { .. })
        ),
        "model discovery lands on the model picker: {:?}",
        harness.state().app().provider_setup
    );
    let chosen = match harness.state().app().provider_setup.as_ref() {
        Some(ProviderSetupStep::SelectModel {
            provider_id,
            models,
            selected,
            ..
        }) => {
            assert!(!models.is_empty(), "the fallback model list is not empty");
            format!("{}/{}", provider_id, models[*selected].id)
        }
        other => panic!("expected the model picker, got {other:?}"),
    };
    harness.get_by_label(SELECT_MODEL).click();
    harness.run();
    harness.run();
    assert!(
        harness.query_by_label(&chosen).is_some(),
        "the chosen model {chosen} is shown in the Reviews dialog"
    );
    assert!(
        !harness.get_by_label(SAVE).accesskit_node().is_disabled(),
        "the pick is a change to save"
    );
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
    harness.get_by_label(USE_MAIN_MODEL).click();
    harness.run();
    assert!(
        harness
            .query_by_label("Same as main model (anthropic/claude-sonnet-4)")
            .is_some(),
        "Use main model leaves the choice undefined"
    );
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

#[test]
fn test_cancelling_the_model_picker_keeps_the_stored_model() {
    let (_runtime, mut harness) = rig_open(settings(true, Some(("openai", "gpt-5"))));
    harness.get_by_label(CHOOSE_MODEL).click();
    harness.run();
    assert!(matches!(
        harness.state().app().provider_setup,
        Some(ProviderSetupStep::SelectProvider { .. })
    ));
    codemason_gui::dialogs::send_key(
        &harness.ctx,
        codemason_app_core::input_event::KeyInput {
            key: codemason_app_core::input_event::Key::Esc,
            mods: codemason_app_core::input_event::Modifiers::NONE,
        },
    );
    harness.run();
    harness.run();
    assert!(harness.state().app().provider_setup.is_none());
    assert!(
        harness.query_by_label("openai/gpt-5").is_some(),
        "cancelling the picker leaves the stored model in the draft"
    );
    assert!(
        harness.get_by_label(SAVE).accesskit_node().is_disabled(),
        "a cancelled pick changed nothing to save"
    );
}

/// The dialog names the file that it saves to: the `--config` file, if there is one.
#[test]
fn test_the_dialog_names_the_file_it_saves_to() {
    let config = support::scratch_config_target();
    let file = config.path().display().to_string();
    let (_runtime, mut harness) = rig_open(settings(false, None));
    let saved = format!("saved in the --config file {file}.");
    assert!(harness.query_by_label_contains(&saved).is_some());

    codemason_config::Config::set_config_write_target(None);
    harness.run();
    let saved = "saved in the user-global codemason.json.";
    assert!(harness.query_by_label_contains(saved).is_some());
}

#[test]
fn test_the_autofix_checkbox_is_on_above_the_model_and_saves_alone() {
    let config = support::scratch_config_target();
    std::fs::write(config.path(), r#"{"vcs":{"review":{"enabled":true}}}"#)
        .expect("seed the config file");
    let (_runtime, mut harness) = rig_open(settings(true, None));

    assert_eq!(AUTOFIX, "Enable Autofix for PRs");
    let toggled = |harness: &Harness<'static, Shell>, label: &str| {
        harness.get_by_label(label).accesskit_node().toggled()
            == Some(egui::accesskit::Toggled::True)
    };
    assert!(toggled(&harness, AUTOFIX), "the checkbox starts set");
    assert!(
        harness.get_by_label(AUTOFIX).rect().bottom()
            <= harness.get_by_label(MODEL_LABEL).rect().top(),
        "the checkbox is above the review model"
    );

    harness.get_by_label(AUTOFIX).click();
    harness.run();
    assert!(!toggled(&harness, AUTOFIX), "a click clears it");
    assert!(toggled(&harness, AUTO_REVIEW), "Auto-Review is untouched");
    harness.get_by_label(SAVE).click();
    harness.run();
    assert!(!is_open(&harness.ctx), "Save closes the dialog");

    let written: serde_json::Value = serde_json::from_str(
        &std::fs::read_to_string(config.path()).expect("read the saved config"),
    )
    .expect("parse the saved config");
    assert_eq!(
        written["vcs"]["autofix"]["default_on"], false,
        "the choice is stored: {written}"
    );
    assert_eq!(
        written["vcs"]["review"]["enabled"], true,
        "Auto-Review stays on: {written}"
    );
}

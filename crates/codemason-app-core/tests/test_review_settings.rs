//! The `Agent > Setup > Reviews` settings: the snapshot the dialog reads and
//! the save that writes it (spec `prreview` FR-001, FR-002, FR-007, FR-008,
//! FR-009, FR-012, FR-019).
//!
//! `enter_project` holds the binary-wide env lock for the whole test and
//! isolates cwd and `XDG_CONFIG_HOME`; env mutation is `unsafe` in edition
//! 2024, so this target opts back in (contained to the isolation harness).

#![allow(unsafe_code)]

mod slash_support;
mod support;

use crate::term_events::{CrosstermAppExt, KeyCode, KeyEvent, KeyModifiers};
use codemason_app_core::app::{App, ModelPickerEntry, ProviderSetupStep};
use codemason_config::ReviewModelRef;
use slash_support::{app_with_session, enter_project};

/// A model-picker entry for `provider_id`/`id` with `thinking` levels.
fn model_entry(
    provider_id: &str,
    id: &str,
    thinking: Vec<codemason_types::ThinkingLevel>,
) -> ModelPickerEntry {
    ModelPickerEntry {
        provider_id: provider_id.to_string(),
        id: id.to_string(),
        name: format!("Model {id}"),
        context_window: 128_000,
        max_output: Some(16_384),
        cost_input: 0.0,
        cost_output: 0.0,
        reasoning: !thinking.is_empty(),
        vision: false,
        tool_use: true,
        thinking_levels: thinking,
        thinking_config: None,
        cost_tier: "Free".to_string(),
        cost_multiplier: "0x".to_string(),
        max_context_window: None,
    }
}

/// A plain (no-modifier) key press.
fn key(code: KeyCode) -> KeyEvent {
    KeyEvent::new(code, KeyModifiers::NONE)
}

/// Send `event` to `app` through the event-typed frontend helper.
fn press(app: &mut App, event: KeyEvent) {
    tokio::runtime::Builder::new_current_thread()
        .build()
        .expect("test runtime")
        .block_on(app.handle_key_event(event));
}

/// The model the focused session runs on when no reviewing model is configured.
const MAIN_MODEL: &str = "anthropic/claude-sonnet-4";

#[test]
fn test_review_settings_reads_and_saves_both_settings_in_the_user_global_file() {
    let (_guard, _env, temp) = enter_project("{}");
    let mut app = app_with_session();
    app.session.selected_model = Some(MAIN_MODEL.to_string());

    let initial = app.review_settings().expect("settings read");
    assert!(!initial.enabled, "Auto-Review defaults to off");
    assert!(
        initial.autofix_default,
        "Auto-fix for new requests defaults to on"
    );
    assert!(
        initial.model.is_none(),
        "no review model is chosen by default"
    );
    assert_eq!(
        initial.main_model.as_deref(),
        Some(MAIN_MODEL),
        "the dialog knows the main model for the undefined choice"
    );
    assert!(
        initial.models.iter().all(|model| model.contains('/')),
        "every model choice is provider/model: {:?}",
        initial.models
    );

    let chosen = ReviewModelRef {
        provider_id: "anthropic".to_string(),
        model_id: "claude-opus-4".to_string(),
    };
    let mut draft = initial;
    draft.enabled = true;
    draft.autofix_default = false;
    draft.model = Some(chosen.clone());
    app.save_review_settings(&draft).expect("settings saved");

    let effective = app.session_processor.load_config_cached();
    assert!(
        !effective.vcs.autofix.default_on(),
        "the cache sees the Auto-fix default"
    );
    assert!(
        effective.vcs.review.enabled(),
        "the cache sees the new switch"
    );
    assert_eq!(
        effective.vcs.review.model.as_ref(),
        Some(&chosen),
        "the cache sees the chosen model"
    );

    let global = temp.path().join(".config/codemason/codemason.json");
    let written: serde_json::Value = serde_json::from_str(
        &std::fs::read_to_string(&global).expect("the global config was written"),
    )
    .expect("the global config is JSON");
    assert_eq!(written["vcs"]["review"]["enabled"], true);
    assert_eq!(
        written["vcs"]["review"]["model"]["provider_id"],
        "anthropic"
    );
    assert_eq!(
        written["vcs"]["review"]["model"]["model_id"],
        "claude-opus-4"
    );

    let project: serde_json::Value = serde_json::from_str(
        &std::fs::read_to_string(temp.path().join(".codemason/codemason.json"))
            .expect("the project config is readable"),
    )
    .expect("the project config is JSON");
    assert!(
        project.get("vcs").is_none(),
        "vcs.review is never written into the project file: {project}"
    );

    let saved = app.review_settings().expect("settings re-read");
    assert!(saved.enabled);
    assert!(!saved.autofix_default, "the Auto-fix default is re-read");
    assert_eq!(saved.model, Some(chosen));

    draft.enabled = false;
    draft.model = None;
    app.save_review_settings(&draft)
        .expect("settings saved off");
    let reread = app.review_settings().expect("settings re-read");
    assert!(!reread.enabled);
    assert!(
        reread.model.is_none(),
        "returning to the main model clears it"
    );
}

#[test]
fn test_review_model_pick_records_the_choice_without_changing_the_session_model() {
    let (_guard, _env, _temp) = enter_project("{}");
    let mut app = app_with_session();
    app.session.selected_model = Some(MAIN_MODEL.to_string());

    app.start_review_model_pick();
    assert!(app.review_model_pick, "the flow is a review-model pick");
    assert!(
        matches!(
            app.provider_setup,
            Some(ProviderSetupStep::SelectProvider {
                selected: 0,
                force_key_entry: false
            })
        ),
        "the pick starts at the provider picker: {:?}",
        app.provider_setup
    );

    app.provider_setup = Some(ProviderSetupStep::SelectModel {
        provider_id: "openai".to_string(),
        provider_name: "OpenAI (GPT)".to_string(),
        models: vec![model_entry(
            "openai",
            "gpt-5",
            vec![codemason_types::ThinkingLevel::High],
        )],
        selected: 0,
    });
    press(&mut app, key(KeyCode::Enter));

    assert!(
        app.provider_setup.is_none(),
        "the pick closes the provider setup flow"
    );
    assert!(!app.review_model_pick);
    assert_eq!(
        app.take_review_model_pick_result(),
        Some(ReviewModelRef {
            provider_id: "openai".to_string(),
            model_id: "gpt-5".to_string(),
        }),
        "the picked model is handed to the Reviews dialog"
    );
    assert_eq!(
        app.session.selected_model.as_deref(),
        Some(MAIN_MODEL),
        "picking the review model does not change the session model"
    );
    assert_eq!(
        app.take_review_model_pick_result(),
        None,
        "the result is taken once"
    );
}

#[test]
fn test_cancelling_a_review_model_pick_leaves_no_choice() {
    let (_guard, _env, _temp) = enter_project("{}");
    let mut app = app_with_session();
    app.start_review_model_pick();
    app.provider_setup = Some(ProviderSetupStep::SelectModel {
        provider_id: "openai".to_string(),
        provider_name: "OpenAI (GPT)".to_string(),
        models: vec![model_entry("openai", "gpt-5", Vec::new())],
        selected: 0,
    });
    press(&mut app, key(KeyCode::Esc));

    assert!(app.provider_setup.is_none());
    assert!(!app.review_model_pick);
    assert_eq!(app.take_review_model_pick_result(), None);
}

#[test]
fn test_review_model_pick_chooses_the_router_provider_as_router_router() {
    let (_guard, _env, _temp) = enter_project("{}");
    let mut app = app_with_session();
    let index = codemason_app_core::app::PROVIDER_LIST
        .iter()
        .position(|(id, _)| *id == "router")
        .expect("router in PROVIDER_LIST");
    app.start_review_model_pick();
    app.provider_setup = Some(ProviderSetupStep::SelectProvider {
        selected: index,
        force_key_entry: false,
    });
    press(&mut app, key(KeyCode::Enter));

    assert!(
        app.provider_setup.is_none(),
        "choosing the router provider finishes the pick instead of opening router setup"
    );
    assert_eq!(
        app.take_review_model_pick_result(),
        Some(ReviewModelRef {
            provider_id: "router".to_string(),
            model_id: "router".to_string(),
        })
    );
}

#[test]
fn test_review_settings_refuses_an_unreadable_config_file() {
    let (_guard, _env, temp) = enter_project("{}");
    let global = temp.path().join(".config/codemason/codemason.json");
    std::fs::create_dir_all(global.parent().expect("config dir")).expect("create config dir");
    std::fs::write(&global, r#"{"vcs": {"review": "#).expect("seed a broken config");

    let app = app_with_session();
    let err = app
        .review_settings()
        .expect_err("a broken file must be reported");
    assert!(
        err.contains("cannot read") && err.contains("codemason.json"),
        "the error names the file: {err}"
    );
}

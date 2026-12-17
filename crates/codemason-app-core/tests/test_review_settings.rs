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

use codemason_config::ReviewModelRef;
use slash_support::{app_with_session, enter_project};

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
    draft.model = Some(chosen.clone());
    app.save_review_settings(&draft).expect("settings saved");

    let effective = app.session_processor.load_config_cached();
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

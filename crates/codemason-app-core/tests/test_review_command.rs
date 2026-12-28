//! `/review` settings, status and feature-off gate (spec `prreview` T-010;
//! FR-007, FR-008, FR-009, FR-011, FR-016).
//!
//! The settings tests enter an isolated project (cwd and `XDG_CONFIG_HOME` in
//! a tempdir, the project's `.codemason/codemason.json` set to `{}`) so a save
//! never touches the developer's global config and the project file stays
//! byte-identical (FR-002). Env mutation is `unsafe` in edition 2024, so this
//! target opts back in (contained to the isolation harness).

#![allow(unsafe_code)]
#![cfg(test)]
#![allow(clippy::await_holding_lock)]

mod slash_support;
mod support;

use codemason_app_core::app::{App, SLASH_COMMANDS};
use codemason_app_core::status_text;
use codemason_storage::{PrReviewClaimMode, PrReviewFinish, SessionRequest};

use slash_support::{app_with_session, enter_project};

/// The session `app_with_session` opens.
const SESSION: &str = "slash-support";

/// The model the session is on when no reviewing model is configured.
const MAIN_MODEL: &str = "anthropic/claude-sonnet-4";

/// A model registered in the default provider registry whose id contains `/`.
const CHOSEN_MODEL: &str = "openrouter/meta/llama-3";

/// The text of the last chat message.
fn last_text(app: &App) -> String {
    app.session
        .messages
        .last()
        .map(|m| m.text_content())
        .unwrap_or_default()
}

/// An app whose focused session has a row and runs on [`MAIN_MODEL`].
fn app_on_main_model() -> App {
    let mut app = app_with_session();
    app.session.selected_model = Some(MAIN_MODEL.to_string());
    app
}

/// Bind `app`'s session to GitHub pull request #12 of `owner/repo`.
fn bind_github_request(app: &App) {
    app.storage
        .set_session_request(&SessionRequest {
            session_id: SESSION.to_string(),
            forge: "github".to_string(),
            host: "github.com".to_string(),
            repo: "owner/repo".to_string(),
            number: 12,
            title: "Fix the thing".to_string(),
            web_url: "https://github.com/owner/repo/pull/12".to_string(),
            head_branch: "fix".to_string(),
            state: "open".to_string(),
        })
        .expect("bind session");
}

/// The review settings saved in the user-global file, as a fresh load reads
/// them.
fn saved_review() -> codemason_config::VcsReviewConfig {
    codemason_config::Config::load_for(std::path::Path::new("."))
        .expect("load config")
        .vcs
        .review
}

#[test]
fn test_review_is_registered_in_completion_catalogue_and_help() {
    let app = support::make_app();
    let def = SLASH_COMMANDS
        .iter()
        .find(|c| c.trigger == "review")
        .expect("/review must be registered in SLASH_COMMANDS");
    assert!(def.description.contains("/review"), "{}", def.description);

    let entry = codemason_agent::tool::command_catalog::COMMAND_CATALOG
        .iter()
        .find(|e| e.trigger == "review")
        .expect("/review must be in the command catalogue");
    assert_eq!(
        entry.description, def.description,
        "the catalogue description must mirror SLASH_COMMANDS"
    );

    let suggestions = app.get_command_suggestions("review");
    for sub in ["on", "off", "model", "status", "help"] {
        assert!(
            suggestions.contains(&sub.to_string()),
            "/review completion omits {sub}: {suggestions:?}"
        );
        assert!(
            entry.subcommands.contains(&sub),
            "the catalogue omits {sub}: {:?}",
            entry.subcommands
        );
    }
}

#[test]
fn test_review_parameter_hint_lists_its_forms() {
    let (_guard, _env, _temp) = enter_project("{}");
    let mut app = app_with_session();
    app.session.input = "/review".to_string();
    app.session.input_cursor = app.session.input.chars().count();
    app.update_slash_menu();

    let entry = app
        .slash_menu
        .as_ref()
        .expect("slash menu open")
        .matches
        .iter()
        .find(|e| e.trigger == "review")
        .expect("review menu entry");
    let hint = entry.parameter_hint.as_deref().expect("parameter hint");
    for needle in ["model", "default", "status", "help"] {
        assert!(hint.contains(needle), "the hint omits {needle}: {hint}");
    }
}

#[tokio::test]
async fn test_help_lists_review() {
    let (_guard, _env, _temp) = enter_project("{}");
    let mut app = app_with_session();

    app.execute_slash_command("/help").await;

    assert!(
        last_text(&app).contains("/review"),
        "/help must list /review: {}",
        last_text(&app)
    );
}

#[tokio::test]
async fn test_review_help_renders_usage_while_off() {
    let (_guard, _env, _temp) = enter_project("{}");
    let mut app = app_on_main_model();

    app.execute_slash_command("/review help").await;

    let text = last_text(&app);
    assert!(text.contains("From: /review help"), "{text}");
    for needle in [
        "/review on",
        "/review off",
        "/review model",
        "/review model default",
        "/review status",
    ] {
        assert!(text.contains(needle), "help omits {needle}: {text}");
    }
    assert_eq!(app.status, status_text::review("help"));
}

#[tokio::test]
async fn test_review_status_defaults_to_off_and_main_model() {
    let (_guard, _env, _temp) = enter_project("{}");
    let mut app = app_on_main_model();

    app.execute_slash_command("/review status").await;

    let text = last_text(&app);
    assert!(text.contains("From: /review status"), "{text}");
    assert!(text.contains("**PR review:** off"), "{text}");
    assert!(
        text.contains(MAIN_MODEL),
        "status must name the main model: {text}"
    );
    assert!(
        text.contains("main model"),
        "status must say where the model comes from: {text}"
    );
    assert!(
        text.contains("not bound"),
        "an unbound session must say so: {text}"
    );
    assert_eq!(app.status, status_text::review("status"));
}

#[tokio::test]
async fn test_review_on_and_off_persist_in_the_global_file_only() {
    let (_guard, _env, _temp) = enter_project("{}");
    let mut app = app_on_main_model();
    assert!(
        !app.session_processor
            .load_config_cached()
            .vcs
            .review
            .enabled()
    );

    app.execute_slash_command("/review on").await;
    let text = last_text(&app);
    assert!(text.contains("From: /review on"), "{text}");
    assert!(text.contains("**on**"), "{text}");
    assert_eq!(app.status, status_text::review("on"));
    assert!(saved_review().enabled(), "vcs.review.enabled must be saved");
    // FR-007: applies without a restart.
    assert!(
        app.session_processor
            .load_config_cached()
            .vcs
            .review
            .enabled(),
        "the processor must see the saved setting at once"
    );
    // FR-002: the project file is byte-identical.
    assert_eq!(
        std::fs::read_to_string(".codemason/codemason.json").expect("project config"),
        "{}"
    );

    app.execute_slash_command("/review off").await;
    assert_eq!(app.status, status_text::review("off"));
    assert!(last_text(&app).contains("**off**"), "{}", last_text(&app));
    assert!(!saved_review().enabled());
    assert!(
        !app.session_processor
            .load_config_cached()
            .vcs
            .review
            .enabled()
    );
}

#[tokio::test]
async fn test_review_on_refuses_a_trailing_argument() {
    let (_guard, _env, _temp) = enter_project("{}");
    let mut app = app_on_main_model();

    app.execute_slash_command("/review on now").await;

    assert!(last_text(&app).contains("[err]"), "{}", last_text(&app));
    assert!(!saved_review().enabled(), "nothing may be saved");
}

#[tokio::test]
async fn test_review_model_saves_choice_and_splits_at_first_slash() {
    let (_guard, _env, _temp) = enter_project("{}");
    let mut app = app_on_main_model();

    app.execute_slash_command(&format!("/review model {CHOSEN_MODEL}"))
        .await;

    let text = last_text(&app);
    assert!(text.contains("From: /review model"), "{text}");
    assert!(text.contains(CHOSEN_MODEL), "{text}");
    let saved = saved_review().model.expect("vcs.review.model saved");
    assert_eq!(saved.provider_id, "openrouter");
    assert_eq!(saved.model_id, "meta/llama-3");
    assert_eq!(
        app.session_processor.load_config_cached().vcs.review.model,
        Some(saved),
        "the processor must see the chosen model at once"
    );
}

#[tokio::test]
async fn test_review_status_names_the_configured_model_and_source() {
    let (_guard, _env, _temp) = enter_project("{}");
    let mut app = app_on_main_model();

    app.execute_slash_command(&format!("/review model {CHOSEN_MODEL}"))
        .await;
    app.execute_slash_command("/review status").await;

    let text = last_text(&app);
    assert!(text.contains(CHOSEN_MODEL), "{text}");
    assert!(
        text.contains("vcs.review.model"),
        "status must say where the model comes from: {text}"
    );
    assert!(
        !text.contains(MAIN_MODEL),
        "the main model is not in effect here: {text}"
    );
}

#[tokio::test]
async fn test_review_model_refuses_bad_values_and_lists_registered_providers() {
    let (_guard, _env, _temp) = enter_project("{}");
    let mut app = app_on_main_model();
    app.execute_slash_command(&format!("/review model {CHOSEN_MODEL}"))
        .await;

    app.execute_slash_command("/review model nosuchprovider/x")
        .await;
    let text = last_text(&app);
    assert!(text.contains("[err]"), "{text}");
    assert!(
        text.contains("nosuchprovider") && text.contains("not registered"),
        "{text}"
    );
    assert!(
        text.contains("anthropic") && text.contains("openrouter"),
        "the error must list the registered provider ids: {text}"
    );

    app.execute_slash_command("/review model justaword").await;
    let text = last_text(&app);
    assert!(text.contains("[err]"), "{text}");
    assert!(text.contains("<provider>/<model>"), "{text}");
    assert!(
        text.contains("anthropic") && text.contains("openrouter"),
        "the error must list the registered provider ids: {text}"
    );

    // Nothing changed.
    let saved = saved_review().model.expect("still saved");
    assert_eq!(saved.provider_id, "openrouter");
    assert_eq!(saved.model_id, "meta/llama-3");
}

#[tokio::test]
async fn test_review_model_alone_shows_the_current_choice() {
    let (_guard, _env, _temp) = enter_project("{}");
    let mut app = app_on_main_model();

    app.execute_slash_command("/review model").await;
    let text = last_text(&app);
    assert!(text.contains(MAIN_MODEL), "{text}");
    assert!(text.contains("main model"), "{text}");

    app.execute_slash_command(&format!("/review model {CHOSEN_MODEL}"))
        .await;
    app.execute_slash_command("/review model").await;
    let text = last_text(&app);
    assert!(text.contains(CHOSEN_MODEL), "{text}");
    assert!(text.contains("vcs.review.model"), "{text}");
}

#[tokio::test]
async fn test_review_model_default_removes_the_choice_and_restores_main_model() {
    let (_guard, _env, _temp) = enter_project("{}");
    let mut app = app_on_main_model();
    app.execute_slash_command("/review on").await;
    app.execute_slash_command(&format!("/review model {CHOSEN_MODEL}"))
        .await;

    app.execute_slash_command("/review model default").await;

    assert_eq!(app.status, status_text::review("model"));
    let text = last_text(&app);
    assert!(text.contains("main model"), "{text}");
    assert!(text.contains(MAIN_MODEL), "{text}");
    let saved = saved_review();
    assert!(
        saved.model.is_none(),
        "vcs.review.model must be removed from the file"
    );
    assert!(
        saved.enabled(),
        "removing the model must keep vcs.review.enabled"
    );
}

#[tokio::test]
async fn test_review_status_shows_the_last_recorded_review_of_the_bound_request() {
    let (_guard, _env, _temp) = enter_project("{}");
    let mut app = app_on_main_model();
    bind_github_request(&app);

    app.execute_slash_command("/review status").await;
    let text = last_text(&app);
    assert!(text.contains("PR #12"), "{text}");
    assert!(text.contains("none recorded"), "{text}");

    let claim = app
        .storage
        .claim_pr_review(
            "github.com",
            "owner/repo",
            12,
            "0123456789abcdef",
            CHOSEN_MODEL,
            PrReviewClaimMode::OnDemand,
        )
        .expect("claim")
        .expect("claimed");
    app.storage
        .finish_pr_review(
            &claim,
            PrReviewFinish::Posted {
                review_id: 77,
                findings: 3,
                body_findings: 1,
                detail: "https://github.com/owner/repo/pull/12#pullrequestreview-77".to_string(),
            },
        )
        .expect("finish");

    app.execute_slash_command("/review status").await;
    let text = last_text(&app);
    assert!(text.contains("PR #12"), "{text}");
    assert!(text.contains("posted"), "{text}");
    assert!(text.contains("3 finding(s)"), "{text}");
    assert!(text.contains("1 in the body"), "{text}");
    assert!(text.contains(CHOSEN_MODEL), "{text}");
    assert!(
        text.contains("https://github.com/owner/repo/pull/12#pullrequestreview-77"),
        "{text}"
    );
    assert!(
        text.contains("0123456"),
        "the short commit must be named: {text}"
    );
}

#[tokio::test]
async fn test_review_status_shows_a_failed_review_reason() {
    let (_guard, _env, _temp) = enter_project("{}");
    let mut app = app_on_main_model();
    bind_github_request(&app);
    let claim = app
        .storage
        .claim_pr_review(
            "github.com",
            "owner/repo",
            12,
            "0123456789abcdef",
            CHOSEN_MODEL,
            PrReviewClaimMode::OnDemand,
        )
        .expect("claim")
        .expect("claimed");
    app.storage
        .finish_pr_review(
            &claim,
            PrReviewFinish::Failed {
                detail: "the provider key is missing".to_string(),
            },
        )
        .expect("finish");

    app.execute_slash_command("/review status").await;

    let text = last_text(&app);
    assert!(text.contains("failed"), "{text}");
    assert!(text.contains("the provider key is missing"), "{text}");
}

#[tokio::test]
async fn test_review_status_reports_an_abandoned_review_as_abandoned() {
    // FR-011, FR-017: a running row whose owner process is gone is a review
    // that died mid-review; `/review status` must not claim it is still
    // running when nothing is behind it.
    let (_guard, _env, _temp) = enter_project("{}");
    let mut app = app_on_main_model();
    bind_github_request(&app);
    let claim = app
        .storage
        .claim_pr_review(
            "github.com",
            "owner/repo",
            12,
            "0123456789abcdef",
            CHOSEN_MODEL,
            PrReviewClaimMode::OnDemand,
        )
        .expect("claim")
        .expect("claimed");
    let (prefix, _) = claim
        .owner
        .rsplit_once(':')
        .expect("the owner identity has a start time");
    app.storage
        .set_pr_review_owner_for_test(
            "github.com",
            "owner/repo",
            12,
            &claim.started_at,
            &format!("{prefix}:1"),
        )
        .expect("rewrite the owner to a dead process");

    app.execute_slash_command("/review status").await;
    let text = last_text(&app);
    assert!(
        text.contains("abandoned"),
        "a review whose process is gone is reported abandoned: {text}"
    );
    assert!(
        !text.contains("running on"),
        "an abandoned review is not reported as running: {text}"
    );
}

#[tokio::test]
async fn test_review_request_while_off_names_the_command_that_turns_it_on() {
    let (_guard, _env, _temp) = enter_project("{}");
    let mut app = app_on_main_model();

    for request in [
        "/review",
        "/review 12",
        "/review https://github.com/owner/repo/pull/12",
    ] {
        app.execute_slash_command(request).await;
        let text = last_text(&app);
        assert!(
            text.contains("/review on"),
            "{request} must name the command that turns the feature on: {text}"
        );
    }

    // FR-016: nothing was started and no review was recorded.
    assert!(
        app.storage
            .last_pr_review("github.com", "owner/repo", 12)
            .expect("read")
            .is_none(),
        "no review may be recorded while the feature is off"
    );
}

//! `/tools` and `/thinking` TUI dispatch tests.
//!
//! `/tools` lists the whole registered catalogue - the family visibility
//! switches it used to read and write are gone. `/thinking` is a read-only
//! report over the active model's supported levels.
#![allow(unsafe_code)]
#![cfg(test)]
// The isolation harness holds a process-global mutex across the async test body
// so cwd/env mutations cannot interleave.
#![allow(clippy::await_holding_lock)]

use codemason_app_core::app::App;
use codemason_app_core::message_blocks::{ToolModelStatus, split_tool_list};
use codemason_app_core::status_text;

#[path = "slash_support/mod.rs"]
mod slash_support;
#[path = "support/mod.rs"]
mod support;

use slash_support::{app_with_session, enter_project, last_message};

/// An app in an isolated project with a scratch config.
fn isolated_app() -> (
    std::sync::MutexGuard<'static, ()>,
    slash_support::EnvGuard,
    tempfile::TempDir,
    App,
) {
    let (guard, env, temp) = enter_project(r#"{ "defaultAgent": "general" }"#);
    let app = app_with_session();
    (guard, env, temp, app)
}

// ---------------------------------------------------------------------------
// /tools
// ---------------------------------------------------------------------------

#[tokio::test]
async fn tools_bare_help_and_show_list() {
    let (_g, _e, _t, mut app) = isolated_app();
    app.execute_slash_command("/tools").await;
    assert_eq!(app.status, status_text::TOOLS_HELP);

    app.execute_slash_command("/tools show").await;
    assert_eq!(app.status, status_text::TOOLS);

    app.execute_slash_command("/tools list").await;
    assert_eq!(app.status, status_text::TOOLS);
}

#[tokio::test]
async fn tools_list_includes_every_family_tool() {
    let (_g, _e, _t, mut app) = isolated_app();
    app.execute_slash_command("/tools list").await;
    assert_eq!(app.status, status_text::TOOLS);
    let text = last_message(&app);
    // Tools from the former `github`, `teams`, `agents`, `plan` and
    // `codeindex` families are advertised like any other tool.
    assert!(text.contains("github_list_issues"), "text: {text}");
    assert!(text.contains("team_create"), "text: {text}");
    assert!(text.contains("new_agent"), "text: {text}");
    assert!(text.contains("EnterPlanMode"), "text: {text}");
    assert!(text.contains("codeindex_search"), "text: {text}");
}

#[tokio::test]
async fn tools_invalid_subcommand_is_rejected() {
    let (_g, _e, _t, mut app) = isolated_app();
    app.execute_slash_command("/tools not-a-subcommand").await;
    assert_eq!(app.status, status_text::TOOLS_ERROR);

    app.execute_slash_command("/tools github").await;
    assert_eq!(app.status, status_text::TOOLS_ERROR);

    app.execute_slash_command("/tools teams on").await;
    assert_eq!(app.status, status_text::TOOLS_ERROR);
}

#[tokio::test]
async fn tools_too_many_args_shows_usage() {
    let (_g, _e, _t, mut app) = isolated_app();
    app.execute_slash_command("/tools list extra").await;
    assert_eq!(app.status, status_text::TOOLS_ERROR);
}

// ---------------------------------------------------------------------------
// /tools list <filter> (spec `metatoolspec` FR-036)
// ---------------------------------------------------------------------------

#[tokio::test]
async fn tools_list_filter_narrows_by_bundle_status_word_and_substring() {
    let (_g, _e, _t, mut app) = isolated_app();
    let _reset = LazyModeReset;
    app.execute_slash_command("/tools lazy on").await;
    let total = app.session_processor.tool_registry.list().len();

    // A bundle name lists only that bundle's rows, with the Showing summary.
    app.execute_slash_command("/tools list git").await;
    assert_eq!(app.status, status_text::TOOLS);
    let text = last_message(&app);
    assert!(
        text.contains(&format!("Showing 19 of {total} tools - ")),
        "the summary line states the match count: {text}"
    );
    let rows = split_tool_list(&text).expect("a filtered list is still a tool-list report");
    assert_eq!(rows.len(), 19, "only the git bundle's 19 rows: {rows:?}");
    assert!(
        rows.iter()
            .all(|row| row.name.starts_with("git_") || row.name == "autofix_add"),
        "every row is the git bundle's: {rows:?}"
    );
    assert!(
        !text.contains("github_list_issues"),
        "a name that merely contains `git` is not in the git bundle: {text}"
    );

    // A status word lists the rows carrying it.
    app.execute_slash_command("/tools list deferred").await;
    assert_eq!(app.status, status_text::TOOLS);
    let text = last_message(&app);
    let rows = split_tool_list(&text).expect("report");
    assert!(!rows.is_empty(), "the deferred rows are listed");
    assert!(
        rows.iter()
            .all(|row| row.status == ToolModelStatus::Deferred),
        "only deferred rows: {rows:?}"
    );
    assert!(
        text.contains(&format!("Showing {} of {total} tools - ", rows.len())),
        "{text}"
    );
    assert!(rows.iter().any(|row| row.name == "git_log"));

    // A two-word status phrase is one filter.
    app.execute_slash_command("/tools list not sent").await;
    assert_eq!(app.status, status_text::TOOLS);
    let rows = split_tool_list(&last_message(&app)).expect("report");
    assert!(
        rows.iter()
            .all(|row| row.status == ToolModelStatus::NotSent),
        "only the withheld rows: {rows:?}"
    );
    assert!(rows.iter().any(|row| row.name == "gitlab_list_issues"));

    // A tool-name substring.
    app.execute_slash_command("/tools list log").await;
    assert_eq!(app.status, status_text::TOOLS);
    let rows = split_tool_list(&last_message(&app)).expect("report");
    assert!(rows.iter().any(|row| row.name == "git_log"), "{rows:?}");
    assert!(
        rows.iter()
            .all(|row| row.name.to_ascii_lowercase().contains("log")),
        "only the matching names: {rows:?}"
    );
    assert!(rows.len() < total);
}

#[tokio::test]
async fn tools_list_filter_matching_nothing_is_a_usage_error() {
    let (_g, _e, _t, mut app) = isolated_app();

    app.execute_slash_command("/tools list extra").await;
    assert_eq!(app.status, status_text::TOOLS_ERROR);
    let usage = last_message(&app);
    assert!(
        usage.contains("Usage:") && usage.contains("/tools list"),
        "the usage line names the accepted forms: {usage}"
    );
    assert!(
        !usage.contains("| Tool |"),
        "a refused filter prints no table: {usage}"
    );

    app.execute_slash_command("/tools show no-such-filter")
        .await;
    assert_eq!(app.status, status_text::TOOLS_ERROR);
    assert!(
        split_tool_list(&last_message(&app)).is_none(),
        "a refused filter is not a tool-list report"
    );
}

#[tokio::test]
async fn tools_help_names_the_filter_form() {
    let (_g, _e, _t, mut app) = isolated_app();
    app.execute_slash_command("/tools help").await;
    assert_eq!(app.status, status_text::TOOLS_HELP);
    let help = last_message(&app);
    assert!(
        help.contains("/tools list <filter>"),
        "the help page names the filter form: {help}"
    );
    assert!(help.contains("bundle name"), "{help}");
    assert!(help.contains("status word"), "{help}");
    assert!(help.contains("substring"), "{help}");
}

// ---------------------------------------------------------------------------
// /tools lazy (spec `metatoolspec` FR-002, FR-016)
// ---------------------------------------------------------------------------

/// Restores the process-wide lazy mode to `off` when dropped, so a test's
/// `/tools lazy on` never leaks into another test in the same process.
struct LazyModeReset;

impl Drop for LazyModeReset {
    fn drop(&mut self) {
        codemason_config::tools_lazy_load::set_mode(codemason_config::LazyLoadMode::Off);
    }
}

/// The scratch project config's parsed JSON for the current isolated cwd.
fn scratch_config() -> serde_json::Value {
    let path = std::env::current_dir()
        .expect("cwd")
        .join(".codemason")
        .join("codemason.json");
    let raw = std::fs::read_to_string(&path).expect("read scratch config");
    serde_json::from_str(&raw).expect("parse scratch config")
}

#[tokio::test]
async fn tools_lazy_on_and_off_persist_and_set_the_mode() {
    let (_g, _e, _t, mut app) = isolated_app();
    let _reset = LazyModeReset;

    app.execute_slash_command("/tools lazy on").await;
    assert_eq!(app.status, status_text::TOOLS_LAZY);
    assert_eq!(
        codemason_config::tools_lazy_load::mode(),
        codemason_config::LazyLoadMode::On
    );
    assert_eq!(
        scratch_config()["tools"]["lazy_load"]["mode"],
        serde_json::json!("on"),
        "the mode is persisted to the config source the process loaded"
    );
    let text = last_message(&app);
    assert!(
        text.contains("**on**"),
        "the reply names the new mode: {text}"
    );

    app.execute_slash_command("/tools lazy off").await;
    assert_eq!(app.status, status_text::TOOLS_LAZY);
    assert_eq!(
        codemason_config::tools_lazy_load::mode(),
        codemason_config::LazyLoadMode::Off
    );
    assert_eq!(
        scratch_config()["tools"]["lazy_load"]["mode"],
        serde_json::json!("off")
    );
}

#[tokio::test]
async fn tools_lazy_auto_and_threshold_persist() {
    let (_g, _e, _t, mut app) = isolated_app();
    let _reset = LazyModeReset;

    app.execute_slash_command("/tools lazy auto").await;
    assert_eq!(app.status, status_text::TOOLS_LAZY);
    assert_eq!(
        codemason_config::tools_lazy_load::mode(),
        codemason_config::LazyLoadMode::Auto
    );
    assert_eq!(
        scratch_config()["tools"]["lazy_load"]["mode"],
        serde_json::json!("auto")
    );

    app.execute_slash_command("/tools lazy auto:25").await;
    assert_eq!(app.status, status_text::TOOLS_LAZY);
    assert_eq!(
        scratch_config()["tools"]["lazy_load"]["auto_threshold_percent"],
        serde_json::json!(25),
        "`auto:25` persists the threshold beside the mode"
    );
    let text = last_message(&app);
    assert!(
        text.contains("25%"),
        "the reply names the threshold: {text}"
    );

    // An out-of-range threshold is refused and changes nothing.
    app.execute_slash_command("/tools lazy auto:250").await;
    assert_eq!(app.status, status_text::TOOLS_LAZY_ERROR);
    assert_eq!(
        scratch_config()["tools"]["lazy_load"]["auto_threshold_percent"],
        serde_json::json!(25)
    );
    app.execute_slash_command("/tools lazy auto:many").await;
    assert_eq!(app.status, status_text::TOOLS_LAZY_ERROR);
}

#[tokio::test]
async fn tools_lazy_mode_survives_a_restart() {
    let (_g, _e, _t, mut app) = isolated_app();
    let _reset = LazyModeReset;

    app.execute_slash_command("/tools lazy on").await;
    assert_eq!(
        codemason_config::tools_lazy_load::mode(),
        codemason_config::LazyLoadMode::On
    );

    // A fresh process starts `off` and syncs the mode from the persisted config
    // source the previous run wrote.
    codemason_config::tools_lazy_load::set_mode(codemason_config::LazyLoadMode::Off);
    codemason_config::tools_lazy_load::sync_from_config();
    assert_eq!(
        codemason_config::tools_lazy_load::mode(),
        codemason_config::LazyLoadMode::On,
        "the persisted lazy mode survives a restart (FR-002)"
    );

    app.execute_slash_command("/tools lazy show").await;
    assert_eq!(app.status, status_text::TOOLS_LAZY_SHOW);
    assert!(last_message(&app).contains("**on**"));
}

#[tokio::test]
async fn tools_lazy_show_reports_mode_threshold_pins_and_counts() {
    let (_g, _e, _t, mut app) = isolated_app();
    let _reset = LazyModeReset;

    app.execute_slash_command("/tools lazy on").await;
    app.execute_slash_command("/tools lazy show").await;
    assert_eq!(app.status, status_text::TOOLS_LAZY_SHOW);
    let text = last_message(&app);
    assert!(text.contains("**on**"), "reports the mode: {text}");
    assert!(
        text.contains("Auto threshold"),
        "reports the threshold: {text}"
    );
    assert!(
        text.contains("Pinned bundles"),
        "reports the pinned bundles: {text}"
    );
    assert!(text.contains("Epoch"), "reports the epoch: {text}");
    assert!(
        text.contains("sent") && text.contains("deferred"),
        "reports the epoch counts: {text}"
    );
}

#[tokio::test]
async fn tools_lazy_refresh_starts_a_new_epoch() {
    let (_g, _e, _t, mut app) = isolated_app();
    let _reset = LazyModeReset;

    app.execute_slash_command("/tools lazy on").await;
    let session_id = app.session.session_id.clone().expect("session id");
    let before = app
        .session_processor
        .adopted_sets()
        .get(&session_id)
        .expect("the mode change started an epoch")
        .epoch();

    app.execute_slash_command("/tools lazy refresh").await;
    assert_eq!(app.status, status_text::TOOLS_LAZY);
    let set = app
        .session_processor
        .adopted_sets()
        .get(&session_id)
        .expect("refresh kept a set");
    assert_eq!(set.epoch(), before + 1, "refresh starts a new epoch");
    assert!(
        set.loaded().is_empty(),
        "the new epoch carries no loaded tools"
    );
}

#[tokio::test]
async fn tools_list_reports_pinned_and_deferred_statuses_from_the_adopted_set() {
    let (_g, _e, _t) = enter_project(
        r#"{ "defaultAgent": "general", "tools": { "lazy_load": { "always_load": ["git"] } } }"#,
    );
    let mut app = app_with_session();
    let _reset = LazyModeReset;

    app.execute_slash_command("/tools lazy on").await;
    app.execute_slash_command("/tools list").await;
    assert_eq!(app.status, status_text::TOOLS);
    let text = last_message(&app);

    let row = |name: &str| -> String {
        let needle = format!("| {name} |");
        text.lines()
            .find(|line| line.contains(&needle))
            .unwrap_or_else(|| panic!("no {name} row in: {text}"))
            .to_string()
    };
    let pinned_row = row("git_status");
    assert!(
        pinned_row.contains("pinned"),
        "an always_load bundle's tools read `pinned`: {pinned_row}"
    );
    let deferred_row = row("webfetch");
    assert!(
        deferred_row.contains("deferred"),
        "a deferred tool reads `deferred` in the Model column: {deferred_row}"
    );
    let core_row = row("read");
    assert!(
        core_row.contains("sent"),
        "a base-set tool reads `sent`: {core_row}"
    );
}

#[tokio::test]
async fn tools_lazy_help_and_unknown_argument() {
    let (_g, _e, _t, mut app) = isolated_app();
    let _reset = LazyModeReset;
    codemason_config::tools_lazy_load::set_mode(codemason_config::LazyLoadMode::Off);

    app.execute_slash_command("/tools lazy").await;
    assert_eq!(app.status, status_text::TOOLS_LAZY_HELP);
    let help = last_message(&app);
    for form in ["on", "off", "auto", "show", "refresh", "help"] {
        assert!(help.contains(form), "the help names `{form}`: {help}");
    }

    app.execute_slash_command("/tools lazy help").await;
    assert_eq!(app.status, status_text::TOOLS_LAZY_HELP);

    app.execute_slash_command("/tools lazy nonsense").await;
    assert_eq!(app.status, status_text::TOOLS_LAZY_ERROR);
    assert_eq!(
        codemason_config::tools_lazy_load::mode(),
        codemason_config::LazyLoadMode::Off,
        "an unknown argument changes nothing"
    );
    let usage = last_message(&app);
    assert!(
        usage.contains("Accepted forms") && usage.contains("/tools list"),
        "the usage line is derived from TOOLS_SUBS: {usage}"
    );
}

// ---------------------------------------------------------------------------
// /thinking
// ---------------------------------------------------------------------------

#[tokio::test]
async fn thinking_without_model_warns() {
    let mut app = app_session();
    app.session.selected_model = None;
    app.session.agent_info.model = None;
    app.execute_slash_command("/thinking").await;
    assert_eq!(app.status, status_text::NO_MODEL_SELECTED);
}

#[tokio::test]
async fn thinking_invalid_setting_shows_usage() {
    let mut app = app_session();
    // Provide a selected model so the early no-model guard is bypassed; the
    // invalid setting is rejected before any level lookup.
    app.session.selected_model = Some("ollama/llama3".to_string());
    app.execute_slash_command("/thinking nonsense").await;
    assert_eq!(app.status, status_text::THINKING_USAGE);
}

#[tokio::test]
async fn thinking_report_without_resolvable_model() {
    let mut app = app_session();
    // A model that the provider registry cannot resolve: the supported set is
    // empty, so the bare report renders "unknown".
    app.session.selected_model = Some("nonexistent-provider/nonexistent-model".to_string());
    app.execute_slash_command("/thinking").await;
    assert_eq!(app.status, status_text::THINKING);
    assert!(last_message(&app).contains("Supported:"));
}

/// An app with a session but no shared isolation (used by the read-only
/// `/thinking` cases that never touch the config).
fn app_session() -> App {
    let mut app = support::make_app();
    app.session.session_id = Some("slash-thinking".to_string());
    // Neutralise the ambient provider config so the selected model is the only
    // source considered.
    app.configured_provider = None;
    app
}

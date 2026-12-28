//! Second batch of miscellaneous slash-command dispatch coverage.
//!
//! Complements `test_slash_misc.rs` / `test_slash_misc_deep.rs` with the arms
//! that those files leave unvisited: `/alog config`, `/editlog` on/off paths,
//! `/osinfo`, `/gcf`, `/security`, `/i18n`, `/prompt`,
//! `/toolchain` unknown, `/skill`, `/skills`, `/blueprints`, `/template`,
//! `/goal`, `/mcp` connect/disconnect usage, `/tools`,
//! `/system`, `/cost`, `/clip`, `/name`, `/undo`, `/yolo`, `/compact`,
//! `/compress`, `/startup`, `/llmstats`, `/resume`, `/reload`
//! and `/help`.
//!
//! Tests only - no production logic is touched.
#![allow(unsafe_code)]
#![cfg(test)]
// The isolation harness holds a process-global mutex across the async test body
// so cwd/env mutations cannot interleave.
#![allow(clippy::await_holding_lock)]

use codemason_app_core::app::App;
use codemason_app_core::status_text;

#[path = "slash_support/mod.rs"]
mod slash_support;
#[path = "support/mod.rs"]
mod support;

use slash_support::{app_with_session, enter_project, last_message};

/// An app in an isolated tempdir project with a live session.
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
// /alog
// ---------------------------------------------------------------------------

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn alog_config_and_on_off_toggle() {
    let (_g, _e, _t, mut app) = isolated_app();

    app.execute_slash_command("/alog config").await;
    assert_eq!(app.status, status_text::ALOG_CONFIG);
    assert!(last_message(&app).contains("From: /alog config"));

    app.execute_slash_command("/alog on").await;
    assert_eq!(app.status, status_text::ALOG_ON);

    app.execute_slash_command("/alog off").await;
    assert_eq!(app.status, status_text::ALOG_OFF);

    app.execute_slash_command("/alog frobnicate").await;
    assert_eq!(app.status, status_text::ALOG_USAGE);
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn alog_export_without_run_id_is_a_usage_error() {
    let (_g, _e, _t, mut app) = isolated_app();
    app.execute_slash_command("/alog export").await;
    assert_eq!(app.status, status_text::ALOG_ERROR);
    assert!(last_message(&app).contains("--yes"));
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn alog_delete_without_run_id_is_a_usage_error() {
    let (_g, _e, _t, mut app) = isolated_app();
    app.execute_slash_command("/alog delete").await;
    assert_eq!(app.status, status_text::ALOG_ERROR);
}

// ---------------------------------------------------------------------------
// /editlog
// ---------------------------------------------------------------------------

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn editlog_on_off_and_clear() {
    let (_g, _e, _t, mut app) = isolated_app();

    app.execute_slash_command("/editlog on").await;
    assert_eq!(app.status, status_text::EDITLOG_ENABLED);

    app.execute_slash_command("/editlog off").await;
    assert_eq!(app.status, status_text::EDITLOG_DISABLED);

    app.execute_slash_command("/editlog clear").await;
    assert_eq!(app.status, status_text::EDITLOG_CLEARED);

    app.execute_slash_command("/editlog frobnicate").await;
    assert_eq!(app.status, status_text::EDITLOG_USAGE);
}

// ---------------------------------------------------------------------------
// /osinfo
// ---------------------------------------------------------------------------

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn osinfo_command_family() {
    let (_g, _e, _t, mut app) = isolated_app();

    app.execute_slash_command("/osinfo help").await;
    assert_eq!(app.status, status_text::OSINFO_HELP);
    assert!(last_message(&app).contains("From: /osinfo help"));

    // A bare `/osinfo` is the help page; only an unknown subcommand is usage.
    app.execute_slash_command("/osinfo").await;
    assert_eq!(app.status, status_text::OSINFO_HELP);

    app.execute_slash_command("/osinfo frobnicate").await;
    assert_eq!(app.status, status_text::OSINFO_USAGE);
}

// ---------------------------------------------------------------------------
// /gcf, /security, /i18n
// ---------------------------------------------------------------------------

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn gcf_command_family() {
    let (_g, _e, _t, mut app) = isolated_app();

    app.execute_slash_command("/gcf help").await;
    assert_eq!(app.status, status_text::GCF_HELP);

    app.execute_slash_command("/gcf show").await;
    assert_eq!(app.status, status_text::GCF_SHOW);

    app.execute_slash_command("/gcf frobnicate").await;
    assert_eq!(app.status, status_text::GCF_USAGE);
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn security_command_family() {
    let (_g, _e, _t, mut app) = isolated_app();

    app.execute_slash_command("/security help").await;
    assert_eq!(app.status, status_text::SECURITY_HELP);

    app.execute_slash_command("/security status").await;
    assert_eq!(app.status, status_text::SECURITY_STATUS);

    app.execute_slash_command("/security frobnicate").await;
    assert_eq!(app.status, status_text::SECURITY_USAGE);
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn i18n_command_family() {
    let (_g, _e, _t, mut app) = isolated_app();

    app.execute_slash_command("/i18n help").await;
    assert_eq!(app.status, status_text::I18N_HELP);

    app.execute_slash_command("/i18n status").await;
    assert_eq!(app.status, status_text::I18N_STATUS);

    app.execute_slash_command("/i18n list").await;
    assert_eq!(app.status, status_text::i18n_catalogs(0));

    app.execute_slash_command("/i18n frobnicate").await;
    assert_eq!(app.status, status_text::i18n_state(true));
}

// ---------------------------------------------------------------------------
// /prompt
// ---------------------------------------------------------------------------

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn prompt_family_reads_only() {
    let (_g, _e, _t, mut app) = isolated_app();

    app.execute_slash_command("/prompt help").await;
    assert_eq!(app.status, status_text::PROMPT_HELP);

    app.execute_slash_command("/prompt list").await;
    let agents = codemason_app_core::app::prompt::roster_entries(
        codemason_agent::agent::builtin_agents(),
        &app.custom_agent_defs,
    );
    assert_eq!(app.status, status_text::prompt_listed(agents.len()));

    // A prompt render is read-only and must not call the model.
    app.execute_slash_command("/prompt primary").await;
    let text = last_message(&app);
    let tools = text
        .split_once("tools: ")
        .and_then(|(_, rest)| rest.split(|c: char| !c.is_ascii_digit()).next())
        .and_then(|count| count.parse().ok());
    assert!(tools.is_some(), "the header counts the tools");
    assert_eq!(
        app.status,
        status_text::prompt_shown("general", "primary", tools)
    );

    app.execute_slash_command("/prompt frobnicate").await;
    assert_eq!(
        app.status,
        status_text::prompt_unknown_subcommand("frobnicate")
    );
}

// ---------------------------------------------------------------------------
// /toolchain, /skill, /skills, /blueprints
// ---------------------------------------------------------------------------

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn toolchain_unknown_subcommand() {
    let (_g, _e, _t, mut app) = isolated_app();
    app.execute_slash_command("/toolchain frobnicate").await;
    assert_eq!(app.status, status_text::TOOLCHAIN_USAGE);
    assert!(last_message(&app).contains("Unknown subcommand"));
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn skill_family_lists_and_reports_unknown_names() {
    let (_g, _e, _t, mut app) = isolated_app();

    app.execute_slash_command("/skill").await;
    assert_eq!(app.status, status_text::skills_listed("skill"));

    app.execute_slash_command("/skills").await;
    assert_eq!(app.status, status_text::skills_listed("skills"));

    app.execute_slash_command("/skill no-such-skill-xyz").await;
    assert_eq!(
        app.status,
        status_text::skill_not_found("no-such-skill-xyz")
    );
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn blueprints_lists_with_no_installed_blueprints() {
    let (_g, _e, _t, mut app) = isolated_app();
    app.execute_slash_command("/blueprints").await;
    assert_eq!(app.status, status_text::BLUEPRINTS_LIST);
    assert!(last_message(&app).contains("From: /blueprints"));
}

// ---------------------------------------------------------------------------
// /template, /goal
// ---------------------------------------------------------------------------

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn template_family() {
    let (_g, _e, _t, mut app) = isolated_app();

    app.execute_slash_command("/template help").await;
    assert_eq!(app.status, status_text::TEMPLATE_HELP);

    app.execute_slash_command("/template").await;
    assert_eq!(app.status, status_text::TEMPLATE_LISTED);
    assert!(last_message(&app).contains("Available Templates"));
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn goal_family() {
    let (_g, _e, _t, mut app) = isolated_app();

    // `/goal help` is not a subcommand: the unknown arm names it.
    app.execute_slash_command("/goal help").await;
    assert_eq!(app.status, status_text::goal_unknown("help"));

    app.execute_slash_command("/goal show").await;
    assert_eq!(app.status, status_text::GOAL_NONE);
}

// ---------------------------------------------------------------------------
// /mcp connect / disconnect usage
// ---------------------------------------------------------------------------

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn mcp_connect_without_id_is_a_usage_error() {
    let (_g, _e, _t, mut app) = isolated_app();

    app.execute_slash_command("/mcp connect").await;
    assert_eq!(app.status, status_text::mcp_server_usage("connect"));

    app.execute_slash_command("/mcp disconnect").await;
    assert_eq!(app.status, status_text::mcp_server_usage("disconnect"));
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn mcp_discover_and_list_render() {
    let (_g, _e, _t, mut app) = isolated_app();

    app.execute_slash_command("/mcp discover").await;
    assert!(app.mcp_discover.is_some(), "discover must open the dialog");

    app.mcp_discover = None;
    app.execute_slash_command("/mcp").await;
    assert_eq!(app.status, status_text::MCP);
    assert!(last_message(&app).contains("Subcommands: /mcp discover"));
}

// ---------------------------------------------------------------------------
// /system, /tools, /cost, /clip, /name, /undo, /yolo
// ---------------------------------------------------------------------------

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn system_prompt_append_and_show() {
    let (_g, _e, _t, mut app) = isolated_app();

    // A bare `/system` shows the current prompt, or reports none set.
    app.execute_slash_command("/system").await;
    assert!(last_message(&app).contains("From: /system"));

    app.execute_slash_command("/system Be terse.").await;
    assert_eq!(app.status, status_text::SYSTEM_PROMPT_UPDATED);
    assert!(
        app.session
            .agent_info
            .prompt
            .as_deref()
            .is_some_and(|p| p.contains("Be terse.")),
        "the prompt override must be applied"
    );
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn tools_list_and_toggle_unknown() {
    let (_g, _e, _t, mut app) = isolated_app();

    // A bare `/tools` is the help page.
    app.execute_slash_command("/tools").await;
    assert_eq!(app.status, status_text::TOOLS_HELP);

    app.execute_slash_command("/tools list").await;
    assert_eq!(app.status, status_text::TOOLS);
    assert!(last_message(&app).contains("Tool"));

    // An unknown switch is a reported error, not a silent no-op.
    app.execute_slash_command("/tools frobnicate").await;
    assert_eq!(app.status, status_text::TOOLS_ERROR);
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn cost_summary_without_usage() {
    let (_g, _e, _t, mut app) = isolated_app();
    app.execute_slash_command("/cost").await;
    assert_eq!(app.status, status_text::COST_UNAVAILABLE);
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn clip_and_name_and_undo() {
    let (_g, _e, _t, mut app) = isolated_app();

    app.execute_slash_command("/clip").await;
    assert_eq!(app.status, status_text::CLIP_NOTHING);

    app.execute_slash_command("/name my-session").await;
    assert_eq!(
        app.status,
        status_text::CLIP_NOTHING,
        "renaming announces nothing in the status line"
    );

    // No user message in the window yet, so undo reports the miss.
    app.execute_slash_command("/undo").await;
    assert_eq!(app.status, status_text::UNDO_NO_USER_MESSAGE);
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn yolo_toggle() {
    let (_g, _e, _t, mut app) = isolated_app();
    // `/yolo on` sets the state rather than flipping it: repeating it must not
    // turn YOLO back off (the documented "Enable" contract).
    app.execute_slash_command("/yolo on").await;
    assert_eq!(app.status, status_text::yolo_state(true));
    app.execute_slash_command("/yolo on").await;
    assert_eq!(
        app.status,
        status_text::yolo_state(true),
        "repeating `/yolo on` must keep YOLO on"
    );
    // `/yolo off` likewise sets, and repeating it stays off.
    app.execute_slash_command("/yolo off").await;
    assert_eq!(app.status, status_text::yolo_state(false));
    app.execute_slash_command("/yolo off").await;
    assert_eq!(
        app.status,
        status_text::yolo_state(false),
        "repeating `/yolo off` must keep YOLO off"
    );
    // `/yolo status` reports without changing the state.
    app.execute_slash_command("/yolo on").await;
    app.execute_slash_command("/yolo status").await;
    assert_eq!(app.status, status_text::yolo_state(true));
    assert!(last_message(&app).contains("YOLO mode: **enabled**"));
    // A bare `/yolo` still toggles.
    app.execute_slash_command("/yolo").await;
    assert_eq!(app.status, status_text::yolo_state(false));
    // An unknown subcommand is refused without touching the state.
    app.execute_slash_command("/yolo frobnicate").await;
    assert_eq!(app.status, status_text::YOLO_USAGE);
    assert!(last_message(&app).contains("Unknown subcommand"));
}

// ---------------------------------------------------------------------------
// /compact, /compress, /startup, /llmstats
// ---------------------------------------------------------------------------

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn compact_and_compress_without_history() {
    let (_g, _e, _t, mut app) = isolated_app();

    // With no messages there is nothing to compact: both commands report it.
    app.execute_slash_command("/compact").await;
    assert_eq!(app.status, status_text::NO_MESSAGES_TO_COMPACT);

    app.execute_slash_command("/compress").await;
    assert_eq!(app.status, status_text::NO_MESSAGES_TO_COMPACT);
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn startup_and_llmstats() {
    let (_g, _e, _t, mut app) = isolated_app();

    app.execute_slash_command("/startup").await;
    assert!(last_message(&app).contains("From: /startup"));

    app.execute_slash_command("/llmstats").await;
    assert!(last_message(&app).contains("From: /llmstats"));
}

// ---------------------------------------------------------------------------
// /resume, /reload, /help
// ---------------------------------------------------------------------------

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn resume_without_id_opens_the_picker_or_reports_usage() {
    let (_g, _e, _t, mut app) = isolated_app();
    app.execute_slash_command("/resume").await;
    assert!(
        app.history_picker.is_some() || app.status == status_text::NOTHING_TO_RESUME,
        "got {}",
        app.status
    );
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn reload_unknown_subcommand_is_reported() {
    let (_g, _e, _t, mut app) = isolated_app();
    app.execute_slash_command("/reload frobnicate").await;
    assert_eq!(app.status, status_text::RELOAD);
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn help_renders_the_command_reference() {
    let (_g, _e, _t, mut app) = isolated_app();
    app.execute_slash_command("/help").await;
    assert_eq!(app.status, status_text::HELP);
    let text = last_message(&app);
    assert!(text.contains("/help"), "text: {text}");
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn help_lists_plugin_commands_when_present() {
    let (_g, _e, _t, mut app) = isolated_app();
    app.plugin_commands
        .push(codemason_agent::plugin::PluginCommand {
            plugin_id: "demo".to_string(),
            name: "demo-command".to_string(),
            trigger: "demo-command".to_string(),
            description: String::new(),
            prompt: Some("do the thing".to_string()),
        });

    app.execute_slash_command("/help").await;
    let text = last_message(&app);
    assert!(text.contains("Plugin commands:"), "text: {text}");
    assert!(text.contains("/demo-command"), "text: {text}");
    assert!(text.contains("(plugin demo)"), "text: {text}");
}

// ---------------------------------------------------------------------------
// /quit / /exit
// ---------------------------------------------------------------------------

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn quit_asks_then_stops_the_run_loop() {
    let (_g, _e, _t, mut app) = isolated_app();
    app.execute_slash_command("/quit").await;
    assert!(
        app.quit_confirm_open,
        "/quit must ask for confirmation first"
    );
    assert!(app.is_running, "nothing stops while the dialog asks");

    app.quit_confirm_accept();
    assert!(
        !app.is_running,
        "quit must stop the run loop once confirmed"
    );
}

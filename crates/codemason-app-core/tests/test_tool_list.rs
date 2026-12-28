//! `/tools list` names the tools the model is not sent.
//!
//! A session is offered only the forge family of its checkout's hosting
//! system (`codemason_agent::tool::filter_forge_tools`): a GitHub checkout is
//! not sent the `gitlab_*` tools, and a directory with no GitHub or GitLab
//! remote is sent neither family. The report says so in its `Model` column and
//! the GUI draws those tool names in red, which is what
//! [`codemason_app_core::message_blocks::split_tool_list`] turns the report
//! into a transcript block for.
#![allow(unsafe_code)]
#![cfg(test)]
// The isolation harness holds a process-global mutex across the async test body
// so cwd/env mutations cannot interleave.
#![allow(clippy::await_holding_lock)]

use std::collections::HashMap;

use codemason_agent::message::{Message, MessagePart, Role};
use codemason_app_core::app::App;
use codemason_app_core::message_blocks::{
    ToolListRow, ToolModelStatus, TranscriptBlock, message_to_blocks, split_tool_list,
};
use codemason_app_core::status_text;
use codemason_app_core::styled::ThemeColor;
use codemason_app_core::tool_list_view::ToolStatus;

#[path = "slash_support/mod.rs"]
mod slash_support;
#[path = "support/mod.rs"]
mod support;

use slash_support::{app_with_session, enter_project, last_message};

/// Turn the isolated tempdir project into a git checkout whose `origin` remote
/// is `remote`, so the forge the session belongs to is that remote's host.
///
/// `enter_project` leaves a bare `.git` marker that keeps `project_root` from
/// walking up into the workspace checkout. Git's own discovery skips a
/// directory that is not a repository and finds the enclosing checkout (a
/// GitHub one), so the fixture needs a real `git init` of its own for the
/// no-remote case to be a directory with no forge.
fn git_checkout(dir: &std::path::Path, remote: Option<&str>) {
    let _ = std::fs::remove_dir_all(dir.join(".git")); // INTENTIONAL: the marker is replaced
    let mut steps: Vec<Vec<&str>> = vec![vec!["init", "--quiet"]];
    if let Some(url) = remote {
        steps.push(vec!["remote", "add", "origin", url]);
    }
    for args in steps {
        let status = std::process::Command::new("git")
            .args(&args)
            .current_dir(dir)
            .env("GIT_CONFIG_GLOBAL", "/dev/null")
            .env("GIT_CONFIG_SYSTEM", "/dev/null")
            .status()
            .expect("git");
        assert!(status.success(), "git {args:?} in {}", dir.display());
    }
}

/// The `/tools list` report of `app`, split into its rows.
async fn tool_rows(app: &mut App) -> Vec<ToolListRow> {
    app.execute_slash_command("/tools list").await;
    assert_eq!(app.status, status_text::TOOLS);
    split_tool_list(&last_message(app)).expect("`/tools list` is a tool-list report")
}

/// Whether `rows` withholds the tool called `name`.
fn withheld(rows: &[ToolListRow], name: &str) -> bool {
    let row = rows
        .iter()
        .find(|row| row.name == name)
        .unwrap_or_else(|| panic!("no row for {name}"));
    !row.sent_to_model
}

#[tokio::test]
async fn github_checkout_withholds_the_gitlab_tools() {
    let (_guard, _env, temp, mut app) = {
        let (guard, env, temp) = enter_project(r#"{ "defaultAgent": "general" }"#);
        (guard, env, temp, app_with_session())
    };
    git_checkout(temp.path(), Some("https://github.com/acme/app.git"));

    let rows = tool_rows(&mut app).await;

    assert!(
        withheld(&rows, "gitlab_list_issues"),
        "a GitHub checkout is not sent the GitLab tools: {rows:?}"
    );
    assert!(
        !withheld(&rows, "github_list_issues"),
        "a GitHub checkout is sent the GitHub tools: {rows:?}"
    );
    assert!(
        !withheld(&rows, "Bash"),
        "every other tool is sent whichever forge the checkout uses"
    );
}

#[tokio::test]
async fn gitlab_checkout_withholds_the_github_tools() {
    let (_guard, _env, temp, mut app) = {
        let (guard, env, temp) = enter_project(r#"{ "defaultAgent": "general" }"#);
        (guard, env, temp, app_with_session())
    };
    git_checkout(temp.path(), Some("https://gitlab.com/acme/app.git"));

    let rows = tool_rows(&mut app).await;

    assert!(
        withheld(&rows, "github_list_issues"),
        "a GitLab checkout is not sent the GitHub tools: {rows:?}"
    );
    assert!(
        !withheld(&rows, "gitlab_list_issues"),
        "a GitLab checkout is sent the GitLab tools: {rows:?}"
    );
}

#[tokio::test]
async fn a_directory_with_no_forge_withholds_both_families() {
    let (_guard, _env, temp, mut app) = {
        let (guard, env, temp) = enter_project(r#"{ "defaultAgent": "general" }"#);
        (guard, env, temp, app_with_session())
    };
    git_checkout(temp.path(), None);

    let rows = tool_rows(&mut app).await;

    assert!(
        withheld(&rows, "github_list_issues") && withheld(&rows, "gitlab_list_issues"),
        "no forge remote sends neither forge family: {rows:?}"
    );
    assert!(
        !withheld(&rows, "github_reply_review_thread"),
        "the repository-independent review-thread tool is sent from any checkout"
    );
}

#[test]
fn split_tool_list_reads_a_report_and_rejects_anything_else() {
    let report = "From: /tools\n\nTools (2 total):\n\n\
        | Tool | Model | Source | Description |\n\
        | --- | --- | --- | --- |\n\
        | bash | sent | internal | Run a command with an `a\\|b` pipe |\n\
        | gitlab_list_mrs | not sent | internal | List merge requests |\n";
    let rows = split_tool_list(report).expect("rows");
    assert_eq!(
        rows,
        vec![
            ToolListRow {
                name: "bash".to_string(),
                status: ToolModelStatus::Sent,
                sent_to_model: true,
                bundle: None,
                source: "internal".to_string(),
                description: "Run a command with an `a|b` pipe".to_string(),
            },
            ToolListRow {
                name: "gitlab_list_mrs".to_string(),
                status: ToolModelStatus::NotSent,
                sent_to_model: false,
                bundle: None,
                source: "internal".to_string(),
                description: "List merge requests".to_string(),
            },
        ]
    );

    for not_a_report in [
        "From: /tools\n\n## /tools - Tool list\n\n| Subcommand | Description |\n",
        "From: /tools\n[warn] Usage: `/tools list`.",
        "From: /tools\n\nTools (0 total):\n\n| Tool | Source |\n| --- | --- |\n",
        "Some answer that mentions Tools (2 total):",
    ] {
        assert!(
            split_tool_list(not_a_report).is_none(),
            "not a tool-list report: {not_a_report:?}"
        );
    }
}

#[test]
fn the_tool_list_block_draws_withheld_names_in_the_error_colour() {
    let report = "From: /tools\n\nTools (2 total):\n\n\
        | Tool | Model | Source | Description |\n\
        | --- | --- | --- | --- |\n\
        | bash | sent | internal | Run a command |\n\
        | gitlab_list_mrs | not sent | internal | List merge requests |\n";
    let msg = Message::new(
        "s",
        Role::Assistant,
        vec![MessagePart::Text {
            text: report.to_string(),
        }],
    );
    let blocks = message_to_blocks(&msg, &HashMap::<String, (String, u32, u32)>::new(), "/proj");
    let [TranscriptBlock::ToolList(view)] = blocks.as_slice() else {
        panic!("the report is not a tool-list block: {blocks:?}");
    };

    let status_of = |name: &str| {
        view.sections
            .iter()
            .flat_map(|section| section.rows.iter())
            .find(|row| row.name == name)
            .unwrap_or_else(|| panic!("no row for {name}"))
            .status
    };
    assert_eq!(
        status_of("gitlab_list_mrs"),
        ToolStatus::NotSent,
        "a withheld tool reads `not sent`"
    );
    assert_eq!(
        status_of("gitlab_list_mrs").theme_color(),
        Some(ThemeColor::Error),
        "the withheld tool's name is drawn in the error colour"
    );
    assert_eq!(status_of("bash"), ToolStatus::Sent);
    assert_ne!(
        status_of("bash").theme_color(),
        Some(ThemeColor::Error),
        "a tool the model is sent is not drawn in the error colour"
    );
}

// ---------------------------------------------------------------------------
// FR-017: the five Model statuses and their colours
// ---------------------------------------------------------------------------

#[test]
fn split_tool_list_parses_every_model_status_and_rejects_an_unknown_one() {
    let report = "From: /tools\n\nTools (5 total):\n\n\
        | Tool | Model | Source | Description |\n\
        | --- | --- | --- | --- |\n\
        | read | sent | internal | Read a file |\n\
        | git_status | pinned | internal | Git status |\n\
        | webfetch | loaded | internal | Fetch a URL |\n\
        | scheduled_add | deferred | internal | Schedule a run |\n\
        | gitlab_list_issues | not sent | internal | List issues |\n";
    let rows = split_tool_list(report).expect("rows");
    let statuses: Vec<ToolModelStatus> = rows.iter().map(|row| row.status).collect();
    assert_eq!(
        statuses,
        vec![
            ToolModelStatus::Sent,
            ToolModelStatus::Pinned,
            ToolModelStatus::Loaded,
            ToolModelStatus::Deferred,
            ToolModelStatus::NotSent,
        ]
    );
    let advertised: Vec<bool> = rows.iter().map(|row| row.sent_to_model).collect();
    assert_eq!(advertised, vec![true, true, true, false, false]);

    let unknown = "From: /tools\n\nTools (1 total):\n\n\
        | Tool | Model | Source | Description |\n\
        | --- | --- | --- | --- |\n\
        | read | maybe | internal | Read a file |\n";
    assert!(
        split_tool_list(unknown).is_none(),
        "a Model cell outside the five status words is not a tool-list report"
    );
}

#[test]
fn the_tool_list_block_colours_statuses_by_fr017() {
    let report = "From: /tools\n\nTools (5 total):\n\n\
        | Tool | Model | Source | Description |\n\
        | --- | --- | --- | --- |\n\
        | read | sent | internal | Read a file |\n\
        | git_status | pinned | internal | Git status |\n\
        | webfetch | loaded | internal | Fetch a URL |\n\
        | scheduled_add | deferred | internal | Schedule a run |\n\
        | gitlab_list_issues | not sent | internal | List issues |\n";
    let msg = Message::new(
        "s",
        Role::Assistant,
        vec![MessagePart::Text {
            text: report.to_string(),
        }],
    );
    let blocks = message_to_blocks(&msg, &HashMap::<String, (String, u32, u32)>::new(), "/proj");
    let [TranscriptBlock::ToolList(view)] = blocks.as_slice() else {
        panic!("the report is not a tool-list block: {blocks:?}");
    };
    let status_of = |name: &str| {
        view.sections
            .iter()
            .flat_map(|section| section.rows.iter())
            .find(|row| row.name == name)
            .unwrap_or_else(|| panic!("no row for {name}"))
            .status
    };

    // `not sent` keeps the error colour.
    assert_eq!(status_of("gitlab_list_issues"), ToolStatus::NotSent);
    assert_eq!(
        status_of("gitlab_list_issues").theme_color(),
        Some(ThemeColor::Error)
    );
    // `deferred` takes a distinct, non-error colour (the warning colour).
    assert_eq!(status_of("scheduled_add"), ToolStatus::Deferred);
    assert_eq!(
        status_of("scheduled_add").theme_color(),
        Some(ThemeColor::Warning)
    );
    assert_ne!(
        status_of("scheduled_add").theme_color(),
        Some(ThemeColor::Error)
    );
    // `pinned` and `loaded` are muted.
    assert_eq!(status_of("git_status"), ToolStatus::Pinned);
    assert_eq!(
        status_of("git_status").theme_color(),
        Some(ThemeColor::Muted)
    );
    assert_eq!(status_of("webfetch"), ToolStatus::Loaded);
    assert_eq!(status_of("webfetch").theme_color(), Some(ThemeColor::Muted));
    // `sent` is the default colour.
    assert_eq!(status_of("read"), ToolStatus::Sent);
    assert_eq!(status_of("read").theme_color(), None);
}

#[test]
fn the_tool_list_block_carries_the_views_rows_sections_and_counts() {
    let report = "From: /tools\n\nTools (5 total):\n\n\
        5 tools - 1 sent, 1 pinned, 1 loaded, 1 deferred, 1 not sent\n\n\
        | Tool | Model | Source | Description |\n\
        | --- | --- | --- | --- |\n\
        | git_log | deferred | internal | Show history. |\n\
        | read | sent | internal | Read a file. |\n\
        | git_status | pinned | internal | Git status. |\n\
        | webfetch | loaded | internal | Fetch a URL. |\n\
        | gitlab_list_issues | not sent | internal | List issues. |\n";
    let msg = Message::new(
        "s",
        Role::Assistant,
        vec![MessagePart::Text {
            text: report.to_string(),
        }],
    );
    let blocks = message_to_blocks(&msg, &HashMap::<String, (String, u32, u32)>::new(), "/proj");
    let [TranscriptBlock::ToolList(view)] = blocks.as_slice() else {
        panic!("the report is not one tool-list block: {blocks:?}");
    };

    // The optional FR-035 summary line is skipped, not treated as a row.
    let parsed = split_tool_list(report).expect("the report parses");
    assert_eq!(parsed.len(), 5, "the summary line is not a row");
    // The block's rows equal the report's rows, with the same statuses.
    let block_rows: Vec<(&str, ToolStatus)> = view
        .sections
        .iter()
        .flat_map(|section| {
            section
                .rows
                .iter()
                .map(|row| (row.name.as_str(), row.status))
        })
        .collect();
    assert_eq!(block_rows.len(), parsed.len());
    for row in &parsed {
        let found = block_rows
            .iter()
            .find(|(name, _)| *name == row.name)
            .unwrap_or_else(|| panic!("no block row for {}", row.name));
        assert_eq!(found.1, ToolStatus::from_model_status(row.status));
    }
    // The counts come from the same rows as the sections (FR-041).
    assert_eq!(view.counts.sent, 1);
    assert_eq!(view.counts.pinned, 1);
    assert_eq!(view.counts.loaded, 1);
    assert_eq!(view.counts.deferred, 1);
    assert_eq!(view.counts.not_sent, 1);
    assert_eq!(
        view.summary_line(),
        "5 tools - 1 sent, 1 pinned, 1 loaded, 1 deferred, 1 not sent"
    );
    assert!(
        view.sections.iter().all(|section| !section.rows.is_empty()),
        "no empty section"
    );
    // The plain text renders the summary line, the section heading and rows.
    let plain = view.plain_text();
    assert!(plain.starts_with("5 tools - "), "{plain}");
    assert!(plain.contains("other - 5 tools"), "{plain}");
    assert!(plain.contains("gitlab_list_issues"), "{plain}");
}

/// Restores the process-wide lazy mode to `off` when dropped.
struct LazyModeReset;

impl Drop for LazyModeReset {
    fn drop(&mut self) {
        codemason_config::tools_lazy_load::set_mode(codemason_config::LazyLoadMode::Off);
    }
}

#[tokio::test]
async fn tool_list_statuses_match_the_adopted_set_with_a_pinned_and_a_loaded_bundle() {
    let _reset = LazyModeReset;
    let (_guard, _env, temp) = enter_project(
        r#"{ "defaultAgent": "general", "tools": { "lazy_load": { "always_load": ["git"] } } }"#,
    );
    git_checkout(temp.path(), None);
    let mut app = app_with_session();

    // Start an epoch in lazy mode: the pinned bundle lands in the base set.
    app.execute_slash_command("/tools lazy on").await;
    let session_id = app.session.session_id.clone().expect("session id");
    // Load one bundle into the adopted set, as `load_tools` would.
    let set = app
        .session_processor
        .adopted_sets()
        .get(&session_id)
        .expect("the mode change started an epoch");
    let web = set
        .catalogue()
        .get("web")
        .expect("web bundle")
        .tools
        .clone();
    app.session_processor
        .adopted_sets()
        .append(&session_id, "web", web)
        .expect("the session has a set");

    let rows = tool_rows(&mut app).await;
    assert_eq!(
        rows.len(),
        app.session_processor.tool_registry.list().len(),
        "in lazy mode every registered tool keeps its row (FR-030 row count unchanged)"
    );
    let status = |name: &str| {
        rows.iter()
            .find(|row| row.name == name)
            .unwrap_or_else(|| panic!("no row for {name}"))
            .status
    };
    assert_eq!(status("read"), ToolModelStatus::Sent, "a core tool is sent");
    assert_eq!(
        status("git_status"),
        ToolModelStatus::Pinned,
        "an always_load bundle's tool is pinned"
    );
    assert_eq!(
        status("webfetch"),
        ToolModelStatus::Loaded,
        "a loaded bundle's tool is loaded"
    );
    assert_eq!(
        status("scheduled_add"),
        ToolModelStatus::Deferred,
        "a deferred tool"
    );
    assert_eq!(
        status("github_list_issues"),
        ToolModelStatus::NotSent,
        "a forge family withheld on a no-forge checkout is not sent"
    );
    let report = last_message(&app);
    assert!(
        report.contains(&format!("Tools ({} total):", rows.len())),
        "the FR-030 header keeps its total: {}",
        report.lines().next().unwrap_or_default()
    );
}

// ---------------------------------------------------------------------------
// NFR-005: one build per command; the GUI block reuses the built view
// ---------------------------------------------------------------------------

#[tokio::test]
async fn the_gui_block_reuses_the_view_built_by_the_command_and_its_rows_equal_the_record() {
    let (_guard, _env, _temp) = enter_project(r#"{ "defaultAgent": "general" }"#);
    let mut app = app_with_session();
    app.execute_slash_command("/tools list").await;
    assert_eq!(app.status, status_text::TOOLS);
    let record = last_message(&app);
    let record_rows = split_tool_list(&record).expect("the record parses");
    let message = app.session.messages.last().expect("the reply message");
    let view = app
        .session
        .tool_list_views
        .get(&message.id)
        .expect("the command kept the view beside its message");

    // Every record row is a view row with the same status, in the same order.
    let view_rows: Vec<(String, ToolStatus)> = view
        .sections
        .iter()
        .flat_map(|section| {
            section
                .rows
                .iter()
                .map(|row| (row.name.clone(), row.status))
        })
        .collect();
    let parsed: Vec<(String, ToolStatus)> = record_rows
        .iter()
        .map(|row| (row.name.clone(), ToolStatus::from_model_status(row.status)))
        .collect();
    assert_eq!(
        view_rows, parsed,
        "the GUI block's rows equal the record's rows"
    );

    // The GUI block built for that message carries the stored view, so its
    // sections are the real bundles (not the `other` fallback the flat record
    // alone could give).
    let blocks = codemason_app_core::message_blocks::message_to_blocks_with_view(
        message,
        &app.tool_step_map,
        &app.cwd,
        app.session.tool_list_views.get(&message.id),
    );
    let [TranscriptBlock::ToolList(block_view)] = blocks.as_slice() else {
        panic!("the reply is not a tool-list block: {blocks:?}");
    };
    assert_eq!(block_view.sections, view.sections);
    assert!(
        block_view
            .sections
            .iter()
            .any(|section| section.name == "git"),
        "the stored view keeps the bundle sections: {:?}",
        block_view
            .sections
            .iter()
            .map(|section| section.name.as_str())
            .collect::<Vec<_>>()
    );
    assert_eq!(
        block_view
            .sections
            .first()
            .map(|section| section.name.as_str()),
        Some("core")
    );

    // Without the stored view the block rebuilds from the record rows - the
    // same rows, and the same summary line.
    let rebuilt = message_to_blocks(message, &app.tool_step_map, &app.cwd);
    let [TranscriptBlock::ToolList(rebuilt_view)] = rebuilt.as_slice() else {
        panic!("the rebuild is not a tool-list block");
    };
    assert_eq!(rebuilt_view.summary_line(), block_view.summary_line());
    assert_eq!(rebuilt_view.total, block_view.total);
}

// ---------------------------------------------------------------------------
// FR-039: the plain-text frontends print the fixed-width table
// ---------------------------------------------------------------------------

#[test]
fn test_message_to_lines_renders_the_tool_list_as_fixed_width_columns() {
    let report = "From: /tools\n\nTools (5 total):\n\n\
        5 tools - 2 sent, 1 pinned, 1 deferred, 1 not sent\n\n\
        | Tool | Model | Source | Description |\n\
        | --- | --- | --- | --- |\n\
        | read | sent | internal | Read a file |\n\
        | Bash | sent | internal | Run a command |\n\
        | git_status | pinned | internal | Git status |\n\
        | scheduled_add | deferred | internal | Schedule a run |\n\
        | gitlab_list_issues | not sent | internal | List issues |\n";
    let msg = Message::new(
        "s",
        Role::Assistant,
        vec![MessagePart::Text {
            text: report.to_string(),
        }],
    );
    let lines = codemason_app_core::message_lines::message_to_lines(
        &msg,
        &HashMap::<String, (String, u32, u32)>::new(),
        &HashMap::<String, String>::new(),
        "/proj",
    );
    let text = lines
        .iter()
        .map(|line| line.text())
        .collect::<Vec<_>>()
        .join("\n");

    // The Markdown record is not printed; the fixed-width table is.
    assert!(
        !text.contains("| Tool |"),
        "the Markdown record is not printed: {text}"
    );
    assert!(
        text.contains("5 tools - 2 sent"),
        "the summary line: {text}"
    );
    assert!(
        text.contains("other - 5 tools"),
        "the section heading: {text}"
    );
    assert!(text.contains("gitlab_list_issues"), "{text}");

    // Every line fits the plain-text width beside the assistant prefix, so no
    // row wraps.
    let limit = codemason_app_core::tool_list_view::PLAIN_TEXT_WIDTH + 2;
    for line in text.lines() {
        assert!(
            line.chars().count() <= limit,
            "a row past {limit} characters: {line:?}"
        );
    }
}

// ---------------------------------------------------------------------------
// FR-041 / NFR-005: one row per registered tool in every lazy mode
// ---------------------------------------------------------------------------

#[tokio::test]
async fn tools_list_before_the_first_request_reads_the_base_set_lazy_mode_will_send() {
    let _reset = LazyModeReset;
    let (_guard, _env, temp) = enter_project(r#"{ "defaultAgent": "general" }"#);
    git_checkout(temp.path(), None);
    let mut app = app_with_session();
    let session_id = app.session.session_id.clone().expect("session id");
    // Lazy loading is on and the session has sent no request yet, so it holds no
    // epoch (FR-016). The report must still name the base set lazy mode
    // advertises, not read the eager array as every tool sent.
    codemason_config::tools_lazy_load::set_mode(codemason_config::LazyLoadMode::On);
    assert!(
        app.session_processor
            .adopted_sets()
            .get(&session_id)
            .is_none(),
        "the session has no stored epoch before its first request"
    );

    let rows = tool_rows(&mut app).await;
    let status = |name: &str| {
        rows.iter()
            .find(|row| row.name == name)
            .unwrap_or_else(|| panic!("no row for {name}"))
            .status
    };
    assert_eq!(status("read"), ToolModelStatus::Sent, "a core tool is sent");
    assert_eq!(
        status("git_status"),
        ToolModelStatus::Deferred,
        "a deferred bundle's tool is not sent before load_tools asks for it"
    );
    let deferred = rows
        .iter()
        .filter(|row| row.status == ToolModelStatus::Deferred)
        .count();
    assert!(
        deferred > 0,
        "lazy mode defers the bundle tools: {deferred} deferred of {}",
        rows.len()
    );
    assert!(
        rows.len() > deferred,
        "the base set is sent beside the deferred tools"
    );
    assert!(
        app.session_processor
            .adopted_sets()
            .get(&session_id)
            .is_none(),
        "reading the list installs no adopted set (FR-016)"
    );
}

#[tokio::test]
async fn tools_list_reports_one_row_per_registered_tool_in_every_lazy_mode() {
    for mode in ["off", "on", "auto:1"] {
        let (_guard, _env, _t) = enter_project(r#"{ "defaultAgent": "general" }"#);
        let mut app = app_with_session();
        let _reset = LazyModeReset;
        app.execute_slash_command(&format!("/tools lazy {mode}"))
            .await;
        app.execute_slash_command("/tools list").await;
        assert_eq!(app.status, status_text::TOOLS, "mode `{mode}`");
        let text = last_message(&app);
        let rows = split_tool_list(&text).expect("the report parses");
        let registered = app.session_processor.tool_registry.definitions().len();
        assert_eq!(
            rows.len(),
            registered,
            "one row per registered tool in mode `{mode}`"
        );
        assert_eq!(rows.len(), 159, "the default registry's 159 tools");
        assert!(
            text.contains(&format!("Tools ({registered} total):")),
            "the FR-030 header keeps the registered total in mode `{mode}`"
        );
        // The view built beside the record holds the same rows.
        let message = app.session.messages.last().expect("the reply message");
        let view = app
            .session
            .tool_list_views
            .get(&message.id)
            .expect("the command kept the view beside its message");
        let view_rows: usize = view.sections.iter().map(|section| section.rows.len()).sum();
        assert_eq!(
            view_rows,
            rows.len(),
            "the view holds the record's rows in mode `{mode}`"
        );
        assert_eq!(view.total, registered, "the view's total is unchanged");
    }
}

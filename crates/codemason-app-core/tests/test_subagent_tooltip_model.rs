//! The Sessions pane's sub-agent row tooltip names the provider/model in
//! operation in the sub-agent: the `Model` fact carries the model the task
//! registry resolved at spawn, for a running sub-agent and for its finished
//! history row.
//!
//! Everything is written under the git-ignored
//! `target/temp/test_subagent_tooltip_model/` tree only.

use std::path::{Path, PathBuf};

use codemason_agent::task::{ReportStatus, TaskEntry, TaskStatus};
use codemason_app_core::agent_rows::tip;
use codemason_app_core::app::{App, CompletedTaskRow};
use codemason_app_core::sessions_sidebar_state::{SidebarRow, build_rows, refresh_if_dirty};
use codemason_storage::SessionKind;

#[path = "support/mod.rs"]
mod support;

/// A fresh scratch project under `target/temp/test_subagent_tooltip_model/<test>`.
fn workspace(test: &str) -> PathBuf {
    let dir = PathBuf::from(env!("CARGO_MANIFEST_DIR"))
        .join("../../target/temp/test_subagent_tooltip_model")
        .join(test);
    let _ = std::fs::remove_dir_all(&dir); // INTENTIONAL: may not exist yet
    std::fs::create_dir_all(dir.join(".codemason")).expect("workspace");
    dir.canonicalize().expect("canonical workspace")
}

/// An app over `ws` with one open top-level session: `(app, primary)`.
fn app_with_primary(ws: &Path) -> (App, String) {
    let mut app = support::make_app();
    app.cwd_path = ws.to_path_buf();
    app.cwd = ws.display().to_string();
    app.sidebar.visible = true;
    let primary = app
        .session_processor
        .session_manager
        .create_session(ws.to_path_buf())
        .expect("primary session")
        .id;
    app.session.session_id = Some(primary.clone());
    (app, primary)
}

/// A child session of `parent`.
fn child(app: &App, ws: &Path, parent: &str) -> String {
    app.session_processor
        .session_manager
        .create_child_session(ws.to_path_buf(), parent, SessionKind::Subagent)
        .expect("child session")
        .id
}

/// The rows after a full refresh.
fn fresh_rows(app: &mut App) -> Vec<SidebarRow> {
    app.sidebar.dirty = true;
    refresh_if_dirty(app);
    build_rows(app)
}

#[tokio::test]
async fn test_subagent_tooltip_shows_running_model() {
    let ws = workspace("running");
    let (mut app, primary) = app_with_primary(&ws);
    let child = child(&app, &ws, &primary);
    let now = chrono::Utc::now();
    app.active_tasks.push(TaskEntry {
        id: format!("task-{child}"),
        parent_session_id: primary.clone(),
        child_session_id: child.clone(),
        agent_name: "explore".to_string(),
        task_prompt: "map the crate".to_string(),
        model: Some("anthropic/claude-sonnet-4".to_string()),
        background: true,
        detached: false,
        status: TaskStatus::Running,
        result: None,
        error: None,
        created_at: now,
        completed_at: None,
        reported: false,
        waiter_count: 0,
        output_file: None,
        report_status: ReportStatus::default(),
        time_bound_secs: None,
    });
    let rows = fresh_rows(&mut app);
    let running = rows
        .iter()
        .find(|r| matches!(r, SidebarRow::SubAgent { .. }))
        .expect("running sub-agent row");
    let tip = tip(&app, running).expect("an agent row has a tooltip");
    assert!(
        tip.fields
            .iter()
            .any(|f| f.label == "Model" && f.value == "anthropic/claude-sonnet-4"),
        "the tooltip names the model in operation: {:?}",
        tip.fields
    );
}

#[tokio::test]
async fn test_subagent_tooltip_shows_finished_model() {
    let ws = workspace("finished");
    let (mut app, primary) = app_with_primary(&ws);
    let done = child(&app, &ws, &primary);
    let now = chrono::Utc::now();
    app.agents_history.push_front(CompletedTaskRow {
        id: format!("task-{done}"),
        child_session_id: done,
        parent_session_id: primary.clone(),
        agent_name: "finder".to_string(),
        model: Some("openai/gpt-4o".to_string()),
        task_prompt: "find".to_string(),
        status: TaskStatus::Completed,
        background: false,
        detached: false,
        created_at: now,
        completed_at: now,
        report_status: ReportStatus::default(),
        output_file: None,
    });
    let rows = fresh_rows(&mut app);
    let finished = rows
        .iter()
        .find(|r| matches!(r, SidebarRow::FinishedSubAgent { .. }))
        .expect("finished sub-agent row");
    let tip = tip(&app, finished).expect("an agent row has a tooltip");
    assert!(
        tip.fields
            .iter()
            .any(|f| f.label == "Model" && f.value == "openai/gpt-4o"),
        "the tooltip names the model the sub-agent ran with: {:?}",
        tip.fields
    );
}

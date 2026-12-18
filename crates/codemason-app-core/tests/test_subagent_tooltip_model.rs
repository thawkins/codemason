//! The Sessions pane's sub-agent row tooltip names the provider/model in
//! operation in the sub-agent: the `Model` fact carries the model the task
//! registry resolved at spawn, for a running sub-agent and for its finished
//! history row.
//!
//! Everything is written under the git-ignored
//! `target/temp/test_subagent_tooltip_model/` tree only.

use std::path::{Path, PathBuf};
use std::time::Duration;

use codemason_agent::event::Event;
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

/// A real `spawn_background` through the task registry: its `SubagentStart`
/// paints the model on the live row and its `SubagentComplete` snapshots the
/// model into the finished history row.
#[tokio::test]
async fn test_real_spawn_events_paint_the_model_and_keep_it_in_history() {
    let ws = workspace("spawn-events");
    let mut app = support::make_app();
    app.cwd_path = ws.clone();
    app.cwd = ws.display().to_string();
    let manager = support::attach_runtime(&mut app, 30);
    let parent = app.session.session_id.clone().expect("primary session");
    let expected_model = "leader-test-unregistered/none";
    let mut rx = app.event_bus.subscribe();

    let entry = manager
        .spawn_background(
            &parent,
            "explore",
            "do the work",
            Some(expected_model),
            &ws,
            None,
        )
        .await
        .expect("spawn accepted");
    assert_eq!(
        entry.model.as_deref(),
        Some(expected_model),
        "the spawned entry records the effective model"
    );

    let deadline = tokio::time::Instant::now() + Duration::from_secs(10);
    let mut saw_start = false;
    loop {
        let event = tokio::time::timeout_at(deadline, rx.recv())
            .await
            .expect("sub-agent lifecycle event in time")
            .expect("event bus open");
        let is_start =
            matches!(&event, Event::SubagentStart { task_id, .. } if *task_id == entry.id);
        let is_complete =
            matches!(&event, Event::SubagentComplete { task_id, .. } if *task_id == entry.id);
        app.handle_event(event).await;
        if is_start {
            saw_start = true;
            let row = app
                .active_tasks
                .iter()
                .find(|t| t.id == entry.id)
                .expect("SubagentStart paints a live row");
            assert_eq!(
                row.model.as_deref(),
                Some(expected_model),
                "the live row carries the model read from the registry"
            );
        }
        if is_complete {
            break;
        }
    }
    assert!(saw_start, "the spawn's SubagentStart was handled");
    assert!(
        app.active_tasks.iter().all(|t| t.id != entry.id),
        "SubagentComplete retires the live row"
    );
    let done = app
        .agents_history
        .iter()
        .find(|r| r.id == entry.id)
        .expect("SubagentComplete records the finished history row");
    assert_eq!(
        done.model.as_deref(),
        Some(expected_model),
        "the history row keeps the model"
    );
}

/// When the start event missed the model (the registry entry was not seen at
/// start time), the completion path backfills it from the registry before the
/// row is snapshotted into history.
#[tokio::test]
async fn test_completion_backfills_model_from_registry_when_start_missed() {
    let ws = workspace("backfill");
    let mut app = support::make_app();
    app.cwd_path = ws.clone();
    app.cwd = ws.display().to_string();
    let manager = support::attach_runtime(&mut app, 30);
    let parent = app.session.session_id.clone().expect("primary session");
    let child = child(&app, &ws, &parent);
    let task_id = format!("task-{child}");
    let now = chrono::Utc::now();
    let row = TaskEntry {
        id: task_id.clone(),
        parent_session_id: parent.clone(),
        child_session_id: child.clone(),
        agent_name: "explore".to_string(),
        task_prompt: "work".to_string(),
        model: None,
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
    };
    app.active_tasks.push(row.clone());
    let mut registered = row;
    registered.model = Some("anthropic/claude-sonnet-4".to_string());
    let _flag = manager.insert_task_for_test(registered);

    app.handle_event(Event::SubagentComplete {
        session_id: parent,
        task_id: task_id.clone(),
        child_session_id: child,
        summary: "done".to_string(),
        success: true,
        duration_ms: 5,
        finish_reason: "stop".to_string(),
        status: "completed".to_string(),
        output_file: None,
    })
    .await;

    let done = app
        .agents_history
        .iter()
        .find(|r| r.id == task_id)
        .expect("the finished history row is recorded");
    assert_eq!(
        done.model.as_deref(),
        Some("anthropic/claude-sonnet-4"),
        "the model is backfilled from the registry before history is snapshotted"
    );
}

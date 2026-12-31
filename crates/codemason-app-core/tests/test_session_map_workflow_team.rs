//! The Sessions pane shows the team of a workflow step like any other team: the
//! leader is below the session that started the run, and each teammate below the
//! leader. The run's session is the parent of the team's leader.

use std::path::{Path, PathBuf};

use codemason_agent::permission::PermissionRequest;
use codemason_agent::task::{TaskEntry, TaskStatus};
use codemason_agent::team::{MemberStatus, TeamMember, TeamStatus, TeamStore};
use codemason_app_core::agent_rows::awaits_user;
use codemason_app_core::app::App;
use codemason_app_core::sessions_sidebar_state::{
    LeaderState, SidebarRow, build_rows, refresh_if_dirty, session_agents,
};
use codemason_storage::SessionKind;
use std::sync::Arc;

#[path = "support/mod.rs"]
mod support;

/// A scratch project of its own, which is there as long as the first value is.
fn workspace() -> (tempfile::TempDir, PathBuf) {
    let scratch = crate::test_temp_dir().expect("scratch dir");
    std::fs::create_dir_all(scratch.path().join(".codemason")).expect("workspace");
    let dir = scratch.path().canonicalize().expect("canonical workspace");
    (scratch, dir)
}

/// Points `app` at `ws` and turns the sidebar on.
fn pin_to(app: &mut App, ws: &Path) {
    app.cwd_path = ws.to_path_buf();
    app.cwd = ws.display().to_string();
    app.sidebar.visible = true;
}

/// An app over `ws` with one top-level session, which stands for the run's session:
/// `(app, run_session)`.
fn app_with_run(ws: &Path) -> (App, String) {
    let mut app = support::make_app();
    pin_to(&mut app, ws);
    let run = app
        .session_processor
        .session_manager
        .create_session(ws.to_path_buf())
        .expect("run session")
        .id;
    app.session.session_id = Some(run.clone());
    (app, run)
}

/// A team led by a child of `parent`, with one idle teammate per name in `members`,
/// as a workflow step makes it. Returns the leader's session and the team's directory.
fn add_team(
    app: &mut App,
    ws: &Path,
    parent: &str,
    team: &str,
    members: &[&str],
) -> (String, PathBuf) {
    let sessions = &app.session_processor.session_manager;
    let leader = sessions
        .create_child_session(ws.to_path_buf(), parent, SessionKind::Subagent)
        .expect("leader session")
        .id;
    let mut store = TeamStore::create(team, &leader, ws, true).expect("create team");
    for (n, name) in members.iter().enumerate() {
        let session = sessions
            .create_child_session(ws.to_path_buf(), &leader, SessionKind::Teammate)
            .expect("teammate session")
            .id;
        let mut member = TeamMember::new(*name, format!("tm-{:03}", n + 1), "general");
        member.session_id = Some(session);
        member.status = MemberStatus::Idle;
        store.config.members.push(member);
    }
    store.save().expect("save team");
    (leader, store.dir.clone())
}

/// A running task of the team leader `leader`, spawned by `parent`, as a live leader
/// has; without one the leader is not running.
fn running_leader(parent: &str, leader: &str) -> TaskEntry {
    TaskEntry {
        id: format!("task-{leader}"),
        parent_session_id: parent.to_string(),
        child_session_id: leader.to_string(),
        agent_name: "team-leader".to_string(),
        task_prompt: "lead the team".to_string(),
        model: None,
        background: true,
        detached: false,
        status: TaskStatus::Running,
        result: None,
        error: None,
        created_at: chrono::Utc::now(),
        completed_at: None,
        reported: false,
        waiter_count: 0,
        output_file: None,
        report_status: codemason_agent::task::ReportStatus::default(),
        time_bound_secs: None,
    }
}

/// Marks the team in `dir` as disbanded, as its leader does when it cleans up.
fn disband(dir: &Path) {
    let mut store = TeamStore::load(dir).expect("load team");
    store.config.status = TeamStatus::Disbanded;
    store.save().expect("save team");
}

/// The sidebar rows after a full refresh.
fn fresh_rows(app: &mut App) -> Vec<SidebarRow> {
    app.sidebar.dirty = true;
    refresh_if_dirty(app);
    build_rows(app)
}

/// Index of the row of session `id`.
fn session_at(rows: &[SidebarRow], id: &str) -> usize {
    rows.iter()
        .position(|r| matches!(r, SidebarRow::Session { id: row, .. } if row == id))
        .expect("session row")
}

/// Index of the leader row of `leader`.
fn leader_at(rows: &[SidebarRow], leader: &str) -> usize {
    rows.iter()
        .position(
            |r| matches!(r, SidebarRow::TeamLeader { session_id, .. } if session_id == leader),
        )
        .expect("leader row")
}

/// Number of teammate rows.
fn teammate_rows(rows: &[SidebarRow]) -> usize {
    rows.iter()
        .filter(|r| matches!(r, SidebarRow::Teammate { .. }))
        .count()
}

#[test]
fn the_leader_is_below_the_session_that_started_the_run() {
    let (_scratch, ws) = workspace();
    let (mut app, run) = app_with_run(&ws);
    let (leader, _) = add_team(&mut app, &ws, &run, "pair", &["al"]);
    let rows = fresh_rows(&mut app);
    assert!(leader_at(&rows, &leader) > session_at(&rows, &run));
}

#[test]
fn each_teammate_has_a_row_below_the_leader() {
    let (_scratch, ws) = workspace();
    let (mut app, run) = app_with_run(&ws);
    let (leader, _) = add_team(&mut app, &ws, &run, "pair", &["al", "bo"]);
    let rows = fresh_rows(&mut app);
    assert_eq!(teammate_rows(&rows), 2);
    assert!(leader_at(&rows, &leader) > session_at(&rows, &run));
}

#[test]
fn after_the_team_is_removed_the_leader_is_finished_and_has_no_teammates() {
    let (_scratch, ws) = workspace();
    let (mut app, run) = app_with_run(&ws);
    let (leader, dir) = add_team(&mut app, &ws, &run, "pair", &["al", "bo"]);
    app.active_tasks.push(running_leader(&run, &leader));
    let rows = fresh_rows(&mut app);
    assert_eq!(teammate_rows(&rows), 2);

    // The leader cleaned its team up and finished.
    disband(&dir);
    app.active_tasks.clear();
    let rows = fresh_rows(&mut app);
    assert_eq!(teammate_rows(&rows), 0, "rows: {rows:?}");
    let at = leader_at(&rows, &leader);
    assert!(
        matches!(
            &rows[at],
            SidebarRow::TeamLeader {
                state: LeaderState::Done,
                ..
            }
        ),
        "rows: {rows:?}"
    );
}

#[test]
fn the_leader_is_there_after_a_restart_of_the_app() {
    let (_scratch, ws) = workspace();
    let (mut app, run) = app_with_run(&ws);
    let (leader, _) = add_team(&mut app, &ws, &run, "pair", &["al"]);
    app.active_tasks.push(running_leader(&run, &leader));
    let _ = fresh_rows(&mut app);

    // A fresh App over the same database and project: no tasks, no managers.
    let mut fresh = support::make_app_with_storage(Arc::clone(&app.storage));
    drop(app);
    pin_to(&mut fresh, &ws);
    let rows = fresh_rows(&mut fresh);
    let at = leader_at(&rows, &leader);
    assert!(
        rows[..at]
            .iter()
            .any(|r| matches!(r, SidebarRow::Session { id, .. } if *id == run))
    );
}

#[test]
fn after_a_resume_only_the_new_team_is_shown() {
    let (_scratch, ws) = workspace();
    let (mut app, run) = app_with_run(&ws);
    // The first attempt's team was interrupted; the resume starts a new one.
    let (first, first_dir) = add_team(&mut app, &ws, &run, "pair-1", &["al", "bo"]);
    disband(&first_dir);
    let (second, _) = add_team(&mut app, &ws, &run, "pair-2", &["cy"]);
    app.active_tasks.push(running_leader(&run, &second));
    let rows = fresh_rows(&mut app);
    assert!(leader_at(&rows, &first) < leader_at(&rows, &second));
    assert_eq!(teammate_rows(&rows), 1, "rows: {rows:?}");
}

#[test]
fn of_finished_leaders_of_workflows_the_3_newest_stay() {
    let (_scratch, ws) = workspace();
    let (mut app, run) = app_with_run(&ws);
    for n in 0..4 {
        let (_, dir) = add_team(&mut app, &ws, &run, &format!("pair-{n}"), &["al"]);
        disband(&dir);
    }
    // The session map keeps the 3 newest finished agents below a session.
    let _ = fresh_rows(&mut app);
    let rows = session_agents(&app, &run);
    let leaders = rows
        .iter()
        .filter(|r| matches!(r, SidebarRow::TeamLeader { .. }))
        .count();
    assert_eq!(leaders, 3, "rows: {rows:?}");
}

#[test]
fn a_teammate_that_asks_for_permission_is_marked_and_can_be_answered() {
    let (_scratch, ws) = workspace();
    let (mut app, run) = app_with_run(&ws);
    let (leader, _) = add_team(&mut app, &ws, &run, "pair", &["al"]);
    app.active_tasks.push(running_leader(&run, &leader));
    let rows = fresh_rows(&mut app);
    let teammate = rows
        .iter()
        .find_map(|r| match r {
            SidebarRow::Teammate {
                session_id: Some(id),
                name,
                ..
            } if name == "al" => Some(id.clone()),
            _ => None,
        })
        .expect("teammate session");
    assert!(!rows.iter().any(
        |r| matches!(r, SidebarRow::Teammate { session_id: Some(id), .. } if *id == teammate)
            && awaits_user(&app, r)
    ));

    // The teammate asks for permission to run a command.
    app.session.permission_queue.push_back(PermissionRequest {
        id: format!("p-{teammate}"),
        session_id: teammate.clone(),
        permission: "bash".to_string(),
        patterns: vec!["ls".to_string()],
        metadata: serde_json::Value::Null,
        tool_call_id: None,
    });
    let rows = fresh_rows(&mut app);
    let marked = rows.iter().find(
        |r| matches!(r, SidebarRow::Teammate { session_id: Some(id), .. } if *id == teammate),
    );
    assert!(
        marked.is_some_and(|row| awaits_user(&app, row)),
        "rows: {rows:?}"
    );
    // Answering it removes the mark.
    app.session.permission_queue.clear();
    let rows = fresh_rows(&mut app);
    let row = rows.iter().find(
        |r| matches!(r, SidebarRow::Teammate { session_id: Some(id), .. } if *id == teammate),
    );
    assert!(row.is_some_and(|row| !awaits_user(&app, row)));
}

#[test]
fn a_team_of_a_job_is_not_on_the_map() {
    let (_scratch, ws) = workspace();
    let (mut app, run) = app_with_run(&ws);
    // A job's run has its own session, of the kind a top-level list leaves out.
    let job = "job-run";
    app.storage
        .create_session_with(
            job,
            &ws.display().to_string(),
            None,
            codemason_storage::SessionKind::ScheduledRun,
        )
        .expect("job session");
    let (leader, _) = add_team(&mut app, &ws, job, "job-team", &["al"]);
    app.active_tasks.push(running_leader(job, &leader));
    let rows = fresh_rows(&mut app);
    assert!(leader_row_of(&rows, &leader).is_none(), "rows: {rows:?}");
    assert!(
        rows.iter()
            .any(|r| matches!(r, SidebarRow::Session { id, .. } if *id == run))
    );
}

/// The leader row of `leader`, if listed.
fn leader_row_of<'a>(rows: &'a [SidebarRow], leader: &str) -> Option<&'a SidebarRow> {
    rows.iter()
        .find(|r| matches!(r, SidebarRow::TeamLeader { session_id, .. } if session_id == leader))
}

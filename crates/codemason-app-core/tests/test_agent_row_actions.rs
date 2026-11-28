//! The Sessions pane's agent row actions (`agent_rows`): the run/pause
//! toggle's state per row kind, confirm-then-act for Pause, Run and Delete,
//! the cascade on a leader, plan approval from the row menu, the status
//! tooltip of every row kind, and the finished sub-agent and background
//! shell task rows.
//!
//! Sessions live in in-memory storage; teams are written under the
//! git-ignored `target/temp/test_agent_row_actions/` tree only.

use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};

use codemason_agent::task::{ReportStatus, TaskEntry, TaskStatus};
use codemason_agent::team::{MemberStatus, PlanStatus, TeamManager, TeamMember, TeamStore};
use codemason_app_core::agent_rows::{
    AgentTarget, AgentVerb, RowRequest, Toggle, request, request_row, target_of, toggle_of, tooltip,
};
use codemason_app_core::app::{App, BgTaskView, CompletedTaskRow, RowAction};
use codemason_app_core::input_event::{Key, KeyInput, Modifiers};
use codemason_app_core::sessions_sidebar_state::{
    SidebarRow, build_rows, open_row_menu, refresh_if_dirty, shell_label,
};
use codemason_storage::SessionKind;

#[path = "support/mod.rs"]
mod support;

/// A fresh scratch project under `target/temp/test_agent_row_actions/<test>`.
fn workspace(test: &str) -> PathBuf {
    let dir = PathBuf::from(env!("CARGO_MANIFEST_DIR"))
        .join("../../target/temp/test_agent_row_actions")
        .join(test);
    let _ = std::fs::remove_dir_all(&dir); // INTENTIONAL: may not exist yet
    std::fs::create_dir_all(dir.join(".codemason")).expect("workspace");
    dir.canonicalize().expect("canonical workspace")
}

/// An app over `ws` with one top-level session: `(app, primary)`.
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
fn child(app: &App, ws: &Path, parent: &str, kind: SessionKind) -> String {
    app.session_processor
        .session_manager
        .create_child_session(ws.to_path_buf(), parent, kind)
        .expect("child session")
        .id
}

/// A task of `agent` in `child`, spawned by `parent`, in `status`.
fn task(parent: &str, child: &str, agent: &str, status: TaskStatus) -> TaskEntry {
    TaskEntry {
        id: format!("task-{child}"),
        parent_session_id: parent.to_string(),
        child_session_id: child.to_string(),
        agent_name: agent.to_string(),
        task_prompt: "review the parser\nin detail".to_string(),
        background: true,
        detached: false,
        status,
        result: None,
        error: None,
        created_at: chrono::Utc::now(),
        completed_at: None,
        reported: false,
        waiter_count: 2,
        output_file: None,
        report_status: ReportStatus::default(),
        time_bound_secs: None,
    }
}

/// A leader child session of `parent` leading Active team `team` with one
/// member per `(name, status)`: `(leader session, team dir)`.
fn add_leader(
    app: &mut App,
    ws: &Path,
    parent: &str,
    team: &str,
    members: &[(&str, MemberStatus)],
) -> (String, PathBuf) {
    let leader = child(app, ws, parent, SessionKind::Subagent);
    let mut store = TeamStore::create(team, &leader, ws, true).expect("create team");
    for (n, (name, status)) in members.iter().enumerate() {
        let session = child(app, ws, &leader, SessionKind::Teammate);
        let mut member = TeamMember::new(*name, format!("tm-{:03}", n + 1), "reviewer");
        member.session_id = Some(session);
        member.status = *status;
        member.spawn_prompt = Some("check the tests\nthoroughly".to_string());
        store.config.members.push(member);
    }
    store.save().expect("save team");
    app.active_tasks
        .push(task(parent, &leader, "team-leader", TaskStatus::Running));
    (leader, store.dir.clone())
}

/// Binds a manager for team `team` led by `leader` at `dir`.
fn bind(app: &App, team: &str, leader: &str, dir: &Path) -> Arc<TeamManager> {
    let manager = TeamManager::new(
        team,
        leader,
        dir.to_path_buf(),
        Arc::clone(&app.session_processor),
        app.event_bus.clone(),
    )
    .into_arc();
    assert!(
        app.session_processor
            .team_managers
            .bind(Arc::clone(&manager))
            .is_ok()
    );
    manager
}

/// The rows after a full refresh.
fn fresh_rows(app: &mut App) -> Vec<SidebarRow> {
    app.sidebar.dirty = true;
    refresh_if_dirty(app);
    build_rows(app)
}

/// Index of the first row matching `pick`.
fn row_at(rows: &[SidebarRow], pick: impl Fn(&SidebarRow) -> bool) -> usize {
    rows.iter().position(pick).expect("row listed")
}

/// The status of member `agent_id` on disk.
fn disk_status(dir: &Path, agent_id: &str) -> MemberStatus {
    TeamStore::load(dir)
        .expect("load team")
        .config
        .member_by_id(agent_id)
        .expect("member")
        .status
}

/// Waits (up to 5 s) for `done`, yielding to the runtime between checks.
async fn eventually(mut done: impl FnMut() -> bool) {
    for _ in 0..500 {
        if done() {
            return;
        }
        tokio::time::sleep(std::time::Duration::from_millis(10)).await;
    }
    assert!(done(), "condition not reached");
}

/// The pending row action, which must be an agent action.
fn pending_agent(app: &App) -> (AgentVerb, AgentTarget, String) {
    match app.row_action_confirm.as_ref().map(|p| p.action.clone()) {
        Some(RowAction::Agent {
            verb, target, name, ..
        }) => (verb, target, name),
        other => panic!("expected an agent confirmation, got {other:?}"),
    }
}

const PAUSE: Toggle = Toggle {
    verb: AgentVerb::Pause,
    enabled: true,
};
const RUN: Toggle = Toggle {
    verb: AgentVerb::Run,
    enabled: true,
};
const OFF: Toggle = Toggle {
    verb: AgentVerb::Run,
    enabled: false,
};

#[tokio::test]
async fn test_agent_row_actions_toggle_state_per_row_kind() {
    let ws = workspace("toggle_state");
    let (mut app, primary) = app_with_primary(&ws);
    let session = AgentTarget::Session {
        session_id: primary.clone(),
    };
    assert_eq!(toggle_of(&app, &session), OFF, "idle session");
    app.session.is_processing = true;
    assert_eq!(toggle_of(&app, &session), PAUSE, "running session");
    app.session.is_processing = false;
    app.session.agent_halted = true;
    assert_eq!(toggle_of(&app, &session), RUN, "halted session");

    let sub = child(&app, &ws, &primary, SessionKind::Subagent);
    app.active_tasks
        .push(task(&primary, &sub, "explore", TaskStatus::Running));
    let target = AgentTarget::SubAgent {
        task_id: format!("task-{sub}"),
        session_id: sub.clone(),
    };
    assert_eq!(toggle_of(&app, &target), PAUSE);
    app.active_tasks[0].status = TaskStatus::Suspended;
    assert_eq!(toggle_of(&app, &target), RUN);
    app.active_tasks[0].status = TaskStatus::Terminating;
    assert_eq!(toggle_of(&app, &target), OFF);

    let mate = |agent_id: &str| AgentTarget::Teammate {
        team_name: "alpha".to_string(),
        agent_id: agent_id.to_string(),
    };
    let (leader, _) = add_leader(
        &mut app,
        &ws,
        &primary,
        "alpha",
        &[
            ("idle", MemberStatus::Idle),
            ("parked", MemberStatus::Suspended),
            ("blocked", MemberStatus::Blocked),
            ("ended", MemberStatus::Stopped),
        ],
    );
    fresh_rows(&mut app);
    assert_eq!(toggle_of(&app, &mate("tm-001")), PAUSE);
    assert_eq!(toggle_of(&app, &mate("tm-002")), RUN);
    assert_eq!(toggle_of(&app, &mate("tm-003")), RUN);
    assert_eq!(toggle_of(&app, &mate("tm-004")), OFF);
    let lead = AgentTarget::Leader {
        session_id: leader.clone(),
        team_name: "alpha".to_string(),
    };
    assert_eq!(toggle_of(&app, &lead), PAUSE);
    app.active_tasks.retain(|t| t.child_session_id != leader);
    assert_eq!(toggle_of(&app, &lead), OFF, "a stopped leader");

    let shell = AgentTarget::Shell {
        task_id: "bg-1".to_string(),
        running: true,
    };
    assert_eq!(toggle_of(&app, &shell), OFF, "a shell task cannot pause");
    let done = AgentTarget::FinishedSubAgent {
        task_id: "t".to_string(),
        session_id: "s".to_string(),
    };
    assert_eq!(toggle_of(&app, &done), OFF);
}

#[tokio::test]
async fn test_agent_row_actions_unstarted_teammate_toggle_disabled() {
    let ws = workspace("unstarted");
    let (mut app, primary) = app_with_primary(&ws);
    let (_, dir) = add_leader(&mut app, &ws, &primary, "alpha", &[]);
    let mut store = TeamStore::load(&dir).expect("load");
    let mut member = TeamMember::new("later", "tm-009", "general");
    member.status = MemberStatus::Blocked;
    store.config.members.push(member);
    store.save().expect("save");
    fresh_rows(&mut app);
    let target = AgentTarget::Teammate {
        team_name: "alpha".to_string(),
        agent_id: "tm-009".to_string(),
    };
    assert_eq!(toggle_of(&app, &target), OFF);
}

#[tokio::test]
async fn test_agent_row_actions_session_pause_confirms_then_halts() {
    let ws = workspace("session_pause");
    let (mut app, primary) = app_with_primary(&ws);
    let flag = Arc::new(AtomicBool::new(false));
    app.session.cancel_flag = Some(Arc::clone(&flag));
    app.session.is_processing = true;
    let rows = fresh_rows(&mut app);
    let at = row_at(
        &rows,
        |r| matches!(r, SidebarRow::Session { id, .. } if *id == primary),
    );
    assert!(request_row(&mut app, at, RowRequest::Toggle));
    let (verb, _, _) = pending_agent(&app);
    assert_eq!(verb, AgentVerb::Pause);
    assert!(!flag.load(Ordering::Relaxed), "nothing runs before Yes");
    app.row_action_confirm_cancel();
    assert!(!flag.load(Ordering::Relaxed), "No leaves the turn running");

    assert!(request_row(&mut app, at, RowRequest::Toggle));
    app.row_action_confirm_accept();
    assert!(flag.load(Ordering::Relaxed), "Yes halts the turn");
}

#[tokio::test]
async fn test_agent_row_actions_session_run_resumes_halted() {
    let ws = workspace("session_run");
    let (mut app, primary) = app_with_primary(&ws);
    app.session.agent_halted = true;
    request(
        &mut app,
        AgentTarget::Session {
            session_id: primary.clone(),
        },
        RowRequest::Toggle,
    );
    let (verb, _, _) = pending_agent(&app);
    assert_eq!(verb, AgentVerb::Run);
    assert_eq!(
        app.row_action_confirm
            .as_ref()
            .map(|p| p.action.confirm_label()),
        Some("Run")
    );
    app.row_action_confirm_accept();
    assert!(!app.session.agent_halted, "Run resumes the halted session");
}

#[tokio::test]
async fn test_agent_row_actions_session_delete_opens_session_delete() {
    let ws = workspace("session_delete");
    let (mut app, primary) = app_with_primary(&ws);
    request(
        &mut app,
        AgentTarget::Session {
            session_id: primary.clone(),
        },
        RowRequest::Delete,
    );
    assert!(
        matches!(
            app.row_action_confirm.as_ref().map(|p| &p.action),
            Some(RowAction::DeleteSession { session_id, .. }) if *session_id == primary
        ),
        "a session's Delete is the session delete confirmation"
    );
}

#[tokio::test]
async fn test_agent_row_actions_subagent_pause_run_delete() {
    let ws = workspace("subagent");
    let (mut app, primary) = app_with_primary(&ws);
    let sub = child(&app, &ws, &primary, SessionKind::Subagent);
    app.active_tasks
        .push(task(&primary, &sub, "explore", TaskStatus::Running));
    let rows = fresh_rows(&mut app);
    let at = row_at(&rows, |r| matches!(r, SidebarRow::SubAgent { .. }));

    assert!(request_row(&mut app, at, RowRequest::Toggle));
    assert_eq!(pending_agent(&app).0, AgentVerb::Pause);
    let before = app.log_entries.len();
    app.row_action_confirm_accept();
    assert!(
        app.log_entries[before..]
            .iter()
            .any(|e| e.message.contains("Suspend requested")),
        "Yes requests the suspend"
    );

    app.active_tasks[0].status = TaskStatus::Suspended;
    assert!(request_row(&mut app, at, RowRequest::Toggle));
    assert_eq!(pending_agent(&app).0, AgentVerb::Run);
    let before = app.log_entries.len();
    app.row_action_confirm_accept();
    assert!(
        app.log_entries[before..]
            .iter()
            .any(|e| e.message.contains("Resume requested"))
    );

    assert!(request_row(&mut app, at, RowRequest::Delete));
    let (verb, _, name) = pending_agent(&app);
    assert_eq!((verb, name.as_str()), (AgentVerb::Delete, "explore"));
    app.row_action_confirm_accept();
    assert!(app.pending_agent_deletes.contains(&sub));
    // The session goes once the task has stopped.
    app.active_tasks.clear();
    codemason_app_core::agent_rows::poll_pending_deletes(&mut app);
    assert!(app.storage.get_session(&sub).expect("read").is_none());
    assert_eq!(app.pending_agent_deletes, Vec::<String>::new());
}

/// A finished history row of `agent` in `child` under `parent`.
fn history(parent: &str, child: &str, status: TaskStatus) -> CompletedTaskRow {
    let now = chrono::Utc::now();
    CompletedTaskRow {
        id: format!("task-{child}"),
        child_session_id: child.to_string(),
        parent_session_id: parent.to_string(),
        agent_name: "explore".to_string(),
        task_prompt: "map the crate\nand more".to_string(),
        status,
        background: false,
        detached: false,
        created_at: now - chrono::Duration::seconds(90),
        completed_at: now,
        report_status: ReportStatus::default(),
        output_file: None,
    }
}

#[tokio::test]
async fn test_agent_row_actions_finished_subagent_listed_and_deleted() {
    let ws = workspace("finished");
    let (mut app, primary) = app_with_primary(&ws);
    let sub = child(&app, &ws, &primary, SessionKind::Subagent);
    app.agents_history
        .push_front(history(&primary, &sub, TaskStatus::Failed));
    let rows = fresh_rows(&mut app);
    let at = row_at(&rows, |r| matches!(r, SidebarRow::FinishedSubAgent { .. }));
    assert!(matches!(
        &rows[at],
        SidebarRow::FinishedSubAgent { task, status: TaskStatus::Failed, depth: 1, .. }
            if task == "map the crate"
    ));
    assert_eq!(
        codemason_app_core::agent_rows::finished_hint(&TaskStatus::Failed),
        "(failed)"
    );
    let lines = tooltip(&app, &rows[at]);
    assert!(lines.iter().any(|l| l == "Status: failed"), "{lines:?}");
    assert!(
        lines.iter().any(|l| l.starts_with("Ran for: ")),
        "{lines:?}"
    );
    assert!(
        !lines.iter().any(|l| l.starts_with("Model")),
        "fields that do not apply are left out: {lines:?}"
    );
    assert_eq!(toggle_of(&app, &target_of(&rows[at]).expect("target")), OFF);

    assert!(request_row(&mut app, at, RowRequest::Delete));
    app.row_action_confirm_accept();
    assert_eq!(
        app.agents_history.len(),
        0,
        "Delete removes it from history"
    );
    assert!(app.storage.get_session(&sub).expect("read").is_none());
}

/// A background shell task of `session` in `status`.
fn bg(session: &str, id: &str, command: &str, status: &str) -> BgTaskView {
    BgTaskView {
        id: id.to_string(),
        session_id: session.to_string(),
        command: command.to_string(),
        status: status.to_string(),
        created_at: chrono::Utc::now() - chrono::Duration::seconds(5),
        completed_at: (status != "running").then(chrono::Utc::now),
        exit_code: (status != "running").then_some(3),
    }
}

#[tokio::test]
async fn test_agent_row_actions_shell_task_row_is_not_an_agent() {
    let ws = workspace("shell");
    let (mut app, primary) = app_with_primary(&ws);
    app.bg_tasks.push(bg(
        &primary,
        "bg-1",
        "cargo build --release\necho done",
        "running",
    ));
    let rows = fresh_rows(&mut app);
    let at = row_at(&rows, |r| matches!(r, SidebarRow::ShellTask { .. }));
    assert!(
        !rows
            .iter()
            .any(|r| matches!(r, SidebarRow::SubAgent { .. })),
        "a shell task is never a sub-agent row"
    );
    let SidebarRow::ShellTask { command, .. } = &rows[at] else {
        unreachable!("matched above");
    };
    assert_eq!(shell_label(command), "shell: cargo build --release");
    let lines = tooltip(&app, &rows[at]);
    assert_eq!(
        lines.first().map(String::as_str),
        Some("Background shell task")
    );
    assert!(lines.iter().any(|l| l == "Status: running"), "{lines:?}");
    assert!(!lines.iter().any(|l| l.starts_with("Exit code")));

    assert!(request_row(&mut app, at, RowRequest::Delete));
    let label = app
        .row_action_confirm
        .as_ref()
        .map(|p| (p.action.confirm_label(), p.action.title()));
    assert_eq!(
        label,
        Some(("Kill", "Kill shell: cargo build --release?".to_string()))
    );
    app.row_action_confirm_accept();
    assert_eq!(app.bg_tasks.len(), 0, "the killed task leaves the list");
}

#[tokio::test]
async fn test_agent_row_actions_finished_shell_task_removed() {
    let ws = workspace("shell_done");
    let (mut app, primary) = app_with_primary(&ws);
    app.bg_tasks
        .push(bg(&primary, "bg-2", "make test", "failed"));
    let rows = fresh_rows(&mut app);
    let at = row_at(&rows, |r| matches!(r, SidebarRow::ShellTask { .. }));
    let lines = tooltip(&app, &rows[at]);
    assert!(lines.iter().any(|l| l == "Exit code: 3"), "{lines:?}");
    assert!(request_row(&mut app, at, RowRequest::Delete));
    assert_eq!(
        app.row_action_confirm
            .as_ref()
            .map(|p| p.action.confirm_label()),
        Some("Remove")
    );
    app.row_action_confirm_cancel();
    assert_eq!(app.bg_tasks.len(), 1, "No keeps it");
    assert!(request_row(&mut app, at, RowRequest::Delete));
    app.row_action_confirm_accept();
    assert_eq!(app.bg_tasks.len(), 0);
}

#[tokio::test]
async fn test_agent_row_actions_teammate_pause_run_delete() {
    let ws = workspace("teammate");
    let (mut app, primary) = app_with_primary(&ws);
    let (leader, dir) = add_leader(
        &mut app,
        &ws,
        &primary,
        "alpha",
        &[("rev", MemberStatus::Idle), ("other", MemberStatus::Idle)],
    );
    bind(&app, "alpha", &leader, &dir);
    let rows = fresh_rows(&mut app);
    let at = row_at(
        &rows,
        |r| matches!(r, SidebarRow::Teammate { name, .. } if name == "rev"),
    );
    assert!(request_row(&mut app, at, RowRequest::Toggle));
    app.row_action_confirm_accept();
    eventually(|| disk_status(&dir, "tm-001") == MemberStatus::Suspended).await;

    fresh_rows(&mut app);
    assert!(request_row(&mut app, at, RowRequest::Toggle));
    assert_eq!(pending_agent(&app).0, AgentVerb::Run);
    app.row_action_confirm_accept();
    eventually(|| disk_status(&dir, "tm-001") == MemberStatus::Idle).await;

    fresh_rows(&mut app);
    assert!(request_row(&mut app, at, RowRequest::Delete));
    app.row_action_confirm_accept();
    eventually(|| {
        TeamStore::load(&dir)
            .expect("load")
            .config
            .member_by_id("tm-001")
            .is_none()
    })
    .await;
    let rows = fresh_rows(&mut app);
    assert!(
        !rows
            .iter()
            .any(|r| matches!(r, SidebarRow::Teammate { name, .. } if name == "rev")),
        "the deleted teammate leaves the roster"
    );
    assert_eq!(disk_status(&dir, "tm-002"), MemberStatus::Idle);
}

#[tokio::test]
async fn test_agent_row_actions_leader_cascades_pause_and_run() {
    let ws = workspace("leader_cascade");
    let (mut app, primary) = app_with_primary(&ws);
    let (leader, dir) = add_leader(
        &mut app,
        &ws,
        &primary,
        "alpha",
        &[
            ("a", MemberStatus::Idle),
            ("b", MemberStatus::Working),
            ("c", MemberStatus::Idle),
        ],
    );
    bind(&app, "alpha", &leader, &dir);
    let rows = fresh_rows(&mut app);
    let at = row_at(&rows, |r| matches!(r, SidebarRow::TeamLeader { .. }));
    assert!(request_row(&mut app, at, RowRequest::Toggle));
    assert_eq!(
        app.row_action_confirm.as_ref().map(|p| p.action.title()),
        Some("Pause team-leader: alpha and its 3 teammates?".to_string())
    );
    let before = app.log_entries.len();
    app.row_action_confirm_accept();
    assert!(
        app.log_entries[before..]
            .iter()
            .any(|e| e.message.contains("Suspend requested")),
        "the leader task is suspended too"
    );
    for id in ["tm-001", "tm-002", "tm-003"] {
        eventually(|| disk_status(&dir, id) == MemberStatus::Suspended).await;
    }

    app.active_tasks[0].status = TaskStatus::Suspended;
    let rows = fresh_rows(&mut app);
    let at = row_at(&rows, |r| matches!(r, SidebarRow::TeamLeader { .. }));
    assert!(request_row(&mut app, at, RowRequest::Toggle));
    assert_eq!(pending_agent(&app).0, AgentVerb::Run);
    app.row_action_confirm_accept();
    for id in ["tm-001", "tm-002", "tm-003"] {
        eventually(|| disk_status(&dir, id) == MemberStatus::Idle).await;
    }
}

#[tokio::test]
async fn test_agent_row_actions_leader_delete_removes_team_and_row() {
    let ws = workspace("leader_delete");
    let (mut app, primary) = app_with_primary(&ws);
    let (leader, dir) = add_leader(
        &mut app,
        &ws,
        &primary,
        "alpha",
        &[("a", MemberStatus::Idle), ("b", MemberStatus::Idle)],
    );
    bind(&app, "alpha", &leader, &dir);
    let rows = fresh_rows(&mut app);
    let at = row_at(&rows, |r| matches!(r, SidebarRow::TeamLeader { .. }));
    assert!(request_row(&mut app, at, RowRequest::Delete));
    assert_eq!(
        app.row_action_confirm.as_ref().map(|p| p.action.title()),
        Some("Delete team-leader: alpha and its 2 teammates?".to_string())
    );
    app.row_action_confirm_accept();
    eventually(|| !dir.exists()).await;
    let rows = fresh_rows(&mut app);
    assert!(
        !rows.iter().any(|r| matches!(
            r,
            SidebarRow::TeamLeader { .. } | SidebarRow::Teammate { .. }
        )),
        "the leader row and its teammates are gone: {rows:?}"
    );
    let recorded = app
        .storage
        .get_setting("team.leaders")
        .expect("read")
        .unwrap_or_default();
    assert!(!recorded.contains(&leader), "record dropped: {recorded}");
    assert!(app.session_processor.team_managers.get("alpha").is_none());
}

/// A key press for the open menu.
fn key(c: char) -> KeyInput {
    KeyInput {
        key: Key::Char(c),
        mods: Modifiers::NONE,
    }
}

/// Opens the menu of the teammate row named `name`, with its plan pending.
fn plan_menu(test: &str) -> (App, PathBuf) {
    let ws = workspace(test);
    let (mut app, primary) = app_with_primary(&ws);
    let (leader, dir) = add_leader(
        &mut app,
        &ws,
        &primary,
        "alpha",
        &[("planner", MemberStatus::PlanPending)],
    );
    bind(&app, "alpha", &leader, &dir);
    let rows = fresh_rows(&mut app);
    let at = row_at(&rows, |r| matches!(r, SidebarRow::Teammate { .. }));
    assert!(open_row_menu(&mut app, at));
    let labels: Vec<String> = app
        .sidebar
        .menu
        .as_ref()
        .map(|m| m.items.iter().map(|i| i.label.clone()).collect())
        .unwrap_or_default();
    for want in ["Open", "Pause", "Approve plan", "Reject plan", "Delete"] {
        assert!(labels.iter().any(|l| l == want), "{want} in {labels:?}");
    }
    let lines = tooltip(&app, &rows[at]);
    assert!(
        lines
            .iter()
            .any(|l| l.starts_with("Plan awaiting approval")),
        "{lines:?}"
    );
    (app, dir)
}

#[tokio::test]
async fn test_agent_row_actions_approve_plan_from_menu() {
    let (mut app, dir) = plan_menu("approve");
    assert!(codemason_app_core::session_menu::handle_key(
        &mut app,
        key('a')
    ));
    let member = TeamStore::load(&dir).expect("load").config.members[0].clone();
    assert_eq!(member.status, MemberStatus::Working);
    assert_eq!(member.plan_status, PlanStatus::Approved);
    assert!(
        app.row_action_confirm.is_none(),
        "a verdict needs no dialog"
    );
}

#[tokio::test]
async fn test_agent_row_actions_reject_plan_from_menu() {
    let (mut app, dir) = plan_menu("reject");
    assert!(codemason_app_core::session_menu::handle_key(
        &mut app,
        key('j')
    ));
    let member = TeamStore::load(&dir).expect("load").config.members[0].clone();
    assert_eq!(member.status, MemberStatus::PlanPending);
    assert_eq!(member.plan_status, PlanStatus::Rejected);
}

#[tokio::test]
async fn test_agent_row_actions_session_menu_has_pause_run() {
    let ws = workspace("session_menu");
    let (mut app, primary) = app_with_primary(&ws);
    app.session.is_processing = true;
    let rows = fresh_rows(&mut app);
    let at = row_at(
        &rows,
        |r| matches!(r, SidebarRow::Session { id, .. } if *id == primary),
    );
    assert!(open_row_menu(&mut app, at));
    let item = app
        .sidebar
        .menu
        .as_ref()
        .and_then(|m| m.items.iter().find(|i| i.label == "Pause").cloned())
        .expect("Pause item");
    assert!(item.enabled);
    assert!(codemason_app_core::session_menu::handle_key(
        &mut app,
        key('s')
    ));
    assert_eq!(pending_agent(&app).0, AgentVerb::Pause);
}

#[tokio::test]
async fn test_agent_row_actions_tooltips_per_row_kind() {
    let ws = workspace("tooltips");
    let (mut app, primary) = app_with_primary(&ws);
    app.session.agent_name = "general".to_string();
    app.session.is_processing = true;
    let sub = child(&app, &ws, &primary, SessionKind::Subagent);
    app.active_tasks
        .push(task(&primary, &sub, "explore", TaskStatus::Running));
    let (_, dir) = add_leader(
        &mut app,
        &ws,
        &primary,
        "alpha",
        &[("rev", MemberStatus::Blocked)],
    );
    let _ = dir;
    app.session
        .team_message_counts
        .insert(("alpha".to_string(), "tm-001".to_string()), (4, 2));
    let rows = fresh_rows(&mut app);

    let session = &rows[row_at(&rows, |r| matches!(r, SidebarRow::Session { .. }))];
    let lines = tooltip(&app, session);
    assert!(
        lines.iter().any(|l| l == "Agent type: general"),
        "{lines:?}"
    );
    assert!(lines.iter().any(|l| l == "Status: running"), "{lines:?}");

    let sub_row = &rows[row_at(&rows, |r| matches!(r, SidebarRow::SubAgent { .. }))];
    let lines = tooltip(&app, sub_row);
    for want in [
        "Sub-agent explore",
        "Status: running",
        "Waiters: 2",
        "Contract: background (bg)",
        "Task: review the parser",
    ] {
        assert!(lines.iter().any(|l| l == want), "{want} in {lines:?}");
    }
    assert!(lines.iter().any(|l| l.starts_with("Elapsed: ")));

    let lead = &rows[row_at(&rows, |r| matches!(r, SidebarRow::TeamLeader { .. }))];
    let lines = tooltip(&app, lead);
    for want in [
        "team-leader: alpha",
        "Agent type: team-leader",
        "Status: running",
        "Teammates: 1",
    ] {
        assert!(lines.iter().any(|l| l == want), "{want} in {lines:?}");
    }

    let mate = &rows[row_at(&rows, |r| matches!(r, SidebarRow::Teammate { .. }))];
    let lines = tooltip(&app, mate);
    for want in [
        "Teammate rev",
        "Agent type: reviewer",
        "Blocked: waiting for the subtasks it depends on to finish",
        "Model: (inherited)",
        "Tasks: 0 claimed, 0 done",
        "Messages: 4 sent, 2 received",
    ] {
        assert!(lines.iter().any(|l| l == want), "{want} in {lines:?}");
    }
    assert!(
        !lines.iter().any(|l| l.contains(": -")),
        "no placeholder fields: {lines:?}"
    );
}

#[tokio::test]
async fn test_agent_row_actions_rows_show_task_first_line() {
    let ws = workspace("task_line");
    let (mut app, primary) = app_with_primary(&ws);
    add_leader(
        &mut app,
        &ws,
        &primary,
        "alpha",
        &[("rev", MemberStatus::Idle)],
    );
    let rows = fresh_rows(&mut app);
    assert!(rows.iter().any(|r| matches!(
        r,
        SidebarRow::TeamLeader { task, .. } if task == "review the parser"
    )));
    assert!(rows.iter().any(|r| matches!(
        r,
        SidebarRow::Teammate { task, .. } if task == "check the tests"
    )));
}

#[tokio::test]
async fn test_agent_row_actions_space_and_delete_keys() {
    let ws = workspace("keys");
    let (mut app, primary) = app_with_primary(&ws);
    let sub = child(&app, &ws, &primary, SessionKind::Subagent);
    app.active_tasks
        .push(task(&primary, &sub, "explore", TaskStatus::Running));
    let rows = fresh_rows(&mut app);
    app.sidebar.focused = true;
    app.sidebar.cursor = row_at(&rows, |r| matches!(r, SidebarRow::SubAgent { .. }));
    let press = |key| KeyInput {
        key,
        mods: Modifiers::NONE,
    };
    assert!(codemason_app_core::sessions_sidebar_state::handle_key(
        &mut app,
        press(Key::Char(' '))
    ));
    assert_eq!(pending_agent(&app).0, AgentVerb::Pause);
    app.row_action_confirm_cancel();
    assert!(codemason_app_core::sessions_sidebar_state::handle_key(
        &mut app,
        press(Key::Delete)
    ));
    assert_eq!(pending_agent(&app).0, AgentVerb::Delete);
}

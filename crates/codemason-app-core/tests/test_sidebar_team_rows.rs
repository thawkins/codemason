//! Team leaders and teammates in the Sessions pane (team-leader-agent spec,
//! sections 5 and 6): leader rows nest under the session that spawned them,
//! teammate rows under their leader; opening a row and typing sends a direct
//! user turn to that agent.
//!
//! Sessions live in in-memory storage; teams are written to a
//! scratch directory of each test only.

use std::collections::HashSet;
use std::path::{Path, PathBuf};
use std::sync::Arc;

use crate::term_events::CrosstermAppExt;
use crate::term_events::{KeyCode, KeyEvent, KeyModifiers};
use codemason_agent::team::{
    MemberStatus, TeamManager, TeamMember, TeamStatus, TeamStore, TeammateNextTurn, teammate_exited,
};
use codemason_app_core::app::App;
use codemason_app_core::sessions_sidebar_state::{
    LeaderState, SidebarRow, build_rows, click_row, refresh_if_dirty,
};
use codemason_app_core::status_text;
use codemason_storage::SessionKind;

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

/// An app over `ws` with one top-level (primary) session: `(app, primary)`.
fn app_with_primary(ws: &Path) -> (App, String) {
    let mut app = support::make_app();
    pin_to(&mut app, ws);
    let primary = app
        .session_processor
        .session_manager
        .create_session(ws.to_path_buf())
        .expect("primary session")
        .id;
    app.session.session_id = Some(primary.clone());
    (app, primary)
}

/// A team leader: its session, its team's on-disk directory and its
/// teammates' sessions (in roster order).
struct Leader {
    session: String,
    team_dir: PathBuf,
    teammates: Vec<String>,
}

/// Adds a leader child session of `parent` leading Active team `team` with
/// one idle teammate per name in `members`. A `running` leader also gets a
/// running `team-leader` task.
fn add_leader(app: &mut App, ws: &Path, parent: &str, team: &str, members: &[&str]) -> Leader {
    let sessions = &app.session_processor.session_manager;
    let leader = sessions
        .create_child_session(ws.to_path_buf(), parent, SessionKind::Subagent)
        .expect("leader session")
        .id;
    let mut store = TeamStore::create(team, &leader, ws, true).expect("create team");
    let mut teammates = Vec::new();
    for (n, name) in members.iter().enumerate() {
        let session = sessions
            .create_child_session(ws.to_path_buf(), &leader, SessionKind::Teammate)
            .expect("teammate session")
            .id;
        let mut member = TeamMember::new(*name, format!("tm-{:03}", n + 1), "general");
        member.session_id = Some(session.clone());
        member.status = MemberStatus::Idle;
        store.config.members.push(member);
        teammates.push(session);
    }
    store.save().expect("save team");
    Leader {
        session: leader,
        team_dir: store.dir.clone(),
        teammates,
    }
}

/// A running task of `agent` in `child`, spawned by `parent`.
fn running_task(parent: &str, child: &str, agent: &str) -> codemason_agent::task::TaskEntry {
    codemason_agent::task::TaskEntry {
        id: format!("task-{child}"),
        parent_session_id: parent.to_string(),
        child_session_id: child.to_string(),
        agent_name: agent.to_string(),
        task_prompt: "lead the team".to_string(),
        model: None,
        background: true,
        detached: false,
        status: codemason_agent::task::TaskStatus::Running,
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

/// The sidebar rows after a full refresh.
fn fresh_rows(app: &mut App) -> Vec<SidebarRow> {
    app.sidebar.dirty = true;
    refresh_if_dirty(app);
    build_rows(app)
}

/// Index of `primary`'s session row.
fn session_at(rows: &[SidebarRow], primary: &str) -> usize {
    rows.iter()
        .position(|r| matches!(r, SidebarRow::Session { id, .. } if id == primary))
        .expect("primary row")
}

/// The leader row for `session`, if listed.
fn leader_row<'a>(rows: &'a [SidebarRow], session: &str) -> Option<&'a SidebarRow> {
    rows.iter()
        .find(|r| matches!(r, SidebarRow::TeamLeader { session_id, .. } if session_id == session))
}

/// Number of teammate rows.
fn teammate_rows(rows: &[SidebarRow]) -> usize {
    rows.iter()
        .filter(|r| matches!(r, SidebarRow::Teammate { .. }))
        .count()
}

/// Binds a manager for the team at `leader.team_dir` with a live handle for
/// `tm-001` and a live agent loop, as a running team has.
fn bind_manager(app: &App, team: &str, leader: &Leader) -> Arc<TeamManager> {
    let manager = TeamManager::new(
        team,
        &leader.session,
        leader.team_dir.clone(),
        Arc::clone(&app.session_processor),
        app.event_bus.clone(),
    )
    .into_arc();
    manager.register_handle_for_test("tm-001");
    // A running teammate has a live agent loop; `send_user_turn` refuses a member
    // whose loop is gone. The task parks until the test's runtime drops.
    manager.set_agent_loop_handle("tm-001", Some(tokio::spawn(std::future::pending::<()>())));
    assert!(
        app.session_processor
            .team_managers
            .bind(Arc::clone(&manager))
            .is_ok()
    );
    manager
}

/// Types `text` into the prompt and presses Enter.
async fn submit(app: &mut App, text: &str) {
    app.session.input = text.to_string();
    app.session.input_cursor = text.chars().count();
    app.handle_key_event(KeyEvent::new(KeyCode::Enter, KeyModifiers::NONE))
        .await;
}

#[tokio::test]
async fn test_sidebar_team_rows_nested_under_parent() {
    let (_scratch, ws) = workspace();
    let (mut app, primary) = app_with_primary(&ws);
    let a = add_leader(&mut app, &ws, &primary, "alpha", &["rev-1", "rev-2"]);
    let b = add_leader(&mut app, &ws, &primary, "beta", &["writer-1"]);
    app.active_tasks
        .push(running_task(&primary, &a.session, "team-leader"));
    app.active_tasks
        .push(running_task(&primary, &b.session, "team-leader"));

    let rows = fresh_rows(&mut app);
    let at = session_at(&rows, &primary);
    let shape: Vec<String> = rows[at + 1..]
        .iter()
        .take(5)
        .map(|r| match r {
            SidebarRow::TeamLeader {
                team_name, state, ..
            } => format!("leader:{team_name}:{state:?}"),
            SidebarRow::Teammate { name, status, .. } => format!("mate:{name}:{status:?}"),
            other => format!("{other:?}"),
        })
        .collect();
    assert_eq!(
        shape,
        [
            "leader:alpha:Running",
            "mate:rev-1:Idle",
            "mate:rev-2:Idle",
            "leader:beta:Running",
            "mate:writer-1:Idle",
        ],
        "rows: {rows:?}"
    );
}

#[tokio::test]
async fn test_sidebar_team_rows_leader_not_listed_as_subagent() {
    let (_scratch, ws) = workspace();
    let (mut app, primary) = app_with_primary(&ws);
    let a = add_leader(&mut app, &ws, &primary, "alpha", &["rev-1"]);
    app.active_tasks
        .push(running_task(&primary, &a.session, "team-leader"));

    let rows = fresh_rows(&mut app);
    assert!(leader_row(&rows, &a.session).is_some(), "rows: {rows:?}");
    assert!(
        !rows
            .iter()
            .any(|r| matches!(r, SidebarRow::SubAgent { id, .. } if *id == a.session)),
        "the leader is listed twice: {rows:?}"
    );
}

#[tokio::test]
async fn test_sidebar_team_rows_running_leader_found_by_role_before_its_team() {
    let (_scratch, ws) = workspace();
    install_custom_leader(&ws);
    let (mut app, primary) = app_with_primary(&ws);
    let leader = app
        .session_processor
        .session_manager
        .create_child_session(ws.clone(), &primary, SessionKind::Subagent)
        .expect("leader session")
        .id;
    app.active_tasks
        .push(running_task(&primary, &leader, "review-boss"));
    app.active_tasks
        .push(running_task(&primary, "plain-child", "explore"));

    let rows = fresh_rows(&mut app);
    assert!(
        matches!(
            leader_row(&rows, &leader),
            Some(SidebarRow::TeamLeader {
                state: LeaderState::Running,
                ..
            })
        ),
        "a custom-named leader is listed as a leader: {rows:?}"
    );
    assert!(
        rows.iter()
            .any(|r| matches!(r, SidebarRow::SubAgent { id, .. } if id == "plain-child")),
        "other sub-agents stay sub-agent rows: {rows:?}"
    );
}

#[tokio::test]
async fn test_sidebar_team_rows_crashed_leader_greyed() {
    let (_scratch, ws) = workspace();
    let (mut app, primary) = app_with_primary(&ws);
    let a = add_leader(&mut app, &ws, &primary, "alpha", &["rev-1", "rev-2"]);
    app.active_tasks
        .push(running_task(&primary, &a.session, "team-leader"));
    let _ = fresh_rows(&mut app);

    // The leader's task is gone while its team is still Active.
    app.active_tasks.clear();
    let rows = fresh_rows(&mut app);
    assert!(
        matches!(
            leader_row(&rows, &a.session),
            Some(SidebarRow::TeamLeader {
                state: LeaderState::Crashed,
                ..
            })
        ),
        "rows: {rows:?}"
    );
    assert_eq!(teammate_rows(&rows), 2, "rows: {rows:?}");
}

#[tokio::test]
async fn test_sidebar_team_rows_rebuilt_after_restart() {
    let (_scratch, ws) = workspace();
    let (mut app, primary) = app_with_primary(&ws);
    let a = add_leader(&mut app, &ws, &primary, "alpha", &["rev-1"]);
    app.active_tasks
        .push(running_task(&primary, &a.session, "team-leader"));
    let _ = fresh_rows(&mut app);

    // A fresh App over the same database and project: no tasks, no managers.
    let mut fresh = support::make_app_with_storage(Arc::clone(&app.storage));
    drop(app);
    pin_to(&mut fresh, &ws);
    let rows = fresh_rows(&mut fresh);
    let at = session_at(&rows, &primary);
    assert!(
        matches!(
            &rows[at + 1],
            SidebarRow::TeamLeader { session_id, team_name, state: LeaderState::Crashed, .. }
                if *session_id == a.session && team_name == "alpha"
        ),
        "rows: {rows:?}"
    );
    assert!(
        matches!(&rows[at + 2], SidebarRow::Teammate { name, .. } if name == "rev-1"),
        "rows: {rows:?}"
    );
}

#[tokio::test]
async fn test_sidebar_team_rows_teammates_hidden_when_team_closed() {
    let (_scratch, ws) = workspace();
    let (mut app, primary) = app_with_primary(&ws);
    let a = add_leader(&mut app, &ws, &primary, "alpha", &["rev-1", "rev-2"]);
    app.active_tasks
        .push(running_task(&primary, &a.session, "team-leader"));
    let _ = fresh_rows(&mut app);

    // The leader cleaned its team up and finished.
    let mut store = TeamStore::load(&a.team_dir).expect("load team");
    store.config.status = TeamStatus::Disbanded;
    store.save().expect("save team");
    app.active_tasks.clear();

    let rows = fresh_rows(&mut app);
    assert_eq!(teammate_rows(&rows), 0, "rows: {rows:?}");
    assert!(
        matches!(
            leader_row(&rows, &a.session),
            Some(SidebarRow::TeamLeader { state: LeaderState::Done, team_name, .. })
                if team_name == "alpha"
        ),
        "a finished leader stays reachable: {rows:?}"
    );

    // Its directory removed by cleanup: the leader row still stays.
    std::fs::remove_dir_all(&a.team_dir).expect("remove team dir");
    let rows = fresh_rows(&mut app);
    assert!(
        matches!(
            leader_row(&rows, &a.session),
            Some(SidebarRow::TeamLeader {
                state: LeaderState::Done,
                ..
            })
        ),
        "rows: {rows:?}"
    );
}

#[tokio::test]
async fn test_sidebar_team_rows_leader_collapses() {
    let (_scratch, ws) = workspace();
    let (mut app, primary) = app_with_primary(&ws);
    let a = add_leader(&mut app, &ws, &primary, "alpha", &["rev-1", "rev-2"]);
    let _ = fresh_rows(&mut app);

    codemason_app_core::sessions_sidebar_state::toggle_leader(&mut app, &a.session);
    let rows = fresh_rows(&mut app);
    assert!(
        matches!(
            leader_row(&rows, &a.session),
            Some(SidebarRow::TeamLeader {
                collapsed: true,
                ..
            })
        ),
        "rows: {rows:?}"
    );
    assert_eq!(teammate_rows(&rows), 0, "rows: {rows:?}");
}

#[tokio::test]
async fn test_sidebar_team_rows_rows_open_their_session() {
    let (_scratch, ws) = workspace();
    let (mut app, primary) = app_with_primary(&ws);
    let a = add_leader(&mut app, &ws, &primary, "alpha", &["rev-1"]);
    let rows = fresh_rows(&mut app);

    let at = rows
        .iter()
        .position(|r| matches!(r, SidebarRow::Teammate { .. }))
        .expect("teammate row");
    click_row(&mut app, at, false);
    assert_eq!(
        app.session.session_id.as_deref(),
        Some(a.teammates[0].as_str())
    );

    let at = rows
        .iter()
        .position(|r| matches!(r, SidebarRow::TeamLeader { .. }))
        .expect("leader row");
    click_row(&mut app, at, false);
    assert_eq!(app.session.session_id.as_deref(), Some(a.session.as_str()));
}

#[tokio::test]
async fn test_sidebar_team_rows_prompt_to_teammate() {
    let (_scratch, ws) = workspace();
    let (mut app, primary) = app_with_primary(&ws);
    let a = add_leader(&mut app, &ws, &primary, "alpha", &["rev-1"]);
    let manager = bind_manager(&app, "alpha", &a);
    let rows = fresh_rows(&mut app);
    let at = rows
        .iter()
        .position(|r| matches!(r, SidebarRow::Teammate { .. }))
        .expect("teammate row");
    click_row(&mut app, at, false);

    submit(&mut app, "go").await;

    match manager.next_teammate_turn("tm-001", &mut HashSet::new()) {
        TeammateNextTurn::Run(prompt) => assert!(prompt.contains("go"), "prompt: {prompt}"),
        other => panic!("the user turn was not queued: {other:?}"),
    }
    assert!(app.session.input.is_empty(), "input: {}", app.session.input);
    app.switch_to_session(&primary)
        .expect("back to the primary");
    assert!(
        !app.session
            .messages
            .iter()
            .any(|m| m.role == codemason_agent::message::Role::User),
        "the primary got the teammate's message"
    );
}

/// The managers go by team name, and the one that is bound can be of another
/// team with that name.
#[tokio::test]
async fn test_sidebar_team_rows_prompt_goes_to_no_other_team() {
    let (_scratch, ws) = workspace();
    let (mut app, primary) = app_with_primary(&ws);
    let own = add_leader(&mut app, &ws, &primary, "alpha", &["rev-1"]);
    let (_other_scratch, other_ws) = workspace();
    let other = add_leader(&mut app, &other_ws, &primary, "alpha", &["rev-1"]);
    let manager = bind_manager(&app, "alpha", &other);
    let rows = fresh_rows(&mut app);
    let open = |app: &mut App, row: usize| {
        click_row(app, row, false);
        app.session.session_id.as_deref() == Some(own.teammates[0].as_str())
    };
    let opened = (0..rows.len())
        .any(|row| matches!(rows[row], SidebarRow::Teammate { .. }) && open(&mut app, row));
    assert!(opened, "rows: {rows:?}");

    submit(&mut app, "go").await;

    let next = manager.next_teammate_turn("tm-001", &mut HashSet::new());
    assert!(matches!(next, TeammateNextTurn::Wait), "{next:?}");
    assert_eq!(app.session.input, "go", "the prompt is kept");
}

#[tokio::test]
async fn test_sidebar_team_rows_prompt_to_exited_teammate_errors() {
    let (_scratch, ws) = workspace();
    let (mut app, primary) = app_with_primary(&ws);
    let a = add_leader(&mut app, &ws, &primary, "alpha", &["rev-1"]);
    let _manager = bind_manager(&app, "alpha", &a);
    let mut store = TeamStore::load(&a.team_dir).expect("load team");
    store.config.members[0].status = MemberStatus::Stopped;
    store.save().expect("save team");
    let rows = fresh_rows(&mut app);
    let at = rows
        .iter()
        .position(|r| matches!(r, SidebarRow::Teammate { .. }))
        .expect("teammate row");
    click_row(&mut app, at, false);

    submit(&mut app, "go").await;

    assert_eq!(app.session.input, "go");
    assert_eq!(
        app.status,
        status_text::agent_prompt_failed(teammate_exited("rev-1"))
    );
}

#[tokio::test]
async fn test_sidebar_team_rows_prompt_to_finished_leader_resumes_once() {
    let (_scratch, ws) = workspace();
    let (mut app, primary) = app_with_primary(&ws);
    let a = add_leader(&mut app, &ws, &primary, "alpha", &[]);
    let agents = support::attach_leader_runtime(&mut app);
    // `attach_leader_runtime` made a new primary; the leader keeps its own.
    let rows = fresh_rows(&mut app);
    let at = rows
        .iter()
        .position(
            |r| matches!(r, SidebarRow::TeamLeader { session_id, .. } if *session_id == a.session),
        )
        .expect("leader row");
    click_row(&mut app, at, false);
    assert_eq!(app.session.session_id.as_deref(), Some(a.session.as_str()));

    // No task runs in the leader's session: the first submit starts a
    // detached resume; a second submit while it is starting is held.
    submit(&mut app, "status?").await;
    assert!(app.leader_resume_in_flight(&a.session));
    submit(&mut app, "again?").await;
    assert_eq!(
        app.status,
        status_text::leader_still_starting("team-leader")
    );
    assert_eq!(
        app.session.input, "again?",
        "a held prompt stays in the input"
    );

    drain_resumes(&mut app, &a.session).await;
    assert_eq!(
        app.status,
        status_text::sent_to("team-leader"),
        "one launch, which started"
    );
    let runs: Vec<String> = agents
        .tasks_snapshot()
        .await
        .into_iter()
        .filter(|t| t.child_session_id == a.session)
        .map(|t| t.agent_name)
        .collect();
    assert_eq!(
        runs,
        ["team-leader"],
        "exactly one turn in the leader's session"
    );
}

/// A leader that is prompted in its own window answers there: the message, the
/// emptied prompt and the status line.
#[tokio::test]
async fn test_sidebar_team_rows_leader_resumed_from_its_window() {
    let (_scratch, ws) = workspace();
    let (mut app, primary) = app_with_primary(&ws);
    let a = add_leader(&mut app, &ws, &primary, "alpha", &[]);
    let _agents = support::attach_leader_runtime(&mut app);
    let main = app.session.session_id.clone().expect("the main session");
    // The rows are what tells a leader's session from another one.
    let _ = fresh_rows(&mut app);
    app.switch_to_session(&a.session).expect("open the leader");
    app.open_session_window(&a.session).expect("window");
    app.switch_to_session(&main).expect("back");
    app.status = "main".to_string();

    let entered = app.enter_session(&a.session).expect("enter");
    submit(&mut app, "status?").await;
    app.leave_session(entered);
    assert!(app.leader_resume_in_flight(&a.session));
    let deadline = std::time::Instant::now() + std::time::Duration::from_secs(20);
    while app.leader_resume_in_flight(&a.session) {
        assert!(std::time::Instant::now() < deadline);
        app.poll_timers();
        tokio::time::sleep(std::time::Duration::from_millis(10)).await;
    }

    assert_eq!(app.status, "main");
    assert!(app.session.messages.is_empty(), "nothing in the main one");
    let entered = app.enter_session(&a.session).expect("enter");
    assert_eq!(app.status, status_text::sent_to("team-leader"));
    assert_eq!(app.session.input, "");
    let sent = app.session.messages.iter();
    assert_eq!(sent.filter(|m| m.text_content() == "status?").count(), 1);
    app.leave_session(entered);
}

/// Polls until no resume for `session` is in flight, then a little longer
/// so a second, late launch would be seen too.
async fn drain_resumes(app: &mut App, session: &str) {
    for _ in 0..200 {
        app.poll_timers();
        if !app.leader_resume_in_flight(session) {
            break;
        }
        tokio::time::sleep(std::time::Duration::from_millis(10)).await;
    }
    for _ in 0..20 {
        tokio::time::sleep(std::time::Duration::from_millis(10)).await;
        app.poll_timers();
    }
    assert!(!app.leader_resume_in_flight(session));
}

/// Writes custom agent `review-boss` with the team-leader role into `ws`.
fn install_custom_leader(ws: &Path) {
    let agents = ws.join(".codemason/agents");
    std::fs::create_dir_all(&agents).expect("agents dir");
    std::fs::write(
        agents.join("review-boss.md"),
        "---\n{\"name\":\"review-boss\",\"description\":\"Leads reviews\",\
         \"role\":\"team-leader\"}\n---\nLead the review team.\n",
    )
    .expect("write agent");
}

#[tokio::test]
async fn test_sidebar_team_rows_done_leader_listed_after_restart() {
    let (_scratch, ws) = workspace();
    let (mut app, primary) = app_with_primary(&ws);
    let a = add_leader(&mut app, &ws, &primary, "alpha", &["rev-1"]);
    app.active_tasks
        .push(running_task(&primary, &a.session, "team-leader"));
    let _ = fresh_rows(&mut app);
    // The leader cleaned up (its directory is gone) and finished.
    std::fs::remove_dir_all(&a.team_dir).expect("remove team dir");
    app.active_tasks.clear();
    let _ = fresh_rows(&mut app);

    let mut fresh = support::make_app_with_storage(Arc::clone(&app.storage));
    drop(app);
    pin_to(&mut fresh, &ws);
    let rows = fresh_rows(&mut fresh);
    assert!(
        matches!(
            leader_row(&rows, &a.session),
            Some(SidebarRow::TeamLeader { state: LeaderState::Done, team_name, .. })
                if team_name == "alpha"
        ),
        "rows: {rows:?}"
    );
    assert_eq!(teammate_rows(&rows), 0, "rows: {rows:?}");
}

#[tokio::test]
async fn test_sidebar_team_rows_custom_leader_resumes_as_itself_after_restart() {
    let (_scratch, ws) = workspace();
    install_custom_leader(&ws);
    let (mut app, primary) = app_with_primary(&ws);
    let a = add_leader(&mut app, &ws, &primary, "alpha", &[]);
    app.active_tasks
        .push(running_task(&primary, &a.session, "review-boss"));
    let _ = fresh_rows(&mut app);

    // Restart: the leader's task is gone, its team still Active (crashed).
    let mut fresh = support::make_app_with_storage(Arc::clone(&app.storage));
    drop(app);
    pin_to(&mut fresh, &ws);
    let agents = support::attach_leader_runtime(&mut fresh);
    let rows = fresh_rows(&mut fresh);
    let at = rows
        .iter()
        .position(|r| {
            matches!(r, SidebarRow::TeamLeader { session_id, state: LeaderState::Crashed, .. }
                if *session_id == a.session)
        })
        .expect("crashed leader row");
    click_row(&mut fresh, at, false);

    submit(&mut fresh, "status?").await;
    drain_resumes(&mut fresh, &a.session).await;
    let runs: Vec<String> = agents
        .tasks_snapshot()
        .await
        .into_iter()
        .filter(|t| t.child_session_id == a.session)
        .map(|t| t.agent_name)
        .collect();
    assert_eq!(runs, ["review-boss"], "status: {}", fresh.status);
}

#[tokio::test]
async fn test_sidebar_team_rows_prompt_to_ended_teammate_refused() {
    let (_scratch, ws) = workspace();
    let (mut app, primary) = app_with_primary(&ws);
    let a = add_leader(&mut app, &ws, &primary, "alpha", &["rev-1"]);
    let rows = fresh_rows(&mut app);
    let at = rows
        .iter()
        .position(|r| matches!(r, SidebarRow::Teammate { .. }))
        .expect("teammate row");
    click_row(&mut app, at, false);
    // The team is cleaned up while the teammate's session stays open.
    std::fs::remove_dir_all(&a.team_dir).expect("remove team dir");
    let _ = fresh_rows(&mut app);
    assert_eq!(
        app.session.session_id.as_deref(),
        Some(a.teammates[0].as_str())
    );

    submit(&mut app, "go").await;

    assert_eq!(app.status, status_text::TEAMMATE_TEAM_ENDED);
    assert_eq!(app.session.input, "go");
    assert!(!app.session.is_processing, "no turn was started");
}

/// A team refresh before the session list has loaded must not prune the
/// recorded leaders: none of their parents is listed yet only because
/// nothing is.
#[tokio::test]
async fn test_sidebar_team_rows_records_kept_until_sessions_load() {
    let (_scratch, ws) = workspace();
    let (mut app, primary) = app_with_primary(&ws);
    let a = add_leader(&mut app, &ws, &primary, "alpha", &["rev-1"]);
    app.active_tasks
        .push(running_task(&primary, &a.session, "team-leader"));
    let _ = fresh_rows(&mut app);
    let recorded = app
        .storage
        .get_setting("team.leaders")
        .expect("read")
        .expect("leaders recorded");
    assert!(recorded.contains(&a.session), "recorded: {recorded}");

    // A fresh App over the same database whose session list has not loaded
    // (or failed to load): only the team rows refresh.
    let mut fresh = support::make_app_with_storage(Arc::clone(&app.storage));
    drop(app);
    pin_to(&mut fresh, &ws);
    fresh.sidebar.dirty = false;
    fresh.sidebar.teams_dirty = true;
    refresh_if_dirty(&mut fresh);

    let after = fresh
        .storage
        .get_setting("team.leaders")
        .expect("read")
        .expect("leaders still recorded");
    assert!(after.contains(&a.session), "recorded: {after}");
}

/// A storage read failure during a team refresh must not rewrite the recorded
/// leaders from an incomplete list and erase the leader's record.
#[tokio::test]
async fn test_sidebar_team_rows_failed_read_keeps_the_recorded_leader() {
    let (_scratch, ws) = workspace();
    let (mut app, primary) = app_with_primary(&ws);
    let leader = app
        .session_processor
        .session_manager
        .create_child_session(ws.clone(), &primary, SessionKind::Subagent)
        .expect("leader session")
        .id;
    let known = format!(r#"{{"{leader}":{{"agent_name":"team-leader","team_name":"alpha"}}}}"#);
    app.storage
        .set_setting("team.leaders", &known)
        .expect("record leader");
    app.sidebar.sessions_loaded = true;

    // The sessions table is unreadable for this refresh pass; `parent_of`
    // fails for the recorded leader instead of reporting it absent.
    {
        let conn = app.storage.conn_lock_for_test().expect("connection");
        conn.execute_batch("ALTER TABLE sessions RENAME TO sessions_unreadable")
            .expect("make sessions unreadable");
    }
    app.sidebar.dirty = false;
    app.sidebar.teams_dirty = true;
    refresh_if_dirty(&mut app);
    {
        let conn = app.storage.conn_lock_for_test().expect("connection");
        conn.execute_batch("ALTER TABLE sessions_unreadable RENAME TO sessions")
            .expect("restore sessions");
    }

    let after = app
        .storage
        .get_setting("team.leaders")
        .expect("read")
        .expect("leaders still recorded");
    assert!(
        after.contains(&leader),
        "a failed read must keep the recorded leader: {after}"
    );
}

/// A malformed recorded-leaders value must not be replaced by a fresh map.
#[tokio::test]
async fn test_sidebar_team_rows_malformed_record_is_not_overwritten() {
    let (_scratch, ws) = workspace();
    let (mut app, primary) = app_with_primary(&ws);
    let a = add_leader(&mut app, &ws, &primary, "alpha", &["rev-1"]);
    app.active_tasks
        .push(running_task(&primary, &a.session, "team-leader"));
    let _ = fresh_rows(&mut app);

    let malformed = "{not json";
    app.storage
        .set_setting("team.leaders", malformed)
        .expect("write malformed leaders");
    app.sidebar.dirty = false;
    app.sidebar.teams_dirty = true;
    refresh_if_dirty(&mut app);

    let after = app
        .storage
        .get_setting("team.leaders")
        .expect("read")
        .expect("still stored");
    assert_eq!(
        after, malformed,
        "a malformed record must be left as it was, not replaced from a partial view"
    );
}

/// Adds a member that has not started yet (no session), as a swarm subtask
/// waiting on its dependencies is: `Blocked` until its predecessors finish.
fn add_unstarted_member(leader: &Leader, name: &str, agent_id: &str) {
    let mut store = TeamStore::load(&leader.team_dir).expect("load team");
    let mut member = TeamMember::new(name, agent_id, "general");
    member.status = MemberStatus::Blocked;
    store.config.members.push(member);
    store.save().expect("save team");
}

#[tokio::test]
async fn test_sidebar_team_rows_lists_not_yet_started_member() {
    let (_scratch, ws) = workspace();
    let (mut app, primary) = app_with_primary(&ws);
    let a = add_leader(&mut app, &ws, &primary, "alpha", &["swarm-s1"]);
    add_unstarted_member(&a, "swarm-s3", "tm-003");
    app.active_tasks
        .push(running_task(&primary, &a.session, "team-leader"));

    let rows = fresh_rows(&mut app);
    let blocked = rows
        .iter()
        .find(|r| matches!(r, SidebarRow::Teammate { name, .. } if name == "swarm-s3"));
    assert!(
        matches!(
            blocked,
            Some(SidebarRow::Teammate {
                session_id: None,
                status: MemberStatus::Blocked,
                ..
            })
        ),
        "rows: {rows:?}"
    );
    assert_eq!(teammate_rows(&rows), 2);
}

#[tokio::test]
async fn test_sidebar_team_rows_not_yet_started_member_does_not_open() {
    let (_scratch, ws) = workspace();
    let (mut app, primary) = app_with_primary(&ws);
    let a = add_leader(&mut app, &ws, &primary, "alpha", &["swarm-s1"]);
    add_unstarted_member(&a, "swarm-s3", "tm-003");
    app.active_tasks
        .push(running_task(&primary, &a.session, "team-leader"));

    let rows = fresh_rows(&mut app);
    let at = rows
        .iter()
        .position(|r| matches!(r, SidebarRow::Teammate { name, .. } if name == "swarm-s3"))
        .expect("swarm-s3 row");
    let status_before = app.status.clone();
    click_row(&mut app, at, false);

    assert_eq!(app.session.session_id.as_deref(), Some(primary.as_str()));
    assert_eq!(app.status, status_before, "an unstarted row is inert");
}

#[tokio::test]
async fn test_sidebar_team_rows_unstarted_member_becomes_full_row_once_started() {
    let (_scratch, ws) = workspace();
    let (mut app, primary) = app_with_primary(&ws);
    let a = add_leader(&mut app, &ws, &primary, "alpha", &["swarm-s1"]);
    add_unstarted_member(&a, "swarm-s3", "tm-003");
    app.active_tasks
        .push(running_task(&primary, &a.session, "team-leader"));
    let _ = fresh_rows(&mut app);

    // Its predecessors finished: the swarm starts it in a session of its own.
    let session = app
        .session_processor
        .session_manager
        .create_child_session(ws.to_path_buf(), &a.session, SessionKind::Teammate)
        .expect("teammate session")
        .id;
    let mut store = TeamStore::load(&a.team_dir).expect("load team");
    let member = store
        .config
        .members
        .iter_mut()
        .find(|m| m.name == "swarm-s3")
        .expect("swarm-s3");
    member.session_id = Some(session.clone());
    member.status = MemberStatus::Working;
    store.save().expect("save team");
    app.sidebar.teams_dirty = true;

    let rows = fresh_rows(&mut app);
    let at = rows
        .iter()
        .position(|r| matches!(r, SidebarRow::Teammate { name, .. } if name == "swarm-s3"))
        .expect("swarm-s3 row");
    assert!(
        matches!(&rows[at], SidebarRow::Teammate { session_id: Some(id), status: MemberStatus::Working, .. } if *id == session),
        "row: {:?}",
        rows[at]
    );
    click_row(&mut app, at, false);
    assert_eq!(app.session.session_id.as_deref(), Some(session.as_str()));
}

/// A team of `members` (`(name, agent_id)`) for `waiting_for_names`.
fn team_of(members: &[(&str, &str)]) -> codemason_agent::team::TeamConfig {
    let mut team = codemason_agent::team::TeamConfig::new("alpha", "lead");
    for (name, id) in members {
        team.members.push(TeamMember::new(*name, *id, "general"));
    }
    team
}

/// A task `id` assigned to `agent`, depending on `deps`, in `status`.
fn task(
    id: &str,
    agent: &str,
    deps: &[&str],
    status: codemason_agent::team::TaskStatus,
) -> codemason_agent::team::Task {
    let mut t = codemason_agent::team::Task::new(id, id);
    t.assigned_to = Some(agent.to_string());
    t.depends_on = deps.iter().map(|d| (*d).to_string()).collect();
    t.status = status;
    t
}

#[test]
fn test_sidebar_team_rows_waiting_for_lists_unfinished_predecessors() {
    use codemason_agent::team::TaskStatus;
    use codemason_app_core::sessions_sidebar_state::waiting_for_names;
    let team = team_of(&[
        ("swarm-s1", "tm-001"),
        ("swarm-s2", "tm-002"),
        ("swarm-s3", "tm-003"),
    ]);
    let tasks = vec![
        task("s1", "tm-001", &[], TaskStatus::Completed),
        task("s2", "tm-002", &[], TaskStatus::InProgress),
        task("s3", "tm-003", &["s1", "s2"], TaskStatus::Pending),
    ];
    assert_eq!(waiting_for_names(&team, &tasks, "tm-003"), vec!["swarm-s2"]);
    assert_eq!(
        waiting_for_names(&team, &tasks, "tm-002"),
        Vec::<String>::new()
    );

    // A predecessor with no assignee is named by its task id.
    let tasks = vec![
        codemason_agent::team::Task::new("s9", "s9"),
        task("s3", "tm-003", &["s9"], TaskStatus::Pending),
    ];
    assert_eq!(waiting_for_names(&team, &tasks, "tm-003"), vec!["task s9"]);
}

/// A child session of `parent` with no running task, like a sub-agent that
/// finished before a restart.
fn finished_child(app: &App, ws: &Path, parent: &str) -> String {
    app.session_processor
        .session_manager
        .create_child_session(ws.to_path_buf(), parent, SessionKind::Subagent)
        .expect("finished child session")
        .id
}

#[tokio::test]
async fn test_sidebar_team_rows_leader_spawned_by_finished_subagent_listed() {
    // The user prompts a finished swarm leader's session after a restart and
    // it spawns a new team-leader: the new leader's direct parent has no row.
    let (_scratch, ws) = workspace();
    let (mut app, primary) = app_with_primary(&ws);
    let old = finished_child(&app, &ws, &primary);
    let leader = app
        .session_processor
        .session_manager
        .create_child_session(ws.clone(), &old, SessionKind::Subagent)
        .expect("leader session")
        .id;
    app.active_tasks
        .push(running_task(&old, &leader, "team-leader"));

    let rows = fresh_rows(&mut app);
    let at = session_at(&rows, &primary);
    let found = rows.iter().position(
        |r| matches!(r, SidebarRow::TeamLeader { session_id, .. } if *session_id == leader),
    );
    assert!(
        found.is_some_and(|i| i > at),
        "the leader is listed under its top-level session: {rows:?}"
    );
}

#[tokio::test]
async fn test_sidebar_team_rows_leader_spawned_by_running_subagent_listed() {
    let (_scratch, ws) = workspace();
    let (mut app, primary) = app_with_primary(&ws);
    let mid = finished_child(&app, &ws, &primary);
    app.active_tasks
        .push(running_task(&primary, &mid, "explore"));
    let leader = app
        .session_processor
        .session_manager
        .create_child_session(ws.clone(), &mid, SessionKind::Subagent)
        .expect("leader session")
        .id;
    app.active_tasks
        .push(running_task(&mid, &leader, "team-leader"));

    let rows = fresh_rows(&mut app);
    assert!(
        leader_row(&rows, &leader).is_some(),
        "a leader spawned by a sub-agent is listed as a leader: {rows:?}"
    );
}

#[tokio::test]
async fn test_sidebar_team_rows_subagent_of_finished_parent_listed_after_restart() {
    // `subagent_parents` is in memory only; after a restart the chain comes
    // from the stored sessions.
    let (_scratch, ws) = workspace();
    let (mut app, primary) = app_with_primary(&ws);
    let old = finished_child(&app, &ws, &primary);
    let child = finished_child(&app, &ws, &old);
    app.subagent_parents.clear();
    app.active_tasks.push(running_task(&old, &child, "explore"));

    let rows = fresh_rows(&mut app);
    assert!(
        rows.iter()
            .any(|r| matches!(r, SidebarRow::SubAgent { id, .. } if *id == child)),
        "the grandchild hangs under its nearest listed ancestor: {rows:?}"
    );
}

#[tokio::test]
async fn test_sidebar_team_rows_finished_leader_without_record_found_from_teammates() {
    // A finished leader whose team was cleaned up and whose record is gone is
    // still a sub-agent session with teammate children in storage.
    let (_scratch, ws) = workspace();
    let (mut app, primary) = app_with_primary(&ws);
    let a = add_leader(&mut app, &ws, &primary, "alpha", &["rev-1", "rev-2"]);
    std::fs::remove_dir_all(&a.team_dir).expect("remove team dir");

    let rows = fresh_rows(&mut app);
    let at = session_at(&rows, &primary);
    let found = rows.iter().position(|r| {
        matches!(r, SidebarRow::TeamLeader { session_id, state: LeaderState::Done, .. }
            if *session_id == a.session)
    });
    assert!(
        found.is_some_and(|i| i > at),
        "the finished leader is listed under its parent: {rows:?}"
    );
}

#[tokio::test]
async fn test_sidebar_team_rows_leader_record_survives_parent_unlisted() {
    // Archiving the parent hides the leader; unarchiving must bring it back
    // after a restart, so hiding it must not erase its record.
    let (_scratch, ws) = workspace();
    let (mut app, primary) = app_with_primary(&ws);
    let leader = app
        .session_processor
        .session_manager
        .create_child_session(ws.clone(), &primary, SessionKind::Subagent)
        .expect("leader session")
        .id;
    app.active_tasks
        .push(running_task(&primary, &leader, "team-leader"));
    let _ = fresh_rows(&mut app);
    app.active_tasks.clear();
    app.storage.archive_session(&primary).expect("archive");
    let _ = fresh_rows(&mut app);
    app.storage.unarchive_session(&primary).expect("unarchive");

    let mut fresh = support::make_app_with_storage(Arc::clone(&app.storage));
    drop(app);
    pin_to(&mut fresh, &ws);
    let rows = fresh_rows(&mut fresh);
    assert!(
        leader_row(&rows, &leader).is_some(),
        "the leader is listed again: {rows:?}"
    );
}

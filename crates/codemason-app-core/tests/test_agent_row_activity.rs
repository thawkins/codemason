//! Whether an agent row of the Sessions pane is active
//! (`agent_rows::is_active`): its loop is working right now (a turn in
//! flight, a running shell process), as opposed to waiting on the user,
//! blocked, paused, idle, finished or crashed. The row's activity indicator
//! and the state line of its tooltip follow it.
//!
//! Teams are written under the git-ignored
//! `target/temp/test_agent_row_activity/` tree only.

use std::path::{Path, PathBuf};

use codemason_agent::permission::PermissionRequest;
use codemason_agent::task::{ReportStatus, TaskEntry, TaskStatus};
use codemason_agent::team::{MemberStatus, TeamMember, TeamStore};
use codemason_app_core::agent_rows::{TipTone, activity_label, awaits_user, is_active, tip};
use codemason_app_core::app::{App, BgTaskView, CompletedTaskRow};
use codemason_app_core::sessions_sidebar_state::{SidebarRow, build_rows, refresh_if_dirty};
use codemason_storage::SessionKind;

#[path = "support/mod.rs"]
mod support;

/// A fresh scratch project under `target/temp/test_agent_row_activity/<test>`.
fn workspace(test: &str) -> PathBuf {
    let dir = PathBuf::from(env!("CARGO_MANIFEST_DIR"))
        .join("../../target/temp/test_agent_row_activity")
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
fn child(app: &App, ws: &Path, parent: &str, kind: SessionKind) -> String {
    app.session_processor
        .session_manager
        .create_child_session(ws.to_path_buf(), parent, kind)
        .expect("child session")
        .id
}

/// A task of `agent` in `child` under `parent`, in `status`.
fn task(parent: &str, child: &str, agent: &str, status: TaskStatus) -> TaskEntry {
    TaskEntry {
        id: format!("task-{child}"),
        parent_session_id: parent.to_string(),
        child_session_id: child.to_string(),
        agent_name: agent.to_string(),
        task_prompt: "work".to_string(),
        model: None,
        background: true,
        detached: false,
        status,
        result: None,
        error: None,
        created_at: chrono::Utc::now(),
        completed_at: None,
        reported: false,
        waiter_count: 0,
        output_file: None,
        report_status: ReportStatus::default(),
        time_bound_secs: None,
    }
}

/// The rows after a full refresh.
fn fresh_rows(app: &mut App) -> Vec<SidebarRow> {
    app.sidebar.dirty = true;
    refresh_if_dirty(app);
    build_rows(app)
}

/// The first row matching `pick`.
fn row(rows: &[SidebarRow], pick: impl Fn(&SidebarRow) -> bool) -> SidebarRow {
    rows.iter().find(|r| pick(r)).cloned().expect("row listed")
}

/// Whether the row's tooltip agrees with `active`: its one state line says
/// the agent is working exactly when it is. The state word differs per row
/// kind (`running`, `working`, `blocked`, ...), so it is the tone that has to
/// agree; the words are checked per kind in `test_agent_row_actions`.
fn tooltip_agrees(app: &App, row: &SidebarRow, active: bool) {
    let tip = tip(app, row).expect("an agent row has a tooltip");
    let want = if active {
        TipTone::Active
    } else {
        TipTone::Resting
    };
    if active {
        assert_eq!(tip.tone, want, "{} in {tip:?}", tip.state);
    } else {
        assert_ne!(
            tip.tone,
            TipTone::Active,
            "not reported as working: {} in {tip:?}",
            tip.state
        );
    }
    // The indicator's word and the tooltip's state line agree, so a row's
    // arrow and its tooltip never tell two stories.
    assert_eq!(
        tip.tone == TipTone::Active,
        activity_label(active) == "Active",
        "{} against {} in {tip:?}",
        tip.state,
        activity_label(active)
    );
}

#[tokio::test]
async fn test_agent_row_activity_session() {
    let ws = workspace("session");
    let (mut app, primary) = app_with_primary(&ws);
    let pick = |r: &SidebarRow| matches!(r, SidebarRow::Session { id, .. } if *id == primary);
    let rows = fresh_rows(&mut app);
    let session = row(&rows, pick);
    assert!(!is_active(&app, &session), "idle");
    tooltip_agrees(&app, &session, false);
    app.session.is_processing = true;
    assert!(is_active(&app, &session), "a turn in flight");
    tooltip_agrees(&app, &session, true);
    app.session
        .questions
        .push(codemason_app_core::app::PendingQuestion::new(
            codemason_app_core::app::QuestionRequest {
                id: "q1".to_string(),
                session_id: primary.clone(),
                question: "go on?".to_string(),
                options: vec!["yes".to_string()],
                default_index: None,
                expire_at_ms: None,
                secret: false,
            },
        ));
    assert!(!is_active(&app, &session), "waiting on the user");
    app.session.questions.clear();
    app.session.is_processing = false;
    app.session.agent_halted = true;
    assert!(!is_active(&app, &session), "halted");
}

#[tokio::test]
async fn test_agent_row_activity_subagent_and_finished() {
    let ws = workspace("subagent");
    let (mut app, primary) = app_with_primary(&ws);
    let sub = child(&app, &ws, &primary, SessionKind::Subagent);
    app.active_tasks
        .push(task(&primary, &sub, "explore", TaskStatus::Running));
    let rows = fresh_rows(&mut app);
    let running = row(&rows, |r| matches!(r, SidebarRow::SubAgent { .. }));
    assert!(is_active(&app, &running));
    tooltip_agrees(&app, &running, true);
    for status in [TaskStatus::Suspended, TaskStatus::Terminating] {
        app.active_tasks[0].status = status.clone();
        assert!(!is_active(&app, &running), "{status:?}");
    }

    let done = child(&app, &ws, &primary, SessionKind::Subagent);
    let now = chrono::Utc::now();
    app.agents_history.push_front(CompletedTaskRow {
        id: format!("task-{done}"),
        child_session_id: done,
        parent_session_id: primary.clone(),
        agent_name: "finder".to_string(),
        model: None,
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
    let finished = row(&rows, |r| matches!(r, SidebarRow::FinishedSubAgent { .. }));
    assert!(!is_active(&app, &finished));
    tooltip_agrees(&app, &finished, false);
}

#[tokio::test]
async fn test_agent_row_activity_leader_and_teammates() {
    let ws = workspace("team");
    let (mut app, primary) = app_with_primary(&ws);
    let leader = child(&app, &ws, &primary, SessionKind::Subagent);
    let mut store = TeamStore::create("alpha", &leader, &ws, true).expect("team");
    let statuses = [
        MemberStatus::Working,
        MemberStatus::Idle,
        MemberStatus::PlanPending,
        MemberStatus::Blocked,
        MemberStatus::Suspended,
        MemberStatus::Stopped,
    ];
    for (n, status) in statuses.iter().enumerate() {
        let session = child(&app, &ws, &leader, SessionKind::Teammate);
        let mut member = TeamMember::new(format!("m{n}"), format!("tm-{n:03}"), "general");
        member.session_id = Some(session);
        member.status = *status;
        store.config.members.push(member);
    }
    // A teammate that has not started.
    let mut later = TeamMember::new("later", "tm-099", "general");
    later.status = MemberStatus::Working;
    store.config.members.push(later);
    store.save().expect("save team");
    app.active_tasks
        .push(task(&primary, &leader, "team-leader", TaskStatus::Running));
    let rows = fresh_rows(&mut app);
    let lead = row(&rows, |r| matches!(r, SidebarRow::TeamLeader { .. }));
    assert!(is_active(&app, &lead), "a running leader");
    tooltip_agrees(&app, &lead, true);
    for (n, status) in statuses.iter().enumerate() {
        let name = format!("m{n}");
        let mate = row(
            &rows,
            |r| matches!(r, SidebarRow::Teammate { name: m, .. } if *m == name),
        );
        let want = *status == MemberStatus::Working;
        assert_eq!(is_active(&app, &mate), want, "{status:?}");
        tooltip_agrees(&app, &mate, want);
    }
    let unstarted = row(
        &rows,
        |r| matches!(r, SidebarRow::Teammate { name, .. } if name == "later"),
    );
    assert!(!is_active(&app, &unstarted), "not started");

    app.active_tasks[0].status = TaskStatus::Suspended;
    let rows = fresh_rows(&mut app);
    let lead = row(&rows, |r| matches!(r, SidebarRow::TeamLeader { .. }));
    assert!(!is_active(&app, &lead), "a paused leader");
    app.active_tasks.clear();
    let rows = fresh_rows(&mut app);
    let lead = row(&rows, |r| matches!(r, SidebarRow::TeamLeader { .. }));
    assert!(!is_active(&app, &lead), "a crashed leader");
}

#[tokio::test]
async fn test_agent_row_activity_awaits_user() {
    let ws = workspace("awaits");
    let (mut app, primary) = app_with_primary(&ws);
    let sub = child(&app, &ws, &primary, SessionKind::Subagent);
    app.active_tasks
        .push(task(&primary, &sub, "explore", TaskStatus::Running));
    let rows = fresh_rows(&mut app);
    let session = row(
        &rows,
        |r| matches!(r, SidebarRow::Session { id, .. } if *id == primary),
    );
    let subagent = row(&rows, |r| matches!(r, SidebarRow::SubAgent { .. }));
    assert!(!awaits_user(&app, &session), "nothing pending yet");
    assert!(
        !awaits_user(&app, &subagent),
        "a working sub-agent's session does not wait"
    );
    assert!(!awaits_user(&app, &SidebarRow::NewSession));
    // A question on the open session makes its row wait on the user.
    app.session
        .questions
        .push(codemason_app_core::app::PendingQuestion::new(
            codemason_app_core::app::QuestionRequest {
                id: "q1".to_string(),
                session_id: primary.clone(),
                question: "go on?".to_string(),
                options: vec!["yes".to_string()],
                default_index: None,
                expire_at_ms: None,
                secret: false,
            },
        ));
    let rows = fresh_rows(&mut app);
    let session = row(
        &rows,
        |r| matches!(r, SidebarRow::Session { id, .. } if *id == primary),
    );
    assert!(awaits_user(&app, &session), "a question is pending");
    let subagent = row(&rows, |r| matches!(r, SidebarRow::SubAgent { .. }));
    assert!(
        !awaits_user(&app, &subagent),
        "the sub-agent's own session does not wait"
    );
}

#[tokio::test]
async fn test_agent_row_activity_subagent_question_marks_the_asking_row() {
    // A sub-agent's session asks its own question. The question is filed in the
    // window's queue while the *parent* session is focused, so the mark must
    // follow the `session_id` the request names, not the view holding it: the
    // blocked sub-agent's row is marked and stops claiming to be active, and
    // the focused session's row is not marked.
    let ws = workspace("subagent_question");
    let (mut app, primary) = app_with_primary(&ws);
    let sub = child(&app, &ws, &primary, SessionKind::Subagent);
    app.active_tasks
        .push(task(&primary, &sub, "explore", TaskStatus::Running));
    app.session.is_processing = true;
    app.session
        .questions
        .push(codemason_app_core::app::PendingQuestion::new(
            codemason_app_core::app::QuestionRequest {
                id: "q-sub".to_string(),
                session_id: sub.clone(),
                question: "which file?".to_string(),
                options: vec!["a".to_string()],
                default_index: None,
                expire_at_ms: None,
                secret: false,
            },
        ));
    let rows = fresh_rows(&mut app);
    let session = row(
        &rows,
        |r| matches!(r, SidebarRow::Session { id, .. } if *id == primary),
    );
    let subagent = row(&rows, |r| matches!(r, SidebarRow::SubAgent { .. }));
    assert!(
        awaits_user(&app, &subagent),
        "the asking sub-agent's row is marked"
    );
    assert!(
        !is_active(&app, &subagent),
        "a sub-agent blocked on its question is not active"
    );
    tooltip_agrees(&app, &subagent, false);
    assert!(
        !awaits_user(&app, &session),
        "the focused session is not the one that asked"
    );
    assert!(is_active(&app, &session), "the focused session still runs");

    // The same holds for a permission prompt a sub-agent raises.
    app.session.questions.clear();
    app.session.permission_queue.push_back(PermissionRequest {
        id: "perm-sub".to_string(),
        session_id: sub.clone(),
        permission: "bash".to_string(),
        patterns: vec!["rm -rf target/temp/x".to_string()],
        metadata: serde_json::Value::Null,
        tool_call_id: None,
    });
    assert!(awaits_user(&app, &subagent), "the blocked sub-agent");
    assert!(!awaits_user(&app, &session), "the focused session");
    app.session.permission_queue.clear();
    assert!(!awaits_user(&app, &subagent), "nothing pending again");
}

/// A question pending for `session_id`, as a session's own loop raises one.
fn ask(app: &mut App, session_id: &str) {
    app.session
        .questions
        .push(codemason_app_core::app::PendingQuestion::new(
            codemason_app_core::app::QuestionRequest {
                id: "q-ask".to_string(),
                session_id: session_id.to_string(),
                question: "go on?".to_string(),
                options: vec!["yes".to_string()],
                default_index: None,
                expire_at_ms: None,
                secret: false,
            },
        ));
}

#[tokio::test]
async fn test_agent_row_activity_leader_and_teammate_waiting_outranks_running() {
    // A leader and a started teammate park their loop on the same permission
    // request or question a session does. Their status still reads `running` /
    // `working`, so a state line decided per kind reported them as busy while
    // the pane painted the `!` that says they wait on the user. The state line
    // now follows `awaits_user` for every row kind, so the mark and the tip
    // cannot disagree.
    let ws = workspace("waiting_team");
    let (mut app, primary) = app_with_primary(&ws);
    let leader = child(&app, &ws, &primary, SessionKind::Subagent);
    let mate_session = child(&app, &ws, &leader, SessionKind::Teammate);
    let mut store = TeamStore::create("alpha", &leader, &ws, true).expect("team");
    let mut member = TeamMember::new("rev", "tm-001", "general");
    member.session_id = Some(mate_session.clone());
    member.status = MemberStatus::Working;
    store.config.members.push(member);
    store.save().expect("save team");
    app.active_tasks
        .push(task(&primary, &leader, "team-leader", TaskStatus::Running));
    let rows = fresh_rows(&mut app);
    let lead = row(&rows, |r| matches!(r, SidebarRow::TeamLeader { .. }));
    let mate = row(&rows, |r| matches!(r, SidebarRow::Teammate { .. }));
    assert_eq!(tip(&app, &lead).expect("leader tip").state, "running");
    assert_eq!(tip(&app, &mate).expect("teammate tip").state, "working");

    // The leader's own session asks; its row waits, and the teammate that is
    // still working is untouched.
    ask(&mut app, &leader);
    let lead_tip = tip(&app, &lead).expect("leader tip");
    assert_eq!(lead_tip.state, "waiting for you");
    assert_eq!(lead_tip.tone, TipTone::Waiting);
    assert!(awaits_user(&app, &lead), "the pane marks it with `!`");
    assert_eq!(
        tip(&app, &mate).expect("teammate tip").state,
        "working",
        "another member's question is not its own"
    );

    // The teammate's own session asks; now that row waits instead.
    app.session.questions.clear();
    ask(&mut app, &mate_session);
    let mate_tip = tip(&app, &mate).expect("teammate tip");
    assert_eq!(mate_tip.state, "waiting for you");
    assert_eq!(mate_tip.tone, TipTone::Waiting);
    assert!(awaits_user(&app, &mate), "the pane marks it with `!`");
    assert_eq!(
        tip(&app, &lead).expect("leader tip").state,
        "running",
        "the leader is not the one that asked"
    );
}

#[tokio::test]
async fn test_agent_row_activity_unread_reads_the_live_view() {
    // `handle_background_event` sets `SessionView::unread` when a background
    // turn finishes, and `attention_of` - which decides the row's attention
    // dot - reads that flag as well as the cached sidebar set. A state line
    // that read only the set called an unread row idle while its own dot said
    // unread, for as long as the two disagreed.
    let ws = workspace("unread");
    let (mut app, primary) = app_with_primary(&ws);
    let rows = fresh_rows(&mut app);
    let pick = |r: &SidebarRow| matches!(r, SidebarRow::Session { id, .. } if *id == primary);
    let session = row(&rows, pick);
    assert_eq!(tip(&app, &session).expect("session tip").state, "idle");

    // The live view alone: the cached set has not been refreshed yet.
    app.session.unread = true;
    assert_eq!(
        tip(&app, &session).expect("session tip").state,
        "unread",
        "the live view's flag is what the attention dot reads"
    );
    app.session.unread = false;
    assert_eq!(tip(&app, &session).expect("session tip").state, "idle");

    // The cached set alone still counts, so a session with no open view is
    // reported unread from it.
    app.sidebar.unread.insert(primary.clone());
    assert_eq!(tip(&app, &session).expect("session tip").state, "unread");
}

#[tokio::test]
async fn test_agent_row_activity_shell_task() {
    let ws = workspace("shell");
    let (mut app, primary) = app_with_primary(&ws);
    for (id, status) in [("bg-run", "running"), ("bg-done", "completed")] {
        app.bg_tasks.push(BgTaskView {
            id: id.to_string(),
            session_id: primary.clone(),
            command: format!("make {id}"),
            status: status.to_string(),
            created_at: chrono::Utc::now(),
            completed_at: None,
            exit_code: None,
        });
    }
    let rows = fresh_rows(&mut app);
    let running = row(
        &rows,
        |r| matches!(r, SidebarRow::ShellTask { task_id, .. } if task_id == "bg-run"),
    );
    let done = row(
        &rows,
        |r| matches!(r, SidebarRow::ShellTask { task_id, .. } if task_id == "bg-done"),
    );
    assert!(is_active(&app, &running));
    tooltip_agrees(&app, &running, true);
    assert!(!is_active(&app, &done));
    tooltip_agrees(&app, &done, false);
    assert!(!is_active(&app, &SidebarRow::NewSession));
}

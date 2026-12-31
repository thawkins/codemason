//! The session map's snapshot (`docs/superpowers/specs/
//! 2026-12-26-session-map-design.md`): what each session, agent, run and
//! request is shown as, what waits for the user, and what the filters show.
//!
//! Sessions live in in-memory storage; teams and specs are written under the
//! git-ignored `target/temp/` tree only.

use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::sync::atomic::AtomicBool;
use std::time::Duration;

use crate::term_events::CrosstermAppExt;
use crate::term_events::{KeyCode, KeyEvent, KeyModifiers};
use codemason_agent::event::{Event, FinishReason};
use codemason_agent::permission::PermissionRequest;
use codemason_agent::session::loop_state::LoopSpec;
use codemason_agent::task::{ReportStatus, TaskEntry, TaskStatus};
use codemason_agent::team::{MemberStatus, TeamMember, TeamStore};
use codemason_app_core::agent_rows::target_of;
use codemason_app_core::app::{
    App, CompletedTaskRow, ConfiguredProvider, PendingQuestion, PlanApprovalState, ProviderSource,
    QuestionRequest, QueuedInput, RowAction, SessionView, SpecImplState,
};
use codemason_app_core::message_blocks::SpecTaskState;
use codemason_app_core::session_map::{
    Counts, Filters, MapAgent, MapRequest, MapSession, NO_PROJECT, RequestStatus, Snapshot,
    SpecRunState, Waiting, Work, snapshot,
};
use codemason_app_core::sessions_sidebar_state::{SidebarRow, build_rows, session_agents};
use codemason_storage::{
    ProjectRemoteRow, RequestKey, RequestProblem, SessionKind, SessionRequest,
};

#[path = "support/mod.rs"]
mod support;

const HOST: &str = "github.com";
const REPO: &str = "acme/app";
/// Every group on.
pub const ALL: Filters = Filters {
    working: true,
    needs_you: true,
    waits_for_autofix: true,
    open_requests: true,
    idle: true,
};
/// Every group off.
pub const NONE: Filters = Filters {
    working: false,
    needs_you: false,
    waits_for_autofix: false,
    open_requests: false,
    idle: false,
};

/// An app in a scratch project of its own, with `sessions` in `/work/app`.
pub fn app_with(sessions: &[&str]) -> (tempfile::TempDir, App) {
    let temp = crate::test_temp_dir().expect("scratch dir");
    let mut app = support::make_app();
    std::fs::create_dir_all(temp.path().join(".codemason")).expect("project dir");
    app.cwd_path = temp.path().to_path_buf();
    app.cwd = temp.path().display().to_string();
    app.session.session_id = None;
    for id in sessions {
        app.storage
            .create_session(id, "/work/app")
            .expect("session");
    }
    (temp, app)
}

/// A snapshot after a fresh read of storage.
pub fn fresh(app: &mut App, filters: Filters) -> Snapshot {
    app.sidebar.dirty = true;
    snapshot(app, filters)
}

pub fn session<'a>(map: &'a Snapshot, id: &str) -> &'a MapSession {
    map.projects
        .iter()
        .flat_map(|p| &p.sessions)
        .find(|s| s.id == id)
        .unwrap_or_else(|| panic!("{id} is shown: {map:?}"))
}

pub fn shown(map: &Snapshot) -> Vec<&str> {
    let mut ids: Vec<&str> = map
        .projects
        .iter()
        .flat_map(|p| p.sessions.iter().map(|s| s.id.as_str()))
        .collect();
    ids.sort_unstable();
    ids
}

fn agent<'a>(session: &'a MapSession, name: &str) -> &'a MapAgent {
    session
        .agents
        .iter()
        .find(|a| a.name == name)
        .unwrap_or_else(|| panic!("agent {name}: {session:?}"))
}

fn request(map: &Snapshot, number: u64) -> &MapRequest {
    map.projects
        .iter()
        .flat_map(|p| &p.requests)
        .find(|r| r.key.2 == number)
        .unwrap_or_else(|| panic!("request {number} is shown: {map:?}"))
}

fn key(number: u64) -> RequestKey {
    (HOST.to_string(), REPO.to_string(), number)
}

fn asks(id: &str) -> Waiting {
    Waiting::Session { id: id.to_string() }
}

/// Changes the view of session `id`, opened in the background if it is not.
pub fn edit(app: &mut App, id: &str, change: impl FnOnce(&mut SessionView)) {
    let open = app
        .background
        .position(id)
        .and_then(|at| app.background.remove(at));
    let mut view = open.unwrap_or_else(|| {
        SessionView::new(
            app.session.agent_name.clone(),
            app.session.agent_info.clone(),
            app.session.current_agent_index,
        )
    });
    view.session_id = Some(id.to_string());
    change(&mut view);
    app.background.insert_front(view);
}

pub async fn turn_starts(app: &mut App, id: &str) {
    app.handle_event(Event::MessageStart {
        session_id: id.to_string(),
        message_id: "m-1".to_string(),
    })
    .await;
}

pub async fn turn_ends(app: &mut App, id: &str, reason: FinishReason) {
    app.handle_event(Event::MessageEnd {
        session_id: id.to_string(),
        message_id: "m-1".to_string(),
        reason,
    })
    .await;
}

async fn error(app: &mut App, id: &str, text: &str) {
    app.handle_event(Event::AgentError {
        session_id: id.to_string(),
        error: text.to_string(),
    })
    .await;
}

/// Runs a turn of session `id`, which has to be open, that fails.
pub async fn turn_fails(app: &mut App, id: &str) {
    turn_starts(app, id).await;
    error(app, id, "the model is gone").await;
}

pub fn question(session: &str) -> PendingQuestion {
    PendingQuestion::new(QuestionRequest {
        id: format!("q-{session}"),
        session_id: session.to_string(),
        question: "which one?".to_string(),
        options: vec!["a".to_string()],
        default_index: None,
        expire_at_ms: None,
        secret: false,
    })
}

pub fn permission(session: &str) -> PermissionRequest {
    PermissionRequest {
        id: format!("p-{session}"),
        session_id: session.to_string(),
        permission: "bash".to_string(),
        patterns: vec!["ls".to_string()],
        metadata: serde_json::Value::Null,
        tool_call_id: None,
    }
}

/// Binds open request `number` of `repo`, from `head`, to `session`.
fn bind_in(app: &App, session: &str, repo: &str, number: u64, head: &str) -> SessionRequest {
    let request = SessionRequest {
        session_id: session.to_string(),
        forge: "github".to_string(),
        host: HOST.to_string(),
        repo: repo.to_string(),
        number,
        title: format!("Request {number}"),
        web_url: format!("https://{HOST}/{repo}/pull/{number}"),
        head_branch: head.to_string(),
        state: "open".to_string(),
    };
    app.storage.set_session_request(&request).expect("bind");
    request
}

pub fn bind(app: &App, session: &str, number: u64, head: &str) -> SessionRequest {
    bind_in(app, session, REPO, number, head)
}

/// Sets the target branch of request `number`.
fn target(app: &App, number: u64, base: &str) {
    let changed = app
        .storage
        .set_request_base(HOST, REPO, number, base)
        .expect("base");
    assert!(changed > 0, "request {number} is recorded");
}

/// Turns Auto-fix on for `request`, last polled with `status`.
pub fn watch(app: &App, request: &SessionRequest, status: &str) {
    assert!(
        app.storage
            .set_session_autofix(&request.session_id, true)
            .expect("autofix on")
    );
    app.storage
        .record_autofix_forge_status(request, status)
        .expect("forge status");
}

/// A task of `agent` in `child`, spawned by `parent`.
pub fn task(parent: &str, child: &str, agent: &str, status: TaskStatus) -> TaskEntry {
    TaskEntry {
        id: format!("task-{child}"),
        parent_session_id: parent.to_string(),
        child_session_id: child.to_string(),
        agent_name: agent.to_string(),
        task_prompt: "look around".to_string(),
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

/// A finished run of `agent` in `child`, spawned by `parent`.
pub fn finished(parent: &str, child: &str, agent: &str, status: TaskStatus) -> CompletedTaskRow {
    let now = chrono::Utc::now();
    CompletedTaskRow {
        id: format!("task-{child}"),
        child_session_id: child.to_string(),
        parent_session_id: parent.to_string(),
        agent_name: agent.to_string(),
        task_prompt: "look around".to_string(),
        model: None,
        status,
        background: true,
        detached: false,
        created_at: now,
        completed_at: now,
        report_status: ReportStatus::default(),
        output_file: None,
    }
}

/// Adds a running leader of team `alpha` below session `parent`, with one
/// teammate per `(name, status)`. A `Blocked` teammate has no session yet.
/// Returns the leader's session and those of the teammates.
pub fn add_team(
    app: &mut App,
    parent: &str,
    mates: &[(&str, MemberStatus)],
) -> (String, Vec<Option<String>>) {
    let ws = app.cwd_path.clone();
    let sessions = Arc::clone(&app.session_processor);
    let sessions = &sessions.session_manager;
    let leader = sessions
        .create_child_session(ws.clone(), parent, SessionKind::Subagent)
        .expect("leader")
        .id;
    let mut store = TeamStore::create("alpha", &leader, &ws, true).expect("team");
    let mut ids = Vec::new();
    for (n, (name, status)) in mates.iter().enumerate() {
        let id = (*status != MemberStatus::Blocked).then(|| {
            sessions
                .create_child_session(ws.clone(), &leader, SessionKind::Teammate)
                .expect("teammate")
                .id
        });
        let mut member = TeamMember::new(*name, format!("tm-{:03}", n + 1), "general");
        member.session_id.clone_from(&id);
        member.status = status.clone();
        store.config.members.push(member);
        ids.push(id);
    }
    store.save().expect("save team");
    app.active_tasks
        .push(task(parent, &leader, "team-leader", TaskStatus::Running));
    app.sidebar.teams_dirty = true;
    (leader, ids)
}

/// Gives session `id`, open in the background, a spec run on task 2 of 3, of
/// which the first two form a parallel group when `parallel`.
pub async fn run_spec(app: &mut App, id: &str, root: &Path, parallel: bool) -> PathBuf {
    let specs_root = root.join("specs");
    let dir = specs_root.join("sample");
    std::fs::create_dir_all(&dir).expect("spec dir");
    std::fs::write(
        dir.join("SPEC.md"),
        "---\nstatus: in_progress\n---\n# Sample Spec\n\n## Requirements\n\n\
         FR-001: The system shall always expose the sample behaviour.\n",
    )
    .expect("SPEC.md");
    std::fs::write(
        dir.join("PLAN.md"),
        "# Plan\n\n## Tasks\n\n\
         | ID | Title | Requirement | Effort | Priority | Status | Dependencies |\n\
         |---|---|---|---|---|---|---|\n\
         | T-001 | [P] Build the parser | FR-001 | S | High | pending | - |\n\
         | T-002 | [P] Build the renderer | FR-001 | S | High | pending | - |\n\
         | T-003 | Wire them up | FR-001 | S | High | pending | T-001, T-002 |\n\n\
         ## Milestones\n\n### Foundational\n- T-001\n- T-002\n\n### Polish\n- T-003\n",
    )
    .expect("PLAN.md");
    let options = if parallel {
        codemason_specs::ImplOptions::new().with_parallel()
    } else {
        codemason_specs::ImplOptions::default()
    };
    let runner = codemason_specs::SpecImplRunner::new("sample", specs_root.clone(), options)
        .await
        .expect("runner");
    let run = SpecImplState {
        spec_id: "sample".to_string(),
        specs_root: specs_root.clone(),
        task_ids: ["T-001", "T-002", "T-003"].map(String::from).to_vec(),
        current_rank: if parallel { 1 } else { 2 },
        total: 3,
        runner,
    };
    edit(app, id, |view| {
        view.is_processing = true;
        view.spec_impl_state = Some(run);
    });
    specs_root
}

#[tokio::test]
async fn each_state_of_a_session() {
    let ids = [
        "working", "permits", "asks", "plans", "watched", "unread", "failed", "idle", "team",
    ];
    let (_temp, mut app) = app_with(&ids);
    edit(&mut app, "working", |view| view.is_processing = true);
    edit(&mut app, "permits", |view| {
        view.is_processing = true;
        view.permission_queue.push_back(permission("permits"));
    });
    edit(&mut app, "asks", |view| {
        view.is_processing = true;
        view.questions.push(question("asks"));
    });
    edit(&mut app, "plans", |view| {
        view.plan_approval_pending = Some(PlanApprovalState {
            plan_text: "the plan".to_string(),
            anchor: None,
        });
    });
    let watched = bind(&app, "watched", 1, "feat/one");
    watch(&app, &watched, "{}");
    app.storage
        .set_session_unread("unread", true)
        .expect("unread");
    edit(&mut app, "failed", |_| {});
    turn_fails(&mut app, "failed").await;
    app.active_tasks
        .push(task("team", "sub-1", "explore", TaskStatus::Suspended));
    app.active_tasks
        .push(task("team", "sub-2", "review", TaskStatus::Running));
    app.agents_history
        .push_front(finished("team", "sub-3", "write", TaskStatus::Completed));
    app.agents_history
        .push_front(finished("team", "sub-4", "test", TaskStatus::Failed));
    add_team(
        &mut app,
        "team",
        &[
            ("waiter", MemberStatus::Blocked),
            ("busy", MemberStatus::Working),
        ],
    );

    let map = fresh(&mut app, ALL);
    let works = ids.map(|id| session(&map, id).work);
    assert_eq!(
        works,
        [
            Work::Working,
            Work::NeedsPermission,
            Work::NeedsAnswer,
            Work::NeedsPlan,
            Work::WaitsForAutofix,
            Work::Unread,
            Work::Failed,
            Work::Idle,
            Work::Idle,
        ]
    );
    let team = session(&map, "team");
    let agents = ["explore", "review", "write", "test", "waiter", "busy"];
    assert_eq!(
        agents.map(|name| (agent(team, name).work, agent(team, name).depth)),
        [
            (Work::Paused, 1),
            (Work::Working, 1),
            (Work::Done, 1),
            (Work::Failed, 1),
            (Work::Blocked, 2),
            (Work::Working, 2),
        ]
    );
    assert_eq!(agent(team, "waiter").session_id, None);
    assert_eq!(
        map.counts,
        Counts {
            working: 2,
            needs_you: 3,
            waits_for_autofix: 1,
            open_requests: 1,
            idle: 2,
        },
        "`team` works through its agents; `unread` and `idle` are idle"
    );
}

#[tokio::test]
async fn each_state_of_a_request() {
    let cases = [
        ("paused", RequestStatus::AutofixPaused),
        ("conflict", RequestStatus::Conflict),
        ("failed", RequestStatus::ChecksFailed),
        ("running", RequestStatus::ChecksRunning),
        ("ready", RequestStatus::Ready),
        ("open", RequestStatus::Open),
        ("unwatched", RequestStatus::Open),
        ("gitlab-conflict", RequestStatus::Conflict),
        ("gitlab-running", RequestStatus::ChecksRunning),
        ("gitlab-failed", RequestStatus::ChecksFailed),
        ("recorded-failure", RequestStatus::ChecksFailed),
    ];
    // Each status also has everything that comes later in the order.
    let status = |merge: &str, failed: u32, running: u32, pipeline: &str, ready: bool| {
        serde_json::json!({
            "merge_state": merge,
            "mergeable": true,
            "checks": {"passed": 1, "failed": failed, "running": running},
            "pipeline": if pipeline.is_empty() { None } else { Some(pipeline) },
            "unresolved_threads": null,
            "ready": ready,
        })
        .to_string()
    };
    let (_temp, mut app) = app_with(&cases.map(|(id, _)| id));
    for (number, (id, _)) in (1_u64..).zip(cases) {
        let request = bind(&app, id, number, &format!("feat/{id}"));
        let json = match id {
            "paused" | "conflict" => status("DIRTY", 1, 1, "", true),
            "failed" => status("CLEAN", 1, 1, "", true),
            "running" => status("CLEAN", 0, 1, "", true),
            "ready" | "recorded-failure" => status("CLEAN", 0, 0, "", true),
            "open" => status("CLEAN", 0, 0, "", false),
            "gitlab-conflict" => status("CONFLICT", 0, 0, "failed", true),
            "gitlab-running" => status("mergeable", 0, 0, "running", true),
            "gitlab-failed" => status("mergeable", 0, 0, "failed", true),
            _ => continue,
        };
        watch(&app, &request, &json);
    }
    let failed = RequestProblem {
        conflict: false,
        ci_failed: true,
    };
    app.storage
        .set_request_problems(HOST, REPO, 11, failed)
        .expect("problems");
    app.storage
        .set_autofix_paused("paused", true)
        .expect("pause");

    let map = fresh(&mut app, ALL);
    for (number, (id, expected)) in (1_u64..).zip(cases) {
        let card = request(&map, number);
        assert_eq!((card.owner.as_str(), card.status), (id, expected));
    }
    let first = request(&map, 1);
    assert_eq!(first.title, "Request 1");
    assert_eq!(first.url, "https://github.com/acme/app/pull/1");
}

#[tokio::test]
async fn a_request_says_one_detail() {
    let ids = ["none", "one", "many", "unread", "unwatched", "into"];
    let (_temp, mut app) = app_with(&ids);
    for (number, id) in (1_u64..).zip(ids) {
        let request = bind(&app, id, number, &format!("feat/{id}"));
        match id {
            "none" => watch(&app, &request, r#"{"unresolved_threads":0}"#),
            "one" => watch(&app, &request, r#"{"unresolved_threads":1}"#),
            "many" | "into" => watch(&app, &request, r#"{"unresolved_threads":4}"#),
            "unread" => watch(&app, &request, "{}"),
            _ => {}
        }
    }
    target(&app, 6, "release/2");
    let map = fresh(&mut app, ALL);
    assert_eq!(
        [1, 2, 3, 4, 5, 6].map(|n| request(&map, n).detail.as_str()),
        [
            "no threads open",
            "1 thread open",
            "4 threads open",
            "Auto-fix on",
            "",
            "into release/2",
        ]
    );
}

#[tokio::test]
async fn a_request_waits_for_the_one_it_targets() {
    let (_temp, mut app) = app_with(&["base", "top"]);
    bind(&app, "base", 1, "feat/base");
    bind(&app, "top", 2, "feat/top");
    target(&app, 1, "main");
    target(&app, 2, "feat/base");
    let map = fresh(&mut app, ALL);
    assert_eq!(request(&map, 2).waits_for, [key(1)]);
    assert_eq!(request(&map, 2).detail, "", "the line says it");
    assert_eq!(request(&map, 1).waits_for, Vec::<RequestKey>::new());
}

#[tokio::test]
async fn a_target_that_is_the_default_branch_never_waits() {
    // Request 1 comes from a fork whose branch is called like the default.
    for default in [None, Some("main"), Some("trunk")] {
        let (_temp, mut app) = app_with(&["fork", "own"]);
        let branch = default.unwrap_or("main");
        bind(&app, "fork", 1, branch);
        bind(&app, "own", 2, "feat/own");
        target(&app, 2, branch);
        let project = app.storage.ensure_project("/work/app").expect("project");
        let remote = ProjectRemoteRow {
            kind: "github".to_string(),
            host: HOST.to_string(),
            path: REPO.to_string(),
            url: format!("https://{HOST}/{REPO}.git"),
            remote_name: "origin".to_string(),
            default_branch: default.map(String::from),
        };
        app.storage
            .set_project_remote(&project.id, Some(&remote))
            .expect("remote");
        let map = fresh(&mut app, ALL);
        let own = request(&map, 2);
        assert_eq!(own.waits_for, Vec::<RequestKey>::new(), "{default:?}");
        assert_eq!(own.detail, "", "{default:?}");
        assert_eq!(
            map.projects[0].remote.as_deref(),
            Some("github.com/acme/app")
        );
    }
}

#[tokio::test]
async fn other_repositories_do_not_count() {
    let (_temp, mut app) = app_with(&["other", "own"]);
    bind_in(&app, "other", "acme/other", 1, "feat/base");
    bind(&app, "own", 2, "feat/own");
    target(&app, 2, "feat/base");
    let map = fresh(&mut app, ALL);
    assert_eq!(request(&map, 2).waits_for, Vec::<RequestKey>::new());
    assert_eq!(request(&map, 2).detail, "into feat/base");
}

#[tokio::test]
async fn requests_that_target_each_other_end() {
    let (_temp, mut app) = app_with(&["a", "b"]);
    bind(&app, "a", 1, "feat/a");
    bind(&app, "b", 2, "feat/b");
    target(&app, 1, "feat/b");
    target(&app, 2, "feat/a");
    let map = fresh(&mut app, ALL);
    assert_eq!(request(&map, 1).waits_for, [key(2)]);
    assert_eq!(request(&map, 2).waits_for, [key(1)]);
}

#[tokio::test]
async fn a_shared_request_is_there_once() {
    let (_temp, mut app) = app_with(&["a", "b"]);
    bind(&app, "a", 1, "feat/a");
    bind(&app, "b", 1, "feat/a");
    // Auto-fix is paused in the one listed last, not in the owner.
    let last = fresh(&mut app, ALL).projects[0].sessions[1].id.clone();
    app.storage.set_session_autofix(&last, true).expect("on");
    app.storage.set_autofix_paused(&last, true).expect("pause");
    let map = fresh(&mut app, ALL);
    assert_eq!(map.projects[0].sessions[1].id, last);
    assert_eq!(map.projects[0].requests.len(), 1);
    assert_eq!(
        map.projects[0].requests[0].owner,
        map.projects[0].sessions[0].id
    );
    for id in ["a", "b"] {
        assert_eq!(session(&map, id).requests, [key(1)], "a line from {id}");
    }
    assert_eq!(map.counts.open_requests, 1);
    let wait = Waiting::Request {
        key: key(1),
        session_id: last,
    };
    assert_eq!(map.waiting, [wait], "once, for the session that is paused");
}

#[tokio::test]
async fn a_closed_request_is_left_out() {
    let (_temp, mut app) = app_with(&["a"]);
    let mut request = bind(&app, "a", 1, "feat/a");
    request.state = "merged".to_string();
    app.storage.set_session_request(&request).expect("merged");
    let map = fresh(&mut app, ALL);
    assert_eq!(map.projects[0].requests, []);
    assert_eq!(map.counts.open_requests, 0);
    assert_eq!(map.counts.idle, 1);
}

#[tokio::test]
async fn a_collapsed_or_filtered_teammate_still_waits() {
    let (_temp, mut app) = app_with(&["s"]);
    let (leader, mates) = add_team(&mut app, "s", &[("rev", MemberStatus::Working)]);
    let mate = mates[0].clone().expect("teammate session");
    edit(&mut app, "s", |view| view.questions.push(question(&mate)));
    app.sidebar.collapsed_leaders.insert(leader);
    app.sidebar.filter = "matches nothing".to_string();

    let map = fresh(&mut app, ALL);
    let listed = build_rows(&app)
        .iter()
        .any(|row| matches!(row, SidebarRow::Teammate { .. }));
    assert!(!listed, "the sidebar itself hides it");
    assert_eq!(agent(session(&map, "s"), "rev").work, Work::NeedsAnswer);
    assert_eq!(map.waiting, [asks(&mate)]);
    assert_eq!(map.counts.needs_you, 1);
    assert_eq!(session(&map, "s").work, Work::Idle);
    let only_waiting = Filters {
        needs_you: true,
        ..NONE
    };
    assert_eq!(shown(&fresh(&mut app, only_waiting)), ["s"]);
}

#[tokio::test]
async fn a_teammate_shows_whom_it_waits_for_and_its_own_agents() {
    let (_temp, mut app) = app_with(&["s"]);
    let mates = [
        ("busy", MemberStatus::Working),
        ("waiter", MemberStatus::Blocked),
    ];
    let (_, ids) = add_team(&mut app, "s", &mates);
    let busy = ids[0].clone().expect("teammate session");
    app.active_tasks
        .push(task(&busy, "sub", "explore", TaskStatus::Running));
    fresh(&mut app, ALL);
    app.sidebar.leaders[0].teammates[1].waiting_for = vec!["busy".to_string()];
    let map = snapshot(&mut app, ALL);
    let s = session(&map, "s");
    assert_eq!(agent(s, "waiter").waits_for, ["busy"]);
    let rows: Vec<(&str, usize)> = s
        .agents
        .iter()
        .map(|a| (a.name.as_str(), a.depth))
        .collect();
    assert_eq!(rows[1..], [("busy", 2), ("explore", 3), ("waiter", 2)]);
    let mut keys: Vec<&str> = s.agents.iter().map(|a| a.key.as_str()).collect();
    keys.sort_unstable();
    keys.dedup();
    assert_eq!(
        keys.len(),
        s.agents.len(),
        "each agent has a key of its own"
    );
}

#[tokio::test]
async fn a_session_and_its_agent_that_both_ask_are_two() {
    let (_temp, mut app) = app_with(&["s"]);
    app.active_tasks
        .push(task("s", "sub", "explore", TaskStatus::Running));
    edit(&mut app, "s", |view| {
        view.questions.push(question("s"));
        view.permission_queue.push_back(permission("sub"));
    });
    let map = fresh(&mut app, ALL);
    assert_eq!(map.waiting, [asks("s"), asks("sub")]);
    assert_eq!(map.counts.needs_you, 2);
    assert_eq!(
        agent(session(&map, "s"), "explore").work,
        Work::NeedsPermission
    );
}

#[tokio::test]
async fn only_an_active_agent_says_its_prompt() {
    let (_temp, mut app) = app_with(&["s"]);
    let told = |child: &str, status, prompt: &str| TaskEntry {
        task_prompt: prompt.to_string(),
        ..task("s", child, child, status)
    };
    let long = "word ".repeat(400);
    app.active_tasks.extend([
        told(
            "busy",
            TaskStatus::Running,
            "Read the docs.\n\n  Then report.",
        ),
        told("asks", TaskStatus::Running, "Fix the tests."),
        told("paused", TaskStatus::Suspended, "Wait here."),
        told("silent", TaskStatus::Running, " \n"),
        told("long", TaskStatus::Running, &long),
    ]);
    app.agents_history
        .push_front(finished("s", "done", "done", TaskStatus::Completed));
    edit(&mut app, "s", |view| {
        view.permission_queue.push_back(permission("asks"));
    });
    let (leader, _) = add_team(
        &mut app,
        "s",
        &[
            ("mate", MemberStatus::Working),
            ("idler", MemberStatus::Idle),
        ],
    );
    fresh(&mut app, ALL);
    for mate in &mut app.sidebar.leaders[0].teammates {
        mate.task = "Review the change.".to_string();
    }
    let map = snapshot(&mut app, ALL);
    let s = session(&map, "s");
    let prompt = |name: &str| agent(s, name).prompt.as_deref();
    assert_eq!(prompt("busy"), Some("Read the docs. Then report."));
    assert_eq!(prompt("asks"), Some("Fix the tests."));
    assert_eq!(prompt("mate"), Some("Review the change."));
    for name in ["paused", "silent", "done", "idler"] {
        assert_eq!(prompt(name), None, "{name}");
    }
    let cut = prompt("long").expect("a prompt");
    assert!(cut.ends_with("...") && cut.len() < 600, "{cut}");
    let lead = s
        .agents
        .iter()
        .find(|a| a.session_id.as_ref() == Some(&leader));
    let lead = lead.expect("the leader");
    assert_eq!(lead.prompt.as_deref(), Some("look around"));
    // What the menu of its row acts on.
    let rows = session_agents(&app, "s");
    let targets: Vec<_> = rows.iter().filter_map(target_of).collect();
    let on_map: Vec<_> = s.agents.iter().filter_map(|a| a.target.clone()).collect();
    assert_eq!(on_map.len(), s.agents.len());
    assert!(on_map.iter().all(|target| targets.contains(target)));
}

#[tokio::test]
async fn three_finished_agents_at_most() {
    let (_temp, mut app) = app_with(&["s"]);
    // Newest first: f5 .. f1; a running agent was spawned by the oldest.
    for n in 1..=5 {
        let child = format!("f{n}");
        app.agents_history
            .push_front(finished("s", &child, &child, TaskStatus::Completed));
    }
    app.agents_history
        .push_back(finished("f1", "f0", "f0", TaskStatus::Completed));
    app.active_tasks
        .push(task("s", "live", "live", TaskStatus::Running));
    let map = fresh(&mut app, ALL);
    let names: Vec<&str> = session(&map, "s")
        .agents
        .iter()
        .map(|a| a.name.as_str())
        .collect();
    assert_eq!(names, ["live", "f5", "f4", "f3"]);
    let rows = session_agents(&app, "s");
    assert_eq!(rows.len(), 4, "{rows:?}");
}

#[tokio::test]
async fn an_agent_below_one_left_out_moves_up() {
    let (_temp, mut app) = app_with(&["s"]);
    // `old` is the oldest by history order but its own child is the newest.
    app.agents_history
        .push_front(finished("s", "old", "old", TaskStatus::Completed));
    for n in 1..=2 {
        let child = format!("f{n}");
        app.agents_history
            .push_front(finished("s", &child, &child, TaskStatus::Completed));
    }
    app.agents_history
        .push_front(finished("old", "young", "young", TaskStatus::Completed));
    let map = fresh(&mut app, ALL);
    let rows: Vec<(&str, usize)> = session(&map, "s")
        .agents
        .iter()
        .map(|a| (a.name.as_str(), a.depth))
        .collect();
    assert_eq!(rows, [("f2", 1), ("f1", 1), ("young", 1)]);
}

#[tokio::test]
async fn unreadable_requests_are_not_ready() {
    let (_temp, mut app) = app_with(&["s"]);
    let bound = bind(&app, "s", 1, "feat/a");
    watch(&app, &bound, r#"{"ready":true,"unresolved_threads":0}"#);
    let map = fresh(&mut app, ALL);
    assert_eq!(request(&map, 1).status, RequestStatus::Ready);

    app.sidebar.requests_unreadable = true;
    let map = snapshot(&mut app, ALL);
    assert_eq!(request(&map, 1).status, RequestStatus::Unavailable);
    assert_eq!(request(&map, 1).detail, "", "nothing reads as all is well");

    app.sidebar.requests_unreadable = false;
    app.sidebar.autofix_unreadable = true;
    let map = snapshot(&mut app, ALL);
    assert_eq!(request(&map, 1).status, RequestStatus::Unavailable);
}

#[tokio::test]
async fn filters_choose_sessions() {
    let (_temp, mut app) = app_with(&["working", "asks", "watched", "open", "idle"]);
    edit(&mut app, "working", |view| view.is_processing = true);
    edit(&mut app, "asks", |view| {
        view.questions.push(question("asks"))
    });
    let watched = bind(&app, "watched", 1, "feat/a");
    watch(&app, &watched, "{}");
    bind(&app, "open", 2, "feat/b");

    let cases: [(Filters, &[&str]); 7] = [
        (NONE, &[]),
        (
            Filters {
                working: true,
                ..NONE
            },
            &["working"],
        ),
        (
            Filters {
                needs_you: true,
                ..NONE
            },
            &["asks"],
        ),
        (
            Filters {
                waits_for_autofix: true,
                ..NONE
            },
            &["watched"],
        ),
        (
            Filters {
                open_requests: true,
                ..NONE
            },
            &["open", "watched"],
        ),
        (Filters { idle: true, ..NONE }, &["idle"]),
        (Filters::default(), &["asks", "open", "watched", "working"]),
    ];
    for (filters, expected) in cases {
        let map = fresh(&mut app, filters);
        assert_eq!(shown(&map), expected, "{filters:?}");
        assert_eq!(
            map.counts,
            Counts {
                working: 1,
                needs_you: 1,
                waits_for_autofix: 1,
                open_requests: 2,
                idle: 1,
            },
            "the counts ignore {filters:?}"
        );
        assert_eq!(map.waiting, [asks("asks")], "{filters:?}");
    }
    let none = fresh(&mut app, NONE);
    assert_eq!(none.projects, [], "a project without sessions has no box");
}

#[tokio::test]
async fn failed_is_always_shown() {
    let (_temp, mut app) = app_with(&["failed", "idle"]);
    edit(&mut app, "failed", |_| {});
    turn_fails(&mut app, "failed").await;
    let map = fresh(&mut app, NONE);
    assert_eq!(shown(&map), ["failed"]);
    assert_eq!(map.counts.idle, 1, "a failed session is not idle");
}

#[tokio::test]
async fn a_failed_turn_in_the_focused_session_stays_failed_until_the_next() {
    let (_temp, mut app) = app_with(&["s"]);
    app.session.session_id = Some("s".to_string());
    turn_fails(&mut app, "s").await;
    let map = fresh(&mut app, NONE);
    assert_eq!(shown(&map), ["s"], "it is always shown");
    assert_eq!(session(&map, "s").work, Work::Failed);
    // Some failures are followed by the end of the message.
    turn_ends(&mut app, "s", FinishReason::Stop).await;
    assert_eq!(session(&fresh(&mut app, ALL), "s").work, Work::Failed);

    turn_starts(&mut app, "s").await;
    assert_eq!(session(&fresh(&mut app, ALL), "s").work, Work::Working);
    turn_ends(&mut app, "s", FinishReason::Stop).await;
    assert_eq!(session(&fresh(&mut app, ALL), "s").work, Work::Idle);
}

#[tokio::test]
async fn a_background_failure_stays_failed_when_opened() {
    let (_temp, mut app) = app_with(&["s"]);
    edit(&mut app, "s", |_| {});
    turn_fails(&mut app, "s").await;
    app.switch_to_session("s").expect("open it");
    assert_eq!(app.session.session_id.as_deref(), Some("s"));
    let map = fresh(&mut app, NONE);
    assert_eq!(shown(&map), ["s"]);
    assert_eq!(session(&map, "s").work, Work::Failed);
}

#[tokio::test]
async fn a_dispatched_prompt_ends_the_failure_before_the_turn_reports() {
    // A turn is on its way before its `MessageStart`: for `!command`, for as
    // long as the command runs.
    for queued in [false, true] {
        let (_temp, mut app) = app_with(&["s"]);
        app.session.session_id = Some("s".to_string());
        turn_starts(&mut app, "s").await;
        if queued {
            app.session.input_queue.push_back(QueuedInput {
                text: "go on".to_string(),
                image_paths: Vec::new(),
                origin: Default::default(),
            });
        }
        error(&mut app, "s", "the model is gone").await;
        if !queued {
            assert_eq!(session(&fresh(&mut app, ALL), "s").work, Work::Failed);
            app.configured_provider = Some(ConfiguredProvider {
                id: "test".to_string(),
                name: "test".to_string(),
                source: ProviderSource::Database,
            });
            app.session.selected_model = Some("test/model".to_string());
            app.session.input = "go on".to_string();
            app.session.input_cursor = 5;
            app.handle_key_event(KeyEvent::new(KeyCode::Enter, KeyModifiers::NONE))
                .await;
        }
        assert_eq!(app.session.last_prompt, "go on", "queued: {queued}");
        let map = fresh(&mut app, ALL);
        assert_ne!(session(&map, "s").work, Work::Failed, "queued: {queued}");
    }
}

#[tokio::test]
async fn a_session_that_was_reset_is_not_failed() {
    let (_temp, mut app) = app_with(&["s"]);
    edit(&mut app, "s", |_| {});
    turn_fails(&mut app, "s").await;
    app.open_row_action(RowAction::ResetSession {
        session_id: "s".to_string(),
        title: "s".to_string(),
        messages: 1,
    });
    app.row_action_confirm_accept();
    let map = fresh(&mut app, ALL);
    assert_eq!(session(&map, "s").work, Work::Idle, "its turns are gone");
}

#[tokio::test]
async fn a_turn_the_user_stopped_is_not_failed() {
    let (_temp, mut app) = app_with(&["s"]);
    app.session.session_id = Some("s".to_string());
    turn_starts(&mut app, "s").await;
    app.session.cancel_flag = Some(Arc::new(AtomicBool::new(true)));
    // What was cut off can still report an error before the end.
    error(&mut app, "s", "connection closed").await;
    turn_ends(&mut app, "s", FinishReason::Cancelled).await;
    assert_eq!(session(&fresh(&mut app, ALL), "s").work, Work::Idle);
}

#[tokio::test]
async fn a_report_that_ends_no_turn_is_not_a_failure() {
    // `/update` reports with the same event, also when all is well.
    let (_temp, mut app) = app_with(&["focused", "parked"]);
    app.session.session_id = Some("focused".to_string());
    edit(&mut app, "parked", |_| {});
    for id in ["focused", "parked"] {
        error(&mut app, id, "[ok] codemason is up to date").await;
        assert_eq!(session(&fresh(&mut app, ALL), id).work, Work::Idle, "{id}");
    }
}

#[tokio::test]
async fn archived_sessions_are_left_out() {
    let (_temp, mut app) = app_with(&["kept", "gone"]);
    app.storage.archive_session("gone").expect("archive");
    let map = fresh(&mut app, ALL);
    assert_eq!(shown(&map), ["kept"]);
    assert_eq!(map.counts.idle, 1);
}

#[tokio::test]
async fn a_session_without_a_project_is_under_no_project() {
    let (_temp, mut app) = app_with(&["kept", "lost"]);
    app.storage
        .create_session("lost-too", "/work/elsewhere")
        .expect("session");
    fresh(&mut app, ALL);
    // The records of both projects are gone.
    for group in &mut app.sidebar.groups {
        group.orphan = true;
    }
    let map = snapshot(&mut app, ALL);
    let names: Vec<&str> = map.projects.iter().map(|p| p.name.as_str()).collect();
    assert_eq!(names, [NO_PROJECT], "one box for all of them");
    assert_eq!(NO_PROJECT, "No project");
    assert_eq!(shown(&map), ["kept", "lost", "lost-too"]);
}

#[tokio::test]
async fn a_project_the_sidebar_would_hide_is_there_with_a_session() {
    // The sidebar hides a folder that only holds another project, and one
    // that is gone from disk. Both do so only without a session.
    let (temp, mut app) = app_with(&[]);
    let parent = temp.path().join("parent");
    std::fs::create_dir_all(parent.join("inner")).expect("folders");
    let folder = |path: &Path| path.display().to_string();
    app.storage
        .ensure_project(&folder(&parent.join("inner")))
        .expect("inner project");
    let hidden = app
        .storage
        .ensure_project(&folder(&parent))
        .expect("parent project");
    fresh(&mut app, ALL);
    assert!(app.sidebar.hidden.contains(&hidden.id), "without a session");

    app.storage
        .create_session("asks", &folder(&parent))
        .expect("session");
    app.storage
        .create_session("works", &folder(&temp.path().join("gone")))
        .expect("session");
    edit(&mut app, "asks", |view| {
        view.questions.push(question("asks"))
    });
    edit(&mut app, "works", |view| view.is_processing = true);
    let map = fresh(&mut app, ALL);
    assert_eq!(shown(&map), ["asks", "works"]);
    assert_eq!(map.waiting, [asks("asks")]);
    assert_eq!((map.counts.needs_you, map.counts.working), (1, 1));
}

#[tokio::test]
async fn a_watched_idle_session_waits_for_autofix() {
    let (_temp, mut app) = app_with(&["idle", "unread"]);
    for (number, id) in [(1, "idle"), (2, "unread")] {
        let bound = bind(&app, id, number, &format!("feat/{id}"));
        watch(&app, &bound, "{}");
    }
    app.storage
        .set_session_unread("unread", true)
        .expect("unread");
    let map = fresh(&mut app, ALL);
    for id in ["idle", "unread"] {
        assert_eq!(session(&map, id).work, Work::WaitsForAutofix, "{id}");
    }
    assert_eq!(map.counts.waits_for_autofix, 2);
    assert_eq!(map.counts.needs_you, 0, "it does not need the person");
}

#[tokio::test]
async fn a_watched_session_that_works_is_working() {
    let (_temp, mut app) = app_with(&["works", "asks"]);
    for (number, id) in [(1, "works"), (2, "asks")] {
        let bound = bind(&app, id, number, &format!("feat/{id}"));
        watch(&app, &bound, "{}");
    }
    edit(&mut app, "works", |view| view.is_processing = true);
    edit(&mut app, "asks", |view| {
        view.questions.push(question("asks"))
    });
    let map = fresh(&mut app, ALL);
    assert_eq!(session(&map, "works").work, Work::Working);
    assert_eq!(session(&map, "asks").work, Work::NeedsAnswer);
    assert_eq!(map.counts.waits_for_autofix, 0);
}

#[tokio::test]
async fn a_paused_watch_is_not_waiting_for_autofix() {
    let (_temp, mut app) = app_with(&["s"]);
    let bound = bind(&app, "s", 1, "feat/a");
    watch(&app, &bound, "{}");
    app.storage.set_autofix_paused("s", true).expect("pause");
    let map = fresh(&mut app, ALL);
    assert_eq!(session(&map, "s").work, Work::Idle);
    assert_eq!(map.counts.waits_for_autofix, 0);
    let wait = Waiting::Request {
        key: key(1),
        session_id: "s".to_string(),
    };
    assert_eq!(map.waiting, [wait]);
}

#[tokio::test]
async fn a_pause_in_one_session_leaves_the_other_waiting_for_autofix() {
    // Either may be the one listed first.
    for (watching, paused) in [("a", "b"), ("b", "a")] {
        let (_temp, mut app) = app_with(&["a", "b", "unbound"]);
        for id in ["a", "b"] {
            let bound = bind(&app, id, 1, "feat/one");
            watch(&app, &bound, "{}");
        }
        // It lists the request too, but Auto-fix is off in it.
        bind(&app, "unbound", 1, "feat/one");
        app.storage.set_autofix_paused(paused, true).expect("pause");
        let map = fresh(&mut app, ALL);
        let works = [watching, paused, "unbound"].map(|id| session(&map, id).work);
        assert_eq!(
            works,
            [Work::WaitsForAutofix, Work::Idle, Work::Idle],
            "{watching} watches, {paused} is paused"
        );
        assert_eq!(map.counts.waits_for_autofix, 1);
        assert_eq!(request(&map, 1).status, RequestStatus::AutofixPaused);
        let wait = Waiting::Request {
            key: key(1),
            session_id: paused.to_string(),
        };
        assert_eq!(map.waiting, [wait], "once, for {paused}");
    }
}

#[tokio::test]
async fn a_paused_request_waits_for_the_session_paused_on_it() {
    // The other session lists request 1 as well, but is paused on request 2.
    for (paused, other) in [("a", "b"), ("b", "a")] {
        let (_temp, mut app) = app_with(&["a", "b"]);
        bind(&app, other, 1, "feat/one");
        for (id, number) in [(paused, 1), (other, 2)] {
            let bound = bind(&app, id, number, &format!("feat/{number}"));
            watch(&app, &bound, "{}");
            app.storage.set_autofix_paused(id, true).expect("pause");
        }
        let map = fresh(&mut app, ALL);
        assert_eq!(session(&map, other).requests.len(), 2);
        let mut waits: Vec<(u64, &str)> = map
            .waiting
            .iter()
            .map(|wait| match wait {
                Waiting::Request { key, session_id } => (key.2, session_id.as_str()),
                other => panic!("only requests wait: {other:?}"),
            })
            .collect();
        waits.sort_unstable();
        assert_eq!(waits, [(1, paused), (2, other)]);
    }
}

#[tokio::test]
async fn a_loop_shows_its_goal_and_budgets() {
    let (_temp, mut app) = app_with(&["s"]);
    edit(&mut app, "s", |view| view.is_processing = true);
    let mut spec = LoopSpec::new("coder", "all tests pass");
    spec.verify_cmd = Some("cargo test".to_string());
    spec.cost_limit = Some(1_000);
    app.session_processor.start_loop("s", spec).await;
    let default_steps = app.session_processor.active_loop_specs.read().await["s"]
        .max_steps
        .expect("the default step budget applies");
    app.session_processor
        .active_loops
        .write()
        .await
        .get_mut("s")
        .expect("tracker")
        .record_tokens(200, 50);

    let map = fresh(&mut app, ALL);
    let run = session(&map, "s").loop_run.clone().expect("loop card");
    assert_eq!(run.spec.goal, "all tests pass");
    assert_eq!(run.spec.verify_cmd.as_deref(), Some("cargo test"));
    assert_eq!(run.spec.max_steps, Some(default_steps));
    assert_eq!(
        (run.steps, run.tokens, run.end.clone()),
        (0, Some(250), None)
    );
    assert_eq!(run.progress(), Some(0.25), "tokens are nearest their limit");
    let far = codemason_app_core::session_map::MapLoop {
        steps: default_steps * 2,
        ..run
    };
    assert_eq!(far.progress(), Some(1.0), "never past the end of the bar");
}

#[test]
fn a_loop_without_limits_has_no_progress() {
    let run = codemason_app_core::session_map::MapLoop {
        spec: Arc::new(LoopSpec::new("coder", "goal")),
        steps: 12,
        tokens: Some(900),
        end: None,
        paused: None,
        last_check: None,
    };
    assert_eq!(run.progress(), None);
}

#[tokio::test]
async fn a_taken_lock_keeps_the_last_loop() {
    let (_temp, mut app) = app_with(&["s"]);
    app.session_processor
        .start_loop("s", LoopSpec::new("coder", "goal"))
        .await;
    let before = session(&fresh(&mut app, ALL), "s").loop_run.clone();
    assert!(before.is_some());
    let processor = Arc::clone(&app.session_processor);

    let taken = processor.active_loops.write().await;
    assert_eq!(session(&snapshot(&mut app, ALL), "s").loop_run, before);
    drop(taken);
    let taken = processor.active_loop_specs.write().await;
    assert_eq!(session(&snapshot(&mut app, ALL), "s").loop_run, before);
    drop(taken);

    processor.active_loops.write().await.clear();
    assert_eq!(session(&snapshot(&mut app, ALL), "s").loop_run, None);
}

#[tokio::test]
async fn a_loop_that_asks_needs_you() {
    let (_temp, mut app) = app_with(&["s"]);
    app.session_processor
        .start_loop("s", LoopSpec::new("coder", "goal"))
        .await;
    edit(&mut app, "s", |view| {
        view.is_processing = true;
        view.permission_queue.push_back(permission("s"));
    });
    let map = fresh(&mut app, ALL);
    assert_eq!(session(&map, "s").work, Work::NeedsPermission);
    assert!(session(&map, "s").loop_run.is_some(), "it keeps its card");
    assert_eq!(map.waiting, [asks("s")]);
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_spec_run_shows_each_task() {
    use SpecTaskState::{Current, Done, Pending};
    for (parallel, expected) in [
        (false, [Done, Current, Pending]),
        (true, [Current, Current, Pending]),
    ] {
        let (temp, mut app) = app_with(&["s"]);
        let specs_root = run_spec(&mut app, "s", temp.path(), parallel).await;
        // What the card shows is in memory: the files are not read again.
        std::fs::remove_dir_all(&specs_root).expect("remove the spec");
        let map = fresh(&mut app, ALL);
        let run = session(&map, "s").spec_run.as_ref().expect("run card");
        assert_eq!(run.spec_id, "sample");
        assert_eq!(run.specs_root, specs_root);
        assert_eq!(run.state, SpecRunState::Running);
        let states: Vec<_> = run.tasks.iter().map(|t| t.state).collect();
        assert_eq!(states, expected, "parallel: {parallel}");
        assert_eq!(run.tasks[2].id, "T-003");
        assert_eq!(run.tasks[2].title, "Wire them up");
        assert_eq!(map.waiting, []);
    }
}

/// Asserts that the spec run of `s` is paused and waits, once.
fn assert_spec_waits(app: &mut App, case: &str) {
    let map = fresh(app, ALL);
    let run = session(&map, "s").spec_run.as_ref().expect("run card");
    assert_eq!(run.state, SpecRunState::Paused, "{case}");
    let wait = Waiting::SpecRun {
        session_id: "s".to_string(),
    };
    assert_eq!(map.waiting, [wait], "{case}");
    assert_eq!(map.counts.needs_you, 1, "{case}");
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_halted_spec_run_waits() {
    let (temp, mut app) = app_with(&["s"]);
    run_spec(&mut app, "s", temp.path(), false).await;
    turn_ends(&mut app, "s", FinishReason::Cancelled).await;
    assert_spec_waits(&mut app, "halted");
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_spec_run_that_failed_in_the_background_waits_when_opened() {
    let (temp, mut app) = app_with(&["s"]);
    run_spec(&mut app, "s", temp.path(), false).await;
    error(&mut app, "s", "the model is gone").await;
    assert_spec_waits(&mut app, "in the background");
    app.switch_to_session("s").expect("open it");
    assert_eq!(app.session.session_id.as_deref(), Some("s"));
    assert_spec_waits(&mut app, "opened");
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_spec_run_that_failed_in_the_focused_session_waits() {
    let (temp, mut app) = app_with(&["s"]);
    run_spec(&mut app, "s", temp.path(), false).await;
    app.switch_to_session("s").expect("open it");
    let map = fresh(&mut app, ALL);
    let run = session(&map, "s").spec_run.as_ref().expect("run card");
    assert_eq!(run.state, SpecRunState::Running);

    error(&mut app, "s", "the model is gone").await;
    assert_spec_waits(&mut app, "focused");
    // The next turn takes the run up again.
    turn_starts(&mut app, "s").await;
    let map = fresh(&mut app, ALL);
    let run = session(&map, "s").spec_run.as_ref().expect("run card");
    assert_eq!(run.state, SpecRunState::Running);
    assert_eq!(map.waiting, []);
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_spec_run_with_a_question_waits_once() {
    let (temp, mut app) = app_with(&["s"]);
    run_spec(&mut app, "s", temp.path(), false).await;
    edit(&mut app, "s", |view| {
        view.agent_halted = true;
        view.questions.push(question("s"));
    });
    let map = fresh(&mut app, ALL);
    assert_eq!(map.waiting, [asks("s")]);
    assert_eq!(map.counts.needs_you, 1);
}

#[tokio::test]
async fn the_longest_wait_is_first() {
    let (_temp, mut app) = app_with(&["a", "b", "c"]);
    fresh(&mut app, ALL);
    let order: Vec<String> = app.sidebar.groups[0]
        .sessions
        .iter()
        .map(|s| s.id.clone())
        .collect();
    let (first, second, third) = (&order[0], &order[1], &order[2]);
    for id in &order {
        edit(&mut app, id, |_| {});
    }
    let ask = |app: &mut App, id: &str| {
        edit(app, id, |view| view.questions.push(question(id)));
    };
    // The last one listed asks first, while no map is open.
    ask(&mut app, third);
    let processor = Arc::clone(&app.session_processor);
    app.jobs_last_poll = std::time::Instant::now()
        .checked_sub(Duration::from_secs(5))
        .expect("the machine has been up for 5 seconds");
    app.housekeeping(&processor).await;
    let since = app.work_since(third).expect("the clock runs without a map");
    std::thread::sleep(Duration::from_millis(5));
    ask(&mut app, first);
    ask(&mut app, second);

    let map = fresh(&mut app, ALL);
    assert_eq!(
        map.waiting,
        [asks(third), asks(first), asks(second)],
        "the longest wait, then display order"
    );
    assert_eq!(
        session(&map, third).since,
        Some(since),
        "it did not restart"
    );

    // Another state starts the clock again.
    edit(&mut app, third, |view| {
        view.questions.clear();
        view.is_processing = true;
    });
    let map = snapshot(&mut app, ALL);
    assert!(session(&map, third).since > Some(since));
}

#[tokio::test]
async fn a_fork_of_a_deleted_session_has_no_source() {
    let (_temp, mut app) = app_with(&["source", "deleted"]);
    app.storage
        .fork_session("source", "fork", "a fork")
        .expect("fork");
    app.storage
        .fork_session("deleted", "stray", "a stray")
        .expect("fork");
    app.storage.archive_session("deleted").expect("archive");
    let map = fresh(&mut app, ALL);
    let source = |id: &str| session(&map, id).forked_from.clone();
    assert_eq!(source("fork").as_deref(), Some("source"));
    assert_eq!(source("stray"), None, "no line to nothing");
}

#[tokio::test]
async fn an_autofix_poll_is_on_the_map() {
    let (_temp, mut app) = app_with(&["s"]);
    let bound = bind(&app, "s", 1, "feat/a");
    watch(&app, &bound, "{}");
    support::read_autofix_panel(&mut app);
    let map = fresh(&mut app, ALL);
    assert_eq!(request(&map, 1).status, RequestStatus::Open);
    support::read_autofix_panel(&mut app);
    assert!(!app.sidebar.dirty, "nothing new, nothing to read");

    // A quiet poll: it stores what it read and publishes no event.
    app.storage
        .record_autofix_forge_status(&bound, r#"{"ready":true}"#)
        .expect("forge status");
    let now = chrono::Utc::now().to_rfc3339();
    let beat = codemason_agent::autofix::WatcherHeartbeat {
        pid: std::process::id(),
        started_at: now.clone(),
        last_tick_at: now,
        poll_secs: 60,
        max_attempts: 3,
        watched: 1,
        triggered: 0,
        problems: Vec::new(),
    };
    app.storage
        .set_setting(
            codemason_agent::autofix::HEARTBEAT_KEY,
            &serde_json::to_string(&beat).expect("json"),
        )
        .expect("heartbeat");
    support::read_autofix_panel(&mut app);
    let map = snapshot(&mut app, ALL);
    assert_eq!(request(&map, 1).status, RequestStatus::Ready);
}

//! Cancelling a team tool mid-write leaves the team consistent (issue #70).
//!
//! The tool watchdog cancels a tool by dropping its future at an `.await`.
//! Each team tool that writes runs its whole post-decision sequence (roster
//! update, mailbox notification, id bookkeeping) as one job spawned before any
//! await, so a cancel can lose the tool's output but never half of its writes.
//!
//! Every test here:
//!
//! 1. holds the advisory lock of a file that the tool writes *part-way through*
//!    its sequence, so the write job parks there;
//! 2. cancels the call while the job is parked (a short `timeout`), which must
//!    fire: a tool that still wrote synchronously would block the async worker
//!    on the lock until it is released, and the call would return instead;
//! 3. releases the lock and waits for the end state, then asserts the roster,
//!    the mailboxes and the task list all reflect the *whole* sequence. A tool
//!    whose sequence had an await between two writes would stop at the cancel
//!    and never reach that state.
//!
//! The lock is released by a helper thread after [`RELEASE_AFTER`] even if
//! the test thread is blocked, so a regression fails rather than deadlocks.
//! Every fixture lives in its own `crate::test_temp_dir()`.

use std::fs::{File, OpenOptions};
use std::path::{Path, PathBuf};
use std::time::{Duration, Instant};

use codemason_agent::event::{Event, EventBus};
use codemason_agent::team::{
    Mailbox, MailboxMessage, MemberStatus, MessageType, PlanStatus, Task, TaskStatus, TaskStore,
    TeamMember, TeamStore,
};
use codemason_agent::tool::team_approve_plan::TeamApprovePlanTool;
use codemason_agent::tool::team_assign_task::TeamAssignTaskTool;
use codemason_agent::tool::team_broadcast::TeamBroadcastTool;
use codemason_agent::tool::team_cleanup::TeamCleanupTool;
use codemason_agent::tool::team_message::TeamMessageTool;
use codemason_agent::tool::team_shutdown_ack::TeamShutdownAckTool;
use codemason_agent::tool::team_shutdown_teammate::TeamShutdownTeammateTool;
use codemason_agent::tool::team_submit_plan::TeamSubmitPlanTool;
use codemason_agent::tool::team_task_claim::TeamTaskClaimTool;
use codemason_agent::tool::{TeamContext, Tool, ToolContext};
use fs2::FileExt;
use serde_json::{Value, json};

const TEAM: &str = "alpha";
const TM1: &str = "tm-001";
const TM2: &str = "tm-002";

/// How long the call may run before it is cancelled.
const CANCEL_AFTER: Duration = Duration::from_millis(300);
/// When the helper thread releases the held lock.
const RELEASE_AFTER: Duration = Duration::from_secs(2);
/// How long the detached write job may take to reach its end state.
const SETTLE_WITHIN: Duration = Duration::from_secs(20);

/// A workspace with team `alpha` and two working members, `tm-001` and
/// `tm-002`. `edit` adjusts the members before the roster is saved.
fn team_with_members(
    edit: impl FnOnce(&mut [TeamMember]),
) -> (tempfile::TempDir, PathBuf, PathBuf) {
    let tmp = crate::test_temp_dir().expect("tempdir");
    let workspace = tmp.path().to_path_buf();
    std::fs::create_dir_all(workspace.join(".codemason")).expect("create .codemason");
    let mut store = TeamStore::create(TEAM, "lead", &workspace, true).expect("create team");
    let mut members = vec![
        TeamMember::new("one", TM1, "general"),
        TeamMember::new("two", TM2, "general"),
    ];
    for m in &mut members {
        m.status = MemberStatus::Working;
    }
    edit(&mut members);
    store.config.members = members;
    store.save().expect("save team config");
    let dir = store.dir.clone();
    (tmp, workspace, dir)
}

/// A `ToolContext` in team `alpha`, as the lead or as teammate `agent_id`.
fn ctx(workspace: &Path, agent_id: &str, bus: std::sync::Arc<EventBus>) -> ToolContext {
    ToolContext {
        session_id: format!("{agent_id}-session"),
        working_dir: workspace.to_path_buf(),
        event_bus: bus,
        storage: None,
        agent_manager: None,
        active_model: None,
        provider_registry: None,
        team_context: Some(std::sync::Arc::new(TeamContext {
            team_name: TEAM.to_string(),
            agent_id: agent_id.to_string(),
            is_lead: agent_id == "lead",
        })),
        team_manager: None,
        code_index: None,
        spec_manager: None,
        active_spec_id: None,
        config: None,
        bg_service: None,
        cached_team_dir: std::sync::Arc::new(std::sync::Mutex::new(None)),
        agent_role: codemason_agent::agent::AgentRole::Standard,
        user_input_pending: None,
        permission_checker: None,
        read_timestamps: std::sync::Arc::new(std::sync::RwLock::new(
            std::collections::HashMap::new(),
        )),
        canonical_cache: std::sync::Arc::new(codemason_tools_core::CanonicalPathCache::new()),
        allowed_roots: Vec::new(),
        tool_registry: ToolContext::default_tool_registry(),
    }
}

fn new_bus() -> std::sync::Arc<EventBus> {
    std::sync::Arc::new(EventBus::new(16))
}

/// Which lock to hold, and how.
enum Hold {
    /// Exclusive lock on an agent's mailbox: parks any push to it.
    Mailbox(&'static str),
    /// Shared lock on the roster: reads pass, roster writes park.
    RosterShared,
}

fn take_lock(team_dir: &Path, hold: &Hold) -> File {
    let path = match hold {
        Hold::Mailbox(agent) => team_dir.join("mailbox").join(format!("{agent}.json.lock")),
        Hold::RosterShared => team_dir.join("config.json.lock"),
    };
    std::fs::create_dir_all(path.parent().expect("lock parent")).expect("create lock dir");
    let file = OpenOptions::new()
        .read(true)
        .write(true)
        .create(true)
        .truncate(false)
        .open(&path)
        .expect("open lock file");
    match hold {
        Hold::Mailbox(_) => file.lock_exclusive().expect("lock mailbox"),
        Hold::RosterShared => file.lock_shared().expect("lock roster"),
    }
    file
}

/// Run `tool` with `input`, cancel it while its write job is parked on the
/// `hold` lock, release the lock, and wait until `settled` holds.
///
/// Panics if the call is not cancelled (the write ran on the async worker) or
/// if the team never reaches the settled state (the sequence was split).
fn cancel_mid_write(
    tool: &dyn Tool,
    input: Value,
    ctx: &ToolContext,
    team_dir: &Path,
    hold: Hold,
    settled: impl Fn() -> bool,
) {
    let rt = tokio::runtime::Builder::new_multi_thread()
        .worker_threads(2)
        .enable_all()
        .build()
        .expect("runtime");
    let lock = take_lock(team_dir, &hold);
    let releaser = std::thread::spawn(move || {
        std::thread::sleep(RELEASE_AFTER);
        drop(lock);
    });

    let outcome =
        rt.block_on(async { tokio::time::timeout(CANCEL_AFTER, tool.execute(input, ctx)).await });
    assert!(
        outcome.is_err(),
        "{}: the call must still be pending while its write job waits on a lock (it returned \
         {:?}), so the write is not running off the async worker",
        tool.name(),
        outcome.map(|r| r.map(|o| o.content))
    );

    releaser.join().expect("release lock");
    let deadline = Instant::now() + SETTLE_WITHIN;
    while !settled() {
        assert!(
            Instant::now() < deadline,
            "{}: the cancelled write sequence never completed; the team was left half-written",
            tool.name()
        );
        rt.block_on(async { tokio::time::sleep(Duration::from_millis(50)).await });
    }
}

fn member(team_dir: &Path, agent_id: &str) -> TeamMember {
    TeamStore::load(team_dir)
        .expect("load roster")
        .config
        .member_by_id(agent_id)
        .expect("member")
        .clone()
}

fn mailbox(team_dir: &Path, agent_id: &str) -> Vec<MailboxMessage> {
    Mailbox::open(team_dir, agent_id)
        .expect("open mailbox")
        .read_all()
        .unwrap_or_default()
}

fn of_type(messages: &[MailboxMessage], kind: MessageType) -> Vec<MailboxMessage> {
    messages
        .iter()
        .filter(|m| m.message_type == kind)
        .cloned()
        .collect()
}

#[test]
fn test_team_write_cancellation_approve_plan() {
    let (_tmp, ws, dir) = team_with_members(|m| {
        m[0].status = MemberStatus::PlanPending;
        m[0].plan_status = PlanStatus::Pending;
        m[0].plan_request_id = Some("plan-req-7".to_string());
    });
    let ctx = ctx(&ws, "lead", new_bus());
    let settled = || {
        !of_type(&mailbox(&dir, TM1), MessageType::PlanApproved).is_empty()
            && member(&dir, TM1).plan_request_id.is_none()
    };
    cancel_mid_write(
        &TeamApprovePlanTool,
        json!({ "team_name": TEAM, "teammate": TM1, "approved": true }),
        &ctx,
        &dir,
        Hold::Mailbox(TM1),
        settled,
    );

    let m = member(&dir, TM1);
    assert_eq!(m.status, MemberStatus::Working);
    assert_eq!(m.plan_status, PlanStatus::Approved);
    let verdicts = of_type(&mailbox(&dir, TM1), MessageType::PlanApproved);
    assert_eq!(verdicts.len(), 1, "exactly one verdict is delivered");
    assert_eq!(verdicts[0].correlation_id.as_deref(), Some("plan-req-7"));
}

#[test]
fn test_team_write_cancellation_submit_plan() {
    let (_tmp, ws, dir) = team_with_members(|_| {});
    let ctx = ctx(&ws, TM1, new_bus());
    let settled = || member(&dir, TM1).plan_request_id.is_some();
    cancel_mid_write(
        &TeamSubmitPlanTool,
        json!({ "team_name": TEAM, "plan": "do the thing" }),
        &ctx,
        &dir,
        Hold::Mailbox("lead"),
        settled,
    );

    let m = member(&dir, TM1);
    assert_eq!(m.status, MemberStatus::PlanPending);
    assert_eq!(m.plan_status, PlanStatus::Pending);
    let requests = of_type(&mailbox(&dir, "lead"), MessageType::PlanRequest);
    assert_eq!(requests.len(), 1, "exactly one plan request is delivered");
    assert_eq!(
        requests[0].correlation_id, m.plan_request_id,
        "the delivered request's id is the one recorded on the roster"
    );
}

#[test]
fn test_team_write_cancellation_shutdown_ack() {
    let (_tmp, ws, dir) = team_with_members(|m| {
        m[0].status = MemberStatus::ShuttingDown;
        m[0].current_task_id = Some("t-1".to_string());
        m[0].shutdown_request_id = Some("sd-1".to_string());
    });
    let ctx = ctx(&ws, TM1, new_bus());
    let settled = || member(&dir, TM1).shutdown_request_id.is_none();
    cancel_mid_write(
        &TeamShutdownAckTool,
        json!({ "team_name": TEAM }),
        &ctx,
        &dir,
        Hold::Mailbox("lead"),
        settled,
    );

    let m = member(&dir, TM1);
    assert_eq!(m.status, MemberStatus::Stopped);
    assert_eq!(m.current_task_id, None);
    let acks = of_type(&mailbox(&dir, "lead"), MessageType::ShutdownAck);
    assert_eq!(acks.len(), 1, "exactly one ack is delivered");
    assert_eq!(acks[0].correlation_id.as_deref(), Some("sd-1"));
}

#[test]
fn test_team_write_cancellation_shutdown_teammate_without_manager() {
    let (_tmp, ws, dir) = team_with_members(|_| {});
    let ctx = ctx(&ws, "lead", new_bus());
    let settled = || member(&dir, TM1).shutdown_request_id.is_some();
    cancel_mid_write(
        &TeamShutdownTeammateTool,
        json!({ "team_name": TEAM, "teammate": TM1 }),
        &ctx,
        &dir,
        Hold::Mailbox(TM1),
        settled,
    );

    let m = member(&dir, TM1);
    assert_eq!(m.status, MemberStatus::ShuttingDown);
    let requests = of_type(&mailbox(&dir, TM1), MessageType::ShutdownRequest);
    assert_eq!(
        requests.len(),
        1,
        "exactly one shutdown request is delivered"
    );
    assert_eq!(
        requests[0].correlation_id, m.shutdown_request_id,
        "the delivered request's id is the one recorded on the roster"
    );
}

#[test]
fn test_team_write_cancellation_message() {
    let (_tmp, ws, dir) = team_with_members(|_| {});
    let ctx = ctx(&ws, "lead", new_bus());
    let settled = || !mailbox(&dir, TM1).is_empty();
    cancel_mid_write(
        &TeamMessageTool,
        json!({ "team_name": TEAM, "to": TM1, "content": "hello" }),
        &ctx,
        &dir,
        Hold::Mailbox(TM1),
        settled,
    );

    let messages = of_type(&mailbox(&dir, TM1), MessageType::Message);
    assert_eq!(messages.len(), 1, "the message is delivered exactly once");
    assert_eq!(messages[0].content, "hello");
}

#[test]
fn test_team_write_cancellation_broadcast() {
    let (_tmp, ws, dir) = team_with_members(|_| {});
    let ctx = ctx(&ws, "lead", new_bus());
    // Hold the first recipient: a delivery loop that awaited each push before
    // starting the next would stop there and never reach `tm-002`.
    let settled = || !mailbox(&dir, TM1).is_empty() && !mailbox(&dir, TM2).is_empty();
    cancel_mid_write(
        &TeamBroadcastTool,
        json!({ "team_name": TEAM, "content": "all hands" }),
        &ctx,
        &dir,
        Hold::Mailbox(TM1),
        settled,
    );

    for agent in [TM1, TM2] {
        let got = of_type(&mailbox(&dir, agent), MessageType::Broadcast);
        assert_eq!(got.len(), 1, "{agent} receives the broadcast exactly once");
    }
}

#[test]
fn test_team_write_cancellation_assign_task() {
    let (_tmp, ws, dir) = team_with_members(|m| m[0].status = MemberStatus::Idle);
    let setup = tokio::runtime::Runtime::new().expect("runtime");
    setup
        .block_on(
            TaskStore::open(&dir)
                .expect("tasks")
                .add_task(Task::new("t-1", "Write it")),
        )
        .expect("add task");
    drop(setup);
    let ctx = ctx(&ws, "lead", new_bus());
    let settled = || !mailbox(&dir, TM1).is_empty();
    cancel_mid_write(
        &TeamAssignTaskTool,
        json!({ "team_name": TEAM, "task_id": "t-1", "to": TM1 }),
        &ctx,
        &dir,
        Hold::Mailbox(TM1),
        settled,
    );

    let list = TaskStore::open(&dir)
        .expect("tasks")
        .read()
        .expect("read tasks");
    let task = list.get("t-1").expect("task");
    assert_eq!(task.status, TaskStatus::InProgress);
    assert_eq!(task.assigned_to.as_deref(), Some(TM1));
    let notes = of_type(&mailbox(&dir, TM1), MessageType::Message);
    assert_eq!(notes.len(), 1, "the assignee is told exactly once");
    assert!(
        notes[0].content.contains("t-1"),
        "got: {}",
        notes[0].content
    );
}

#[test]
fn test_team_write_cancellation_task_claim() {
    let (_tmp, ws, dir) = team_with_members(|_| {});
    let setup = tokio::runtime::Runtime::new().expect("runtime");
    setup
        .block_on(
            TaskStore::open(&dir)
                .expect("tasks")
                .add_task(Task::new("t-1", "Write it")),
        )
        .expect("add task");
    drop(setup);
    let ctx = ctx(&ws, TM1, new_bus());
    let settled = || member(&dir, TM1).current_task_id.is_some();
    cancel_mid_write(
        &TeamTaskClaimTool,
        json!({ "team_name": TEAM, "task_id": "t-1" }),
        &ctx,
        &dir,
        Hold::RosterShared,
        settled,
    );

    let list = TaskStore::open(&dir)
        .expect("tasks")
        .read()
        .expect("read tasks");
    let task = list.get("t-1").expect("task");
    assert_eq!(task.status, TaskStatus::InProgress);
    assert_eq!(task.assigned_to.as_deref(), Some(TM1));
    assert_eq!(member(&dir, TM1).current_task_id.as_deref(), Some("t-1"));
}

#[test]
fn test_team_write_cancellation_cleanup() {
    let (_tmp, ws, dir) = team_with_members(|m| {
        for member in m {
            member.status = MemberStatus::Stopped;
        }
    });
    let bus = new_bus();
    let events = std::sync::Mutex::new(bus.subscribe());
    let ctx = ctx(&ws, "lead", bus);
    let cleaned_up = std::sync::Mutex::new(false);
    let settled = || {
        let mut seen = cleaned_up.lock().expect("flag");
        let mut events = events.lock().expect("events");
        while let Ok(event) = events.try_recv() {
            if matches!(event, Event::TeamCleanedUp { ref team_name, .. } if team_name == TEAM) {
                *seen = true;
            }
        }
        *seen
    };
    cancel_mid_write(
        &TeamCleanupTool,
        json!({ "team_name": TEAM }),
        &ctx,
        &dir,
        Hold::RosterShared,
        settled,
    );

    assert!(!dir.exists(), "the team directory is removed");
}

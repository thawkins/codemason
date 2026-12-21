//! `team_idle` with `gave_up_reason`: how a teammate says it could not finish
//! its task.
//!
//! Idling with a task in progress counts as finished in a swarm, so a teammate
//! that gave up needs a way to say so. The reason cancels the caller's own
//! in-progress task and stays on the task record; everything else about idling
//! is unchanged. These tests drive the real tool against a real manager.

use std::sync::Arc;

use codemason_agent::event::Event;
use codemason_agent::team::{
    HookEntry, HookEvent, Mailbox, MemberStatus, Task, TaskStatus, TaskStore, TeamManager,
    TeamStore,
};
use codemason_agent::tool::team_idle::TeamIdleTool;
use codemason_agent::tool::{TeamContext, Tool, ToolContext, ToolOutput};
use serde_json::{Value, json};

#[path = "manager_support/mod.rs"]
mod manager_support;
use manager_support::team_manager;

const TEAM: &str = "give-up-team";

/// A tool context for `agent_id` in `manager`'s team. The tool resolves the
/// team from the workspace, `<workspace>/.codemason/teams/<name>`.
fn ctx_for(manager: &Arc<TeamManager>, agent_id: &str) -> ToolContext {
    let working_dir = manager
        .team_dir
        .ancestors()
        .nth(3)
        .expect("workspace above the team dir")
        .to_path_buf();
    ToolContext {
        session_id: manager.lead_session_id.clone(),
        working_dir,
        event_bus: Arc::new(codemason_agent::event::EventBus::new(64)),
        storage: None,
        agent_manager: None,
        active_model: None,
        provider_registry: None,
        team_context: Some(Arc::new(TeamContext {
            team_name: manager.team_name.clone(),
            agent_id: agent_id.to_string(),
            is_lead: agent_id == "lead",
        })),
        team_manager: Some(manager.clone()),
        code_index: None,
        bg_service: None,
        spec_manager: None,
        active_spec_id: None,
        config: None,
        read_timestamps: Arc::new(std::sync::RwLock::new(std::collections::HashMap::new())),
        cached_team_dir: Arc::new(std::sync::Mutex::new(None)),
        agent_role: codemason_agent::agent::AgentRole::Standard,
        user_input_pending: None,
        permission_checker: None,
        allowed_roots: vec![manager.team_dir.clone()],
        canonical_cache: Arc::new(codemason_tools_core::CanonicalPathCache::new()),
        tool_registry: ToolContext::default_tool_registry(),
    }
}

/// Put one task per `(id, status, owner)` on disk.
fn seed(manager: &TeamManager, tasks: &[(&str, TaskStatus, Option<&str>)]) {
    TaskStore::open(&manager.team_dir)
        .expect("task store")
        .write_through(|list| {
            for (id, status, owner) in tasks {
                let mut task = Task::new(*id, format!("Title {id}"));
                task.status = *status;
                task.assigned_to = owner.map(str::to_string);
                list.tasks.push(task);
            }
        })
        .expect("seed tasks");
}

fn task(manager: &TeamManager, id: &str) -> Task {
    TaskStore::open(&manager.team_dir)
        .expect("task store")
        .read()
        .expect("read tasks")
        .get(id)
        .expect("task")
        .clone()
}

fn member_status(manager: &TeamManager) -> MemberStatus {
    TeamStore::load(&manager.team_dir)
        .expect("load team")
        .config
        .member_by_id("tm-001")
        .expect("member")
        .status
}

/// `tm-001` calls `team_idle` with `extra` arguments.
async fn idle(manager: &Arc<TeamManager>, extra: Value) -> anyhow::Result<ToolOutput> {
    let mut input = json!({ "team_name": TEAM });
    for (key, value) in extra.as_object().expect("arguments") {
        input[key] = value.clone();
    }
    TeamIdleTool
        .execute(input, &ctx_for(manager, "tm-001"))
        .await
}

#[tokio::test]
async fn test_team_idle_give_up_cancels_own_task_and_keeps_the_reason() {
    let (manager, _tmp, bus) = team_manager(TEAM, "lead-1", true);
    seed(
        &manager,
        &[
            ("s1", TaskStatus::InProgress, Some("tm-001")),
            ("s2", TaskStatus::InProgress, Some("tm-002")),
            ("s3", TaskStatus::Pending, Some("tm-001")),
        ],
    );
    let mut events = bus.subscribe();

    let out = idle(
        &manager,
        json!({ "gave_up_reason": "  the API key is missing  " }),
    )
    .await
    .expect("giving up must not fail");

    let s1 = task(&manager, "s1");
    assert_eq!(s1.status, TaskStatus::Cancelled);
    assert_eq!(
        s1.result.as_deref(),
        Some("Gave up: the API key is missing")
    );
    assert_eq!(s1.assigned_to.as_deref(), Some("tm-001"));
    assert_eq!(member_status(&manager), MemberStatus::Idle);
    assert!(out.content.contains("s1"), "{}", out.content);
    let meta = out.metadata.expect("metadata");
    assert_eq!(meta["status"], "idle");
    assert_eq!(meta["gave_up_task"], "s1");

    // Only the caller's in-progress task moved.
    for (id, status) in [("s2", TaskStatus::InProgress), ("s3", TaskStatus::Pending)] {
        let other = task(&manager, id);
        assert_eq!(other.status, status, "{id}");
        assert_eq!(other.result, None, "{id}");
    }

    // The teammate is not told about its own decision, and nothing reports the
    // task as completed.
    let mail = Mailbox::open(&manager.team_dir, "tm-001")
        .expect("mailbox")
        .read_all()
        .expect("read mailbox");
    assert!(mail.is_empty(), "{mail:?}");
    while let Ok(event) = events.try_recv() {
        assert!(
            !matches!(event, Event::TeamTaskCompleted { .. }),
            "{event:?}"
        );
    }
}

/// Without a reason a teammate mid-task is refused as before, and the refusal
/// names the way out for work that cannot be done.
#[tokio::test]
async fn test_team_idle_give_up_absent_still_refuses_mid_task() {
    let (manager, _tmp, _bus) = team_manager(TEAM, "lead-1", true);
    seed(&manager, &[("s1", TaskStatus::InProgress, Some("tm-001"))]);

    let out = idle(&manager, json!({ "summary": "done" }))
        .await
        .expect("the refusal is a tool result");

    assert_eq!(out.metadata.expect("metadata")["idle_blocked"], true);
    assert!(
        out.content.contains("team_task_complete"),
        "{}",
        out.content
    );
    assert!(out.content.contains("gave_up_reason"), "{}", out.content);
    assert_eq!(task(&manager, "s1").status, TaskStatus::InProgress);
    assert_eq!(member_status(&manager), MemberStatus::Working);
}

#[tokio::test]
async fn test_team_idle_give_up_blank_reason_is_an_error() {
    let (manager, _tmp, _bus) = team_manager(TEAM, "lead-1", true);
    seed(&manager, &[("s1", TaskStatus::InProgress, Some("tm-001"))]);

    for blank in ["", "  \n"] {
        let error = idle(&manager, json!({ "gave_up_reason": blank }))
            .await
            .expect_err("a blank reason explains nothing")
            .to_string();
        assert!(error.contains("gave_up_reason"), "{error}");
    }

    assert_eq!(task(&manager, "s1").status, TaskStatus::InProgress);
    assert_eq!(member_status(&manager), MemberStatus::Working);
}

/// With nothing in progress there is nothing to give up: the teammate idles,
/// the reply says so, and a pending or foreign task is not touched. A blank
/// reason does not block idling either.
#[tokio::test]
async fn test_team_idle_give_up_without_a_task_in_progress_only_idles() {
    for reason in ["cannot do it", ""] {
        let (manager, _tmp, _bus) = team_manager(TEAM, "lead-1", true);
        seed(
            &manager,
            &[
                ("s1", TaskStatus::Completed, Some("tm-001")),
                ("s2", TaskStatus::Pending, Some("tm-001")),
                ("s3", TaskStatus::InProgress, Some("tm-002")),
            ],
        );
        let before = std::fs::read_to_string(manager.team_dir.join("tasks.json")).expect("read");

        let out = idle(&manager, json!({ "gave_up_reason": reason }))
            .await
            .expect("idling must not be blocked");

        assert!(
            out.content.contains("nothing was cancelled"),
            "{}",
            out.content
        );
        assert!(out.content.contains("team_message"), "{}", out.content);
        assert_eq!(member_status(&manager), MemberStatus::Idle);
        let after = std::fs::read_to_string(manager.team_dir.join("tasks.json")).expect("read");
        assert_eq!(before, after, "no task may change");
    }
}

/// The hook decides first: a teammate it sends back to work still has its task.
#[tokio::test]
async fn test_team_idle_give_up_hook_rejection_keeps_the_task() {
    let (manager, tmp, _bus) = team_manager(TEAM, "lead-1", true);
    seed(&manager, &[("s1", TaskStatus::InProgress, Some("tm-001"))]);
    let command = manager_support::write_exit2_gate(tmp.path());
    TeamStore::update(&manager.team_dir, |config| {
        config.settings.hooks.push(HookEntry {
            event: HookEvent::TeammateIdle,
            command,
        });
        Ok(())
    })
    .expect("configure hook");

    let out = idle(&manager, json!({ "gave_up_reason": "too hard" }))
        .await
        .expect("the hook's verdict is a tool result");

    assert_eq!(
        out.metadata.expect("metadata")["hook_rejected"],
        true,
        "{}",
        out.content
    );
    let s1 = task(&manager, "s1");
    assert_eq!(s1.status, TaskStatus::InProgress);
    assert_eq!(s1.result, None);
    assert_eq!(member_status(&manager), MemberStatus::Working);
}

/// Write a `TeammateIdle` hook into `dir` that rejects idling and returns the
/// payload it read on stdin as its feedback.
fn write_echo_gate(dir: &std::path::Path) -> String {
    #[cfg(unix)]
    let script = {
        use std::os::unix::fs::PermissionsExt;
        let script = dir.join("echo.sh");
        std::fs::write(&script, "#!/bin/sh\ncat\nexit 2\n").expect("write script");
        std::fs::set_permissions(&script, std::fs::Permissions::from_mode(0o755)).expect("chmod");
        script
    };
    #[cfg(windows)]
    let script = {
        let script = dir.join("echo.cmd");
        // `sort` copies the one-line payload.
        std::fs::write(&script, "@sort\r\n@exit /b 2\r\n").expect("write script");
        dunce::canonicalize(&script).expect("canonicalize script")
    };
    script.to_str().expect("utf8").replace('\\', "/")
}

/// The hook can tell a give-up from normal idling: the payload carries the
/// reason only while a task is being given up.
#[tokio::test]
async fn test_team_idle_give_up_hook_payload_carries_the_reason() {
    for (status, reason) in [
        (TaskStatus::InProgress, json!("the API key is missing")),
        (TaskStatus::Completed, Value::Null),
    ] {
        let (manager, tmp, _bus) = team_manager(TEAM, "lead-1", true);
        seed(&manager, &[("s1", status, Some("tm-001"))]);
        let command = write_echo_gate(tmp.path());
        TeamStore::update(&manager.team_dir, |config| {
            config.settings.hooks.push(HookEntry {
                event: HookEvent::TeammateIdle,
                command,
            });
            Ok(())
        })
        .expect("configure hook");

        let out = idle(
            &manager,
            json!({ "summary": "s", "gave_up_reason": " the API key is missing " }),
        )
        .await
        .expect("the hook's verdict is a tool result");

        let feedback = out.metadata.expect("metadata")["feedback"].clone();
        let payload: Value =
            serde_json::from_str(feedback.as_str().expect("feedback")).expect("payload");
        assert_eq!(payload["agent_id"], "tm-001");
        assert_eq!(payload["summary"], "s");
        assert_eq!(payload["gave_up_reason"], reason, "{payload}");
    }
}

/// With `auto_claim_tasks` on, giving up frees the teammate for the next task,
/// but never for one that waits on the task it gave up.
#[tokio::test]
async fn test_team_idle_give_up_auto_claims_the_next_independent_task() {
    let (manager, _tmp, _bus) = team_manager(TEAM, "lead-1", true);
    seed(
        &manager,
        &[
            ("s1", TaskStatus::InProgress, Some("tm-001")),
            ("s2", TaskStatus::Pending, None),
            ("s3", TaskStatus::Pending, None),
        ],
    );
    TaskStore::open(&manager.team_dir)
        .expect("task store")
        .update_task("s2", |task| task.depends_on = vec!["s1".to_string()])
        .expect("s2 waits on s1");
    // The auto-claim only serves a member whose agent loop is running.
    let (_running, stop) = tokio::sync::oneshot::channel::<()>();
    let agent_loop = tokio::spawn(async move {
        let _ = stop.await;
    });
    manager.set_agent_loop_handle("tm-001", Some(agent_loop));

    let out = idle(&manager, json!({ "gave_up_reason": "too hard" }))
        .await
        .expect("give up");

    let meta = out.metadata.expect("metadata");
    assert_eq!(meta["gave_up_task"], "s1");
    assert_eq!(meta["auto_claimed_task_id"], "s3", "{}", out.content);
    assert_eq!(task(&manager, "s1").status, TaskStatus::Cancelled);
    assert_eq!(task(&manager, "s2").status, TaskStatus::Pending);
    let s3 = task(&manager, "s3");
    assert_eq!(s3.status, TaskStatus::InProgress);
    assert_eq!(s3.assigned_to.as_deref(), Some("tm-001"));
}

/// A task that was closed, or that another member holds, is not the caller's
/// to give up: the store reports that and does not write.
#[test]
fn test_team_idle_give_up_store_leaves_other_tasks_unchanged() {
    let (manager, _tmp, _bus) = team_manager(TEAM, "lead-1", true);
    seed(
        &manager,
        &[
            ("done", TaskStatus::Completed, Some("tm-001")),
            ("dropped", TaskStatus::Cancelled, Some("tm-001")),
            ("waiting", TaskStatus::Pending, Some("tm-001")),
            ("theirs", TaskStatus::InProgress, Some("tm-002")),
        ],
    );
    let store = TaskStore::open(&manager.team_dir).expect("task store");
    let before = std::fs::read_to_string(store.path()).expect("read");

    for id in ["done", "dropped", "waiting", "theirs", "missing"] {
        let given_up = store.give_up(id, "tm-001", "too hard").expect("give_up");
        assert!(given_up.is_none(), "{id}: {given_up:?}");
        let after = std::fs::read_to_string(store.path()).expect("read");
        assert_eq!(before, after, "{id}");
    }
}

/// A teammate that asks for another task mid-task is told both ways out.
#[tokio::test]
async fn test_team_idle_give_up_is_named_when_a_second_claim_is_refused() {
    let (manager, _tmp, _bus) = team_manager(TEAM, "lead-1", true);
    seed(&manager, &[("s1", TaskStatus::InProgress, Some("tm-001"))]);

    let out = codemason_agent::tool::team_task_claim::TeamTaskClaimTool
        .execute(json!({ "team_name": TEAM }), &ctx_for(&manager, "tm-001"))
        .await
        .expect("the refusal is a tool result");

    assert_eq!(out.metadata.expect("metadata")["already_in_progress"], true);
    assert!(
        out.content.contains("team_task_complete"),
        "{}",
        out.content
    );
    assert!(out.content.contains("gave_up_reason"), "{}", out.content);
}

/// The task is already cancelled when the teammate is announced idle, so a
/// reader that reacts to the idle move never finds it still in progress. The
/// order is seen by making the idle move itself fail.
#[tokio::test]
async fn test_team_idle_give_up_is_written_before_the_idle_move() {
    let (manager, _tmp, bus) = team_manager(TEAM, "lead-1", true);
    seed(&manager, &[("s1", TaskStatus::InProgress, Some("tm-001"))]);
    TeamStore::update(&manager.team_dir, |config| {
        if let Some(member) = config.member_by_id_mut("tm-001") {
            member.status = MemberStatus::Stopped;
        }
        Ok(())
    })
    .expect("stop the member");
    let mut events = bus.subscribe();

    let refused = idle(&manager, json!({ "gave_up_reason": "too hard" })).await;

    assert!(refused.is_err(), "Stopped has no edge to Idle");
    assert!(events.try_recv().is_err(), "no idle move was announced");
    assert_eq!(
        task(&manager, "s1").status,
        TaskStatus::Cancelled,
        "the give-up is recorded before the idle move is attempted"
    );
}

/// The lead's three views name the give-up: `team_wait` (which otherwise only
/// says `idle`), `team_task_list` and `team_status`.
#[tokio::test]
async fn test_team_idle_give_up_reaches_the_lead() {
    let (manager, _tmp, _bus) = team_manager(TEAM, "lead-1", true);
    seed(
        &manager,
        &[
            ("s1", TaskStatus::InProgress, Some("tm-001")),
            // Cancelled by the lead: it knows, so there is nothing to report.
            ("s2", TaskStatus::Cancelled, Some("tm-001")),
        ],
    );
    idle(&manager, json!({ "gave_up_reason": "no network\naccess" }))
        .await
        .expect("give up");
    let lead = ctx_for(&manager, "lead");
    let args = json!({ "team_name": TEAM });

    let wait = codemason_agent::tool::team_wait::TeamWaitTool
        .execute(json!({ "team_name": TEAM, "timeout_secs": 5 }), &lead)
        .await
        .expect("team_wait");
    assert!(
        wait.content.contains("Gave up: no network access"),
        "{}",
        wait.content
    );
    assert!(!wait.content.contains("s2"), "{}", wait.content);
    assert_eq!(
        wait.metadata.expect("metadata")["gave_up_tasks"],
        json!([{ "task_id": "s1", "agent_id": "tm-001", "result": "Gave up: no network\naccess" }])
    );

    let list = codemason_agent::tool::team_task_list::TeamTaskListTool
        .execute(args.clone(), &lead)
        .await
        .expect("team_task_list");
    assert!(
        list.content.contains("Gave up: no network"),
        "{}",
        list.content
    );
    let rows = list.metadata.expect("metadata")["tasks"].clone();
    assert_eq!(rows[0]["status"], "cancelled");
    assert_eq!(rows[0]["result"], "Gave up: no network\naccess");

    let status = codemason_agent::tool::team_status::TeamStatusTool
        .execute(args, &lead)
        .await
        .expect("team_status");
    assert!(status.content.contains("2 cancelled"), "{}", status.content);
    assert_eq!(status.metadata.expect("metadata")["tasks"]["cancelled"], 2);
}

/// The texts a teammate reads name the option and what it is for.
#[test]
fn test_team_idle_give_up_is_named_in_the_model_facing_text() {
    let registry = codemason_agent::tool::create_default_registry();
    let definitions = registry.definitions();
    let tool = |name: &str| {
        definitions
            .iter()
            .find(|d| d.name == name)
            .cloned()
            .expect("registered tool")
    };
    let team_idle = tool("team_idle");
    assert!(team_idle.description.contains("gave_up_reason"));
    assert_eq!(
        team_idle.parameters["properties"]["gave_up_reason"]["type"],
        "string"
    );
    assert_eq!(team_idle.parameters["required"], json!(["team_name"]));
    assert!(
        tool("team_task_cancel")
            .description
            .contains("gave_up_reason")
    );

    let subtask = codemason_agent::team::SwarmSubtask {
        id: "s1".to_string(),
        title: "Title s1".to_string(),
        description: String::new(),
        depends_on: Vec::new(),
        agent_type: None,
        model: None,
    };
    let prompt = codemason_agent::team::build_swarm_task_prompt(&subtask, &[]);
    assert!(prompt.contains("gave_up_reason"), "{prompt}");
    let leader = codemason_agent::team::leader::leader_task_for_swarm("swarm-1", "Harden auth");
    assert!(leader.contains("Gave up:"), "{leader}");
}

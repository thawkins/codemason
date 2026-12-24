//! Regression tests for sub-agent lifecycle bugs found in the agents review.
//!
//! - `drain_completed` must not drain (inject) or reap a `suspended` or
//!   `terminating` background task: both are still live, and reaping one made
//!   a later `resume_task` fail with "not found" and lost the real result.
//! - `kill_task` must refuse a `timed_out` task like any other finished task,
//!   instead of re-marking it `terminating` and force-failing it 10 s later.
//! - `wait_agents` with `task_ids` omitted must wait for RUNNING background
//!   tasks, not only collect the ones that already settled.

use std::path::PathBuf;
use std::sync::Arc;

use codemason_agent::event::EventBus;
use codemason_agent::task::{AgentManager, TaskStatus};
use codemason_agent::tool::wait_agents::WaitAgentsTool;
use codemason_agent::tool::{Tool, ToolContext};
use serde_json::json;

#[path = "task_support/mod.rs"]
mod task_support;
use task_support::{entry_full, manager};

/// A `ToolContext` wired to `mgr`, owned by session `parent`.
fn ctx_for(mgr: &Arc<AgentManager>) -> ToolContext {
    ToolContext {
        session_id: "parent".to_string(),
        working_dir: PathBuf::from("target/temp"),
        event_bus: Arc::new(EventBus::new(16)),
        storage: None,
        agent_manager: Some(Arc::clone(mgr)),
        active_model: None,
        provider_registry: None,
        team_context: None,
        team_manager: None,
        code_index: None,
        bg_service: None,
        spec_manager: None,
        active_spec_id: None,
        config: None,
        allowed_roots: Vec::new(),
        tool_registry: ToolContext::default_tool_registry(),
        cached_team_dir: Arc::new(std::sync::Mutex::new(None)),
        agent_role: codemason_agent::agent::AgentRole::Standard,
        user_input_pending: None,
        permission_checker: None,
        read_timestamps: Arc::new(std::sync::RwLock::new(std::collections::HashMap::new())),
        canonical_cache: Arc::new(codemason_tools_core::CanonicalPathCache::new()),
    }
}

#[test]
fn test_task_status_is_terminal_classification() {
    for status in [
        TaskStatus::Completed,
        TaskStatus::Failed,
        TaskStatus::Cancelled,
        TaskStatus::TimedOut,
    ] {
        assert!(status.is_terminal(), "{status} must be terminal");
    }
    for status in [
        TaskStatus::Running,
        TaskStatus::Suspended,
        TaskStatus::Terminating,
    ] {
        assert!(!status.is_terminal(), "{status} must be live");
    }
}

#[tokio::test]
async fn test_drain_completed_keeps_suspended_task_resumable() {
    let mgr = manager(4);
    mgr.insert_task_for_test(entry_full(
        "explore-susp",
        TaskStatus::Suspended,
        "parent",
        true,
        false,
    ));
    mgr.set_pending_background_for_test();

    let drained = mgr.drain_completed("parent").await;
    assert!(
        drained.is_empty(),
        "a suspended task is not finished and must not be injected: {drained:?}"
    );
    let entry = mgr
        .get_task("explore-susp")
        .await
        .expect("a suspended task must not be reaped from the registry");
    assert_eq!(entry.status, TaskStatus::Suspended);
    assert!(
        !entry.reported,
        "a suspended task must not be marked reported"
    );

    mgr.resume_task("explore-susp")
        .await
        .expect("a suspended task must stay resumable after a drain");
    assert_eq!(
        mgr.get_task("explore-susp").await.map(|e| e.status),
        Some(TaskStatus::Running)
    );
}

#[tokio::test]
async fn test_drain_completed_keeps_terminating_task() {
    let mgr = manager(4);
    mgr.insert_task_for_test(entry_full(
        "explore-term",
        TaskStatus::Terminating,
        "parent",
        true,
        false,
    ));
    mgr.set_pending_background_for_test();

    assert!(mgr.drain_completed("parent").await.is_empty());
    assert!(
        mgr.get_task("explore-term").await.is_some(),
        "a terminating task has not settled and must not be reaped"
    );
}

#[tokio::test]
async fn test_drain_completed_keeps_a_record_of_the_reaped_task() {
    // A frontend mirrors this registry through `SubagentStart` /
    // `SubagentComplete`, and the bus drops a window of events when a
    // streaming burst makes a receiver lag. The repair pass then compares its
    // painted rows against a snapshot of the registry - but a reported task is
    // reaped at once, so without a record the finished task would be
    // invisible and the row painted for it would spin for ever.
    let mgr = manager(4);
    let mut completed = entry_full(
        "explore-reaped",
        TaskStatus::Completed,
        "parent",
        true,
        false,
    );
    completed.reported = true;
    completed.result = Some(Arc::from("the report body"));
    completed.error = Some(Arc::from("a long failure explanation"));
    completed.task_prompt = "the whole spawn prompt, however long it was".to_string();
    mgr.insert_task_for_test(completed);
    mgr.set_pending_background_for_test();

    assert!(
        mgr.drain_completed("parent").await.is_empty(),
        "an already-reported task is not re-injected"
    );
    assert!(
        mgr.tasks_now().is_empty(),
        "the entry itself is reaped, as before"
    );

    let records = mgr.recently_finished();
    assert_eq!(records.len(), 1, "records: {records:?}");
    assert_eq!(records[0].id, "explore-reaped");
    assert_eq!(records[0].status, TaskStatus::Completed);
    assert!(
        records[0].result.is_none(),
        "the record drops the payload, so the cap bounds its memory"
    );
    assert!(
        records[0].error.is_none(),
        "the record drops the error text too"
    );
    assert!(
        records[0].task_prompt.is_empty(),
        "the record drops the unbounded spawn prompt: retirement builds the \
         history row from the painted entry, so this is never read - and \
         re-copying it every pass is exactly what made the cap meaningless"
    );

    // The repair snapshot still reports the task as finished, which is what
    // retires the painted row.
    let snapshot = mgr.reconcile_snapshot().await;
    assert!(
        snapshot
            .iter()
            .any(|t| t.id == "explore-reaped" && t.status.is_terminal()),
        "snapshot: {snapshot:?}"
    );
}

/// A burst can reap more tasks than the retention budget between two repair
/// passes. Every one of those records must survive until a snapshot carries it,
/// or the rows whose completion events were dropped in the same burst are left
/// spinning for ever - the bug the records exist to repair.
#[tokio::test]
async fn test_recently_finished_keeps_records_no_snapshot_has_carried() {
    let mgr = manager(4);
    mgr.set_pending_background_for_test();
    let burst = codemason_agent::task::RECENTLY_FINISHED_CAP + 36;
    for i in 0..burst {
        let mut completed = entry_full(
            &format!("task-{i}"),
            TaskStatus::Completed,
            "parent",
            true,
            false,
        );
        completed.reported = true;
        mgr.insert_task_for_test(completed);
    }

    mgr.drain_completed("parent").await;

    // No snapshot has been served yet, so nothing has been handed to a
    // frontend and nothing may be evicted - not even past the budget.
    let records = mgr.recently_finished();
    assert_eq!(
        records.len(),
        burst,
        "a burst larger than the retention budget must lose no record \
         before a snapshot carries it"
    );

    // The next repair pass is handed all of them, which is what retires every
    // row of the burst.
    let snapshot = mgr.reconcile_snapshot().await;
    let carried = snapshot
        .iter()
        .filter(|t| t.id.starts_with("task-") && t.status.is_terminal())
        .count();
    assert_eq!(carried, burst, "the snapshot must carry the whole burst");
}

/// Once a snapshot has carried the records, only one interval's worth is worth
/// keeping: each one has already retired its row, so the rest is memory the
/// repair pass no longer needs. A record that no snapshot has carried is never
/// the one dropped.
#[tokio::test]
async fn test_recently_finished_evicts_only_records_a_snapshot_carried() {
    let mgr = manager(4);
    mgr.set_pending_background_for_test();
    let budget = codemason_agent::task::RECENTLY_FINISHED_CAP;

    for i in 0..budget {
        let mut completed = entry_full(
            &format!("old-{i}"),
            TaskStatus::Completed,
            "parent",
            true,
            false,
        );
        completed.reported = true;
        mgr.insert_task_for_test(completed);
    }
    mgr.set_pending_background_for_test();
    mgr.drain_completed("parent").await;
    assert_eq!(mgr.recently_finished().len(), budget);

    // A repair pass adopts them, so they become evictable.
    mgr.reconcile_snapshot().await;

    // Reap past the budget again. Purging may only take carried records, so the
    // three fresh ones all survive whatever order this batch reaps in.
    for i in 0..3 {
        let mut completed = entry_full(
            &format!("new-{i}"),
            TaskStatus::Completed,
            "parent",
            true,
            false,
        );
        completed.reported = true;
        mgr.insert_task_for_test(completed);
    }
    mgr.set_pending_background_for_test();
    mgr.drain_completed("parent").await;

    let records = mgr.recently_finished();
    assert_eq!(
        records.len(),
        budget,
        "carried records are evicted, so the list settles at the budget"
    );
    let fresh = records.iter().filter(|r| r.id.starts_with("new-")).count();
    assert_eq!(
        fresh,
        3,
        "a record no snapshot has carried must never be evicted, ids: {:?}",
        records.iter().map(|r| &r.id).collect::<Vec<_>>()
    );
    assert_eq!(
        records.iter().filter(|r| r.id.starts_with("old-")).count(),
        budget - 3,
        "the evicted records are the carried ones"
    );
}

/// A manager nothing ever polls must not accumulate a record per sub-agent it
/// ever ran: past the hard cap the oldest is dropped even unobserved.
#[tokio::test]
async fn test_recently_finished_is_bounded_without_a_frontend() {
    let mgr = manager(4);
    mgr.set_pending_background_for_test();
    let hard = codemason_agent::task::RECENTLY_FINISHED_HARD_CAP;

    // Two drains, so "oldest first" is a fact of the test rather than of the
    // task map's iteration order.
    for i in 0..5 {
        let mut completed = entry_full(
            &format!("first-{i}"),
            TaskStatus::Completed,
            "parent",
            true,
            false,
        );
        completed.reported = true;
        mgr.insert_task_for_test(completed);
    }
    mgr.set_pending_background_for_test();
    mgr.drain_completed("parent").await;

    for i in 0..hard {
        let mut completed = entry_full(
            &format!("second-{i}"),
            TaskStatus::Completed,
            "parent",
            true,
            false,
        );
        completed.reported = true;
        mgr.insert_task_for_test(completed);
    }
    mgr.set_pending_background_for_test();
    mgr.drain_completed("parent").await;

    let records = mgr.recently_finished();
    assert_eq!(
        records.len(),
        hard,
        "a manager with no frontend is bounded by the hard cap"
    );
    assert!(
        records.iter().all(|r| r.id.starts_with("second-")),
        "the oldest records go first, ids: {:?}",
        records.iter().map(|r| &r.id).collect::<Vec<_>>()
    );
}

#[tokio::test]
async fn test_kill_task_refuses_timed_out_task() {
    let mgr = manager(4);
    mgr.insert_task_for_test(entry_full(
        "explore-to",
        TaskStatus::TimedOut,
        "parent",
        true,
        false,
    ));

    let err = mgr
        .kill_task("explore-to")
        .await
        .expect_err("killing a timed-out task must be refused");
    assert!(err.to_string().contains("already finished"), "{err}");
    assert_eq!(
        mgr.get_task("explore-to").await.map(|e| e.status),
        Some(TaskStatus::TimedOut),
        "a refused kill must not re-status the task"
    );
}

#[tokio::test]
async fn test_wait_agents_without_task_ids_waits_for_running_task() {
    let mgr = manager(4);
    mgr.insert_task_for_test(entry_full(
        "explore-run",
        TaskStatus::Running,
        "parent",
        true,
        false,
    ));

    // Finish the task shortly after the wait starts; the wait must still be
    // open to collect it.
    let finisher = {
        let mgr = Arc::clone(&mgr);
        tokio::spawn(async move {
            tokio::time::sleep(std::time::Duration::from_millis(200)).await;
            let mut done = entry_full("explore-run", TaskStatus::Completed, "parent", true, false);
            done.result = Some(Arc::from("FINDINGS-42"));
            mgr.seed_completed_for_test(done).await;
        })
    };

    let out = WaitAgentsTool
        .execute(json!({ "timeout_secs": 2 }), &ctx_for(&mgr))
        .await
        .expect("wait_agents succeeds");
    finisher.await.expect("finisher task");

    assert!(
        !out.content.contains("No running background tasks"),
        "omitting task_ids must wait for the running task: {}",
        out.content
    );
    assert!(
        out.content.contains("FINDINGS-42"),
        "the running task's result must be collected: {}",
        out.content
    );
}

#[tokio::test]
async fn test_wait_agents_without_task_ids_skips_suspended_task() {
    let mgr = manager(4);
    mgr.insert_task_for_test(entry_full(
        "explore-park",
        TaskStatus::Suspended,
        "parent",
        true,
        false,
    ));

    let started = std::time::Instant::now();
    let out = WaitAgentsTool
        .execute(json!({ "timeout_secs": 5 }), &ctx_for(&mgr))
        .await
        .expect("wait_agents succeeds");

    assert!(
        started.elapsed() < std::time::Duration::from_secs(4),
        "a parked task must not hold an omit-task_ids wait open to the deadline"
    );
    assert!(
        out.content.contains("No running background tasks"),
        "{}",
        out.content
    );
}

#[tokio::test]
async fn test_cancel_all_reaches_suspended_task() {
    let mgr = manager(4);
    let flag = mgr.insert_task_for_test(entry_full(
        "explore-parked",
        TaskStatus::Suspended,
        "parent",
        true,
        false,
    ));

    mgr.cancel_all("parent").await;

    assert!(
        flag.load(std::sync::atomic::Ordering::Relaxed),
        "a parked task must be cancelled on session cleanup, not left parked forever"
    );
}

#[tokio::test]
async fn test_finished_foreground_task_is_reaped_by_next_drain() {
    let mgr = manager(4);
    crate::store_session(mgr.processor(), "parent");
    let dir = PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../../target/temp/fg-reap");
    std::fs::create_dir_all(&dir).expect("scratch dir");

    // No provider is configured, so the run fails - exercising the real
    // `spawn_sync` terminal bookkeeping without a live model.
    mgr.spawn_sync("parent", "general", "noop", None, &dir, None)
        .await
        .expect_err("a run with no provider fails");

    let finished = mgr.list_agents("parent").await;
    assert_eq!(
        finished.len(),
        1,
        "the finished run is listed until drained"
    );
    let task_id = finished[0].id.clone();
    assert!(finished[0].status.is_terminal());
    assert!(finished[0].reported, "the caller got the outcome inline");

    let drained = mgr.drain_completed("parent").await;
    assert!(
        drained.is_empty(),
        "a foreground run is never injected as a background result"
    );
    assert!(
        mgr.get_task(&task_id).await.is_none(),
        "a finished foreground run must not stay in the registry forever"
    );
}

#[tokio::test]
async fn test_pending_flag_stays_armed_while_background_task_runs() {
    let mgr = manager(4);
    mgr.insert_task_for_test(entry_full(
        "explore-live",
        TaskStatus::Running,
        "parent",
        true,
        false,
    ));
    mgr.set_pending_background_for_test();

    assert!(mgr.drain_completed("parent").await.is_empty());
    assert!(
        mgr.has_pending_background(),
        "a drain while a background task is live must not disarm the flag, or \
         its result is never drained"
    );
}

#[tokio::test]
async fn test_pending_flag_kept_for_other_parents_pending_result() {
    let mgr = manager(4);
    mgr.insert_task_for_test(entry_full(
        "explore-other",
        TaskStatus::Completed,
        "other-parent",
        true,
        false,
    ));
    mgr.set_pending_background_for_test();

    assert!(mgr.drain_completed("parent").await.is_empty());
    assert!(
        mgr.has_pending_background(),
        "draining one parent must not disarm the flag under another's result"
    );
    assert_eq!(mgr.drain_completed("other-parent").await.len(), 1);
    assert!(!mgr.has_pending_background());
}

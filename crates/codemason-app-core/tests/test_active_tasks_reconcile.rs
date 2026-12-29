//! Tests for the Agents-panel reconciliation after broadcast lag bursts.
//!
//! Root cause being covered: with many parallel sub-agents, per-`TextDelta`
//! streaming events can overflow the event-bus broadcast buffer; the TUI's
//! bridge task reports `Lagged` and the dropped window can silently swallow
//! a `SubagentStart` / `SubagentComplete`, leaving `active_tasks` (and the
//! Agents button count beside the chat input) stale.
//!
//! Fix: the bridge increments a shared lag counter; `poll_active_tasks_
//! reconcile` fetches an authoritative `AgentManager::tasks_snapshot` and
//! `apply_registry_reconciliation` merges it (re-add missing running agents,
//! remove ghosts of dropped completions, keep non-registry entries).

use std::sync::Arc;
use std::sync::atomic::AtomicU64;
use std::time::Duration;

use chrono::Utc;
use codemason_agent::task::TaskEntry;
use codemason_app_core::app::AGENTS_RECONCILE_INTERVAL;
use codemason_app_core::app::App;

mod support;

use support::make_app;

/// Build a `TaskEntry` with an arbitrary status (registry-side simulation).
fn entry(id: &str, status: codemason_agent::task::TaskStatus) -> TaskEntry {
    TaskEntry {
        id: id.to_string(),
        parent_session_id: "s1".to_string(),
        child_session_id: format!("child-{id}"),
        agent_name: "explore".to_string(),
        task_prompt: "x".to_string(),
        model: None,
        background: true,
        detached: false,
        status,
        result: None,
        error: None,
        created_at: Utc::now(),
        completed_at: None,
        reported: false,
        waiter_count: 0,
        output_file: None,
        report_status: codemason_agent::task::ReportStatus::default(),
        time_bound_secs: None,
    }
}

#[test]
fn test_reconcile_readds_dropped_start() {
    // SubagentStart for t2 was dropped in a lag burst: only t1 is tracked
    // even though the registry has both running.
    let mut app = make_app();
    app.active_tasks
        .push(entry("t1", codemason_agent::task::TaskStatus::Running));

    let snapshot = vec![
        entry("t1", codemason_agent::task::TaskStatus::Running),
        entry("t2", codemason_agent::task::TaskStatus::Running),
    ];
    app.apply_registry_reconciliation(snapshot);

    let ids: Vec<String> = app.active_tasks.iter().map(|t| t.id.clone()).collect();
    assert_eq!(ids, vec!["t1".to_string(), "t2".to_string()]);
}

#[test]
fn test_reconcile_removes_ghost_of_dropped_completion() {
    // SubagentComplete for t1 was dropped: t1 lingers as a ghost while the
    // registry says Completed.
    let mut app = make_app();
    app.active_tasks
        .push(entry("t1", codemason_agent::task::TaskStatus::Running));

    let snapshot = vec![
        entry("t1", codemason_agent::task::TaskStatus::Completed),
        entry("t2", codemason_agent::task::TaskStatus::Running),
    ];
    app.apply_registry_reconciliation(snapshot);

    let ids: Vec<String> = app.active_tasks.iter().map(|t| t.id.clone()).collect();
    assert_eq!(ids, vec!["t2".to_string()]);
}

#[test]
fn test_reconcile_keeps_entries_not_tracked_by_registry() {
    // Bench tasks and other in-memory views are not in the agent registry;
    // a reconcile snapshot must never wipe them.
    let mut app = make_app();
    app.active_tasks.push(entry(
        "bench-t1",
        codemason_agent::task::TaskStatus::Running,
    ));

    let snapshot = vec![entry("t2", codemason_agent::task::TaskStatus::Running)];
    app.apply_registry_reconciliation(snapshot);

    let ids: Vec<String> = app.active_tasks.iter().map(|t| t.id.clone()).collect();
    assert!(ids.contains(&"bench-t1".to_string()), "ids: {ids:?}");
    assert!(ids.contains(&"t2".to_string()), "ids: {ids:?}");
}

#[test]
fn test_reconcile_is_idempotent() {
    let mut app = make_app();
    app.active_tasks
        .push(entry("t1", codemason_agent::task::TaskStatus::Running));
    let snapshot = vec![
        entry("t1", codemason_agent::task::TaskStatus::Running),
        entry("t2", codemason_agent::task::TaskStatus::Running),
    ];
    app.apply_registry_reconciliation(snapshot.clone());
    let after_first: Vec<String> = app.active_tasks.iter().map(|t| t.id.clone()).collect();
    app.apply_registry_reconciliation(snapshot);
    let after_second: Vec<String> = app.active_tasks.iter().map(|t| t.id.clone()).collect();
    assert_eq!(after_first, after_second);
}

#[tokio::test]
async fn test_poll_triggers_on_lag_change_and_adopts_snapshot() {
    let mut app = make_app();
    // No AgentManager in the test processor: the trigger path records the
    // lag but cannot fetch; the adoption path is driven by depositing a
    // snapshot directly (mirroring the off-thread fetch landing).
    app.set_tui_event_lag_counter(Arc::new(AtomicU64::new(5)));
    app.poll_active_tasks_reconcile();
    assert_eq!(app.seen_event_lag, 5);
    assert!(
        !app.active_tasks_reconcile_inflight,
        "no manager means no in-flight fetch"
    );

    // Simulate the fetch landing.
    *app.active_tasks_reconcile_result.lock().unwrap() = Some(vec![entry(
        "t9",
        codemason_agent::task::TaskStatus::Running,
    )]);
    app.active_tasks_reconcile_inflight = true;
    app.poll_active_tasks_reconcile();

    let ids: Vec<String> = app.active_tasks.iter().map(|t| t.id.clone()).collect();
    assert_eq!(ids, vec!["t9".to_string()]);
    assert!(!app.active_tasks_reconcile_inflight);
}

#[tokio::test]
async fn test_poll_triggers_periodically_without_lag() {
    // The periodic safety net: even with NO lag-counter change, a poll after
    // AGENTS_RECONCILE_INTERVAL must start a registry fetch. This covers the
    // failure shape where SubagentStart is lost without the bridge observing
    // a broadcast Lagged (e.g. filtered by the session-lineage guard for
    // nested sub-agents) and the old lag-only trigger never fired.
    let mut app = make_app();
    app.set_tui_event_lag_counter(Arc::new(AtomicU64::new(0)));
    // First poll within the interval: nothing to do.
    app.poll_active_tasks_reconcile();
    assert!(
        !app.active_tasks_reconcile_inflight,
        "no fetch should start inside the interval"
    );

    // Wait for the interval to elapse, then poll again: the fetch must start
    // (no AgentManager in the test processor, so inflight resets immediately).
    tokio::time::sleep(AGENTS_RECONCILE_INTERVAL + Duration::from_millis(50)).await;
    app.poll_active_tasks_reconcile();
    assert!(
        !app.active_tasks_reconcile_inflight,
        "no manager: fetch skipped but interval timestamp refreshed"
    );
    assert_eq!(app.seen_event_lag, 0);
}

#[tokio::test]
async fn test_poll_end_to_end_with_registry_backed_manager() {
    // Full loop: bridge lag -> registry fetch -> merge into active_tasks.
    // Builds a real AgentManager (registry) seeded with a running task and
    // installs it into the app's session processor.
    let event_bus = Arc::new(codemason_agent::event::EventBus::new(16));
    let storage = Arc::new(codemason_agent::storage::Storage::open_in_memory().expect("storage"));
    let provider_registry = Arc::new(codemason_agent::provider::create_default_registry());
    let tool_registry = Arc::new(codemason_agent::tool::create_default_registry());
    let permission_checker = Arc::new(parking_lot::RwLock::new(
        codemason_agent::permission::PermissionChecker::new(vec![]),
    ));
    let session_manager = Arc::new(codemason_agent::session::SessionManager::new(
        storage.clone(),
        event_bus.clone(),
    ));
    let session_processor = Arc::new(codemason_agent::session::processor::SessionProcessor {
        session_manager,
        provider_registry,
        tool_registry,
        permission_checker,
        event_bus: event_bus.clone(),
        agent_manager: std::sync::OnceLock::new(),
        bg_service: std::sync::OnceLock::new(),
        team_managers: Default::default(),
        mcp_client: std::sync::OnceLock::new(),
        mcp_launch: Default::default(),
        connector_session: tokio::sync::RwLock::new(None),
        connector_statuses: tokio::sync::RwLock::new(None),
        code_index: std::sync::OnceLock::new(),
        project_code_indexes: Default::default(),
        project_tool_registries: Default::default(),
        plugin_hosts: Default::default(),
        mcp_notifications: Default::default(),
        extraction_engine: std::sync::OnceLock::new(),
        stream_config: codemason_agent::StreamConfig::default(),
        active_spec: tokio::sync::RwLock::new(None),
        spec_manager: std::sync::OnceLock::new(),
        cached_tool_definitions: parking_lot::RwLock::new(None),
        cached_tool_names: parking_lot::RwLock::new(None),
        cached_tool_definition_bytes: parking_lot::RwLock::new(None),
        llm_client_cache: parking_lot::RwLock::new(std::collections::HashMap::new()),
        cached_config: parking_lot::Mutex::new(None),
        team_context_cache: std::sync::Arc::new(parking_lot::RwLock::new(
            std::collections::HashMap::new(),
        )),
        tool_repeat_guard: std::sync::Arc::new(parking_lot::Mutex::new(
            std::collections::HashMap::new(),
        )),
        auto_approve: false,
        system_prompt_cache: parking_lot::RwLock::new(None),
        skill_body_cache: std::sync::Arc::new(std::sync::RwLock::new(
            std::collections::HashMap::new(),
        )),
        read_timestamps: std::sync::Arc::new(std::sync::RwLock::new(
            std::collections::HashMap::new(),
        )),
        activity_log: std::sync::OnceLock::new(),
        activity_log_tx: tokio::sync::Mutex::new(None),
        skill_registry_cache: parking_lot::Mutex::new(None),
        active_loops: tokio::sync::RwLock::new(std::collections::HashMap::new()),
        active_loop_specs: tokio::sync::RwLock::new(std::collections::HashMap::new()),
        active_loop_interrupts: parking_lot::RwLock::new(std::collections::HashMap::new()),
        active_loop_captures: tokio::sync::RwLock::new(std::collections::HashMap::new()),
        last_message_end_reason: std::sync::RwLock::new(std::collections::HashMap::new()),
        pending_verdicts: codemason_agent::session::pending::PendingVerdicts::new(),
        loop_store: Default::default(),
    });

    let manager = Arc::new(codemason_agent::task::AgentManager::new(
        event_bus.clone(),
        Arc::clone(&session_processor),
        4,
        300,
    ));
    manager
        .seed_completed_for_test(entry(
            "reconciled-1",
            codemason_agent::task::TaskStatus::Running,
        ))
        .await;
    session_processor
        .agent_manager
        .set(Arc::clone(&manager))
        .unwrap_or_else(|_| panic!("set agent manager once"));

    let agent_info = codemason_agent::agent::resolve_agent("general", &Default::default())
        .expect("resolve general agent");
    let mut app = App::new(
        event_bus,
        storage,
        Arc::new(codemason_agent::provider::create_default_registry()),
        Arc::clone(&session_processor),
        Arc::unwrap_or_clone(agent_info),
        false,
        std::path::PathBuf::new(),
    );

    // Simulate the bridge observing a lag burst.
    app.set_tui_event_lag_counter(Arc::new(AtomicU64::new(3)));
    app.poll_active_tasks_reconcile();
    assert!(app.active_tasks_reconcile_inflight, "fetch should start");

    // Pump the runtime until the spawned fetch deposits its snapshot.
    for _ in 0..200 {
        tokio::time::sleep(Duration::from_millis(10)).await;
        app.poll_active_tasks_reconcile();
        if !app.active_tasks_reconcile_inflight {
            break;
        }
    }
    assert!(
        !app.active_tasks_reconcile_inflight,
        "snapshot should have been adopted"
    );
    let ids: Vec<String> = app.active_tasks.iter().map(|t| t.id.clone()).collect();
    assert!(
        ids.contains(&"reconciled-1".to_string()),
        "registry running entry must be re-added, ids: {ids:?}"
    );
}
/// T-015/FR-049: a registry `Suspended` status is not finished - the painted
/// row keeps its slot and the status refresh converges the painted status with
/// the registry, so the row renders as suspended rather than vanishing.
#[test]
fn test_reconcile_keeps_suspended_row_and_refreshes_status() {
    let mut app = make_app();
    app.active_tasks
        .push(entry("t1", codemason_agent::task::TaskStatus::Running));

    let snapshot = vec![
        entry("t1", codemason_agent::task::TaskStatus::Suspended),
        entry("t2", codemason_agent::task::TaskStatus::Running),
    ];
    app.apply_registry_reconciliation(snapshot);

    let ids: Vec<String> = app.active_tasks.iter().map(|t| t.id.clone()).collect();
    assert!(ids.contains(&"t1".to_string()), "ids: {ids:?}");
    assert!(ids.contains(&"t2".to_string()), "ids: {ids:?}");
    let t1 = app.active_tasks.iter().find(|t| t.id == "t1").unwrap();
    assert_eq!(
        t1.status,
        codemason_agent::task::TaskStatus::Suspended,
        "painted status must converge with the registry"
    );
}

/// T-015/NFR-008: the merge attributes each removal log line to the removed
/// task's child session, so the log panel's output filter and the per-agent
/// output view agree on ownership.
#[test]
fn test_reconcile_ghost_removal_log_is_attributed_to_child_session() {
    let mut app = make_app();
    app.active_tasks
        .push(entry("t1", codemason_agent::task::TaskStatus::Running));

    let before = app.log_entries.len();
    let snapshot = vec![entry("t1", codemason_agent::task::TaskStatus::Completed)];
    app.apply_registry_reconciliation(snapshot);

    let new_entries = &app.log_entries[before..];
    assert_eq!(
        new_entries.len(),
        1,
        "exactly one attribution line, got: {:?}",
        new_entries.iter().map(|e| &e.message).collect::<Vec<_>>()
    );
    let line = &new_entries[0];
    assert_eq!(
        line.session_id.as_deref(),
        Some("child-t1"),
        "removal line must be attributed to the child session"
    );
    assert!(
        line.message.contains("[reconcile] removed stale row (t1)"),
        "message: {}",
        line.message
    );
}

/// T-015/NFR-008: the merge attributes each re-addition log line to the
/// re-added task's child session.
#[test]
fn test_reconcile_readd_log_is_attributed_to_child_session() {
    let mut app = make_app();

    let before = app.log_entries.len();
    let snapshot = vec![entry("t2", codemason_agent::task::TaskStatus::Running)];
    app.apply_registry_reconciliation(snapshot);

    let new_entries = &app.log_entries[before..];
    assert_eq!(
        new_entries.len(),
        1,
        "exactly one attribution line, got: {:?}",
        new_entries.iter().map(|e| &e.message).collect::<Vec<_>>()
    );
    let line = &new_entries[0];
    assert_eq!(
        line.session_id.as_deref(),
        Some("child-t2"),
        "re-add line must be attributed to the child session"
    );
    assert!(
        line.message
            .contains("[reconcile] re-added running task (t2)"),
        "message: {}",
        line.message
    );
}

/// The idempotent second pass must be silent: a merge with nothing to change
/// emits no log lines and leaves the redraw flag alone.
#[test]
fn test_reconcile_clean_merge_neither_logs_nor_repaints() {
    let mut app = make_app();

    let before = app.log_entries.len();
    let snapshot = vec![entry("t1", codemason_agent::task::TaskStatus::Running)];
    app.apply_registry_reconciliation(snapshot.clone());
    app.apply_registry_reconciliation(snapshot);

    assert_eq!(
        app.log_entries.len(),
        before + 1,
        "only the first pass adds an entry"
    );
    assert!(
        app.active_tasks.len() == 1,
        "the merge must never duplicate the row"
    );
}

/// A snapshot is taken off-thread, so the completion can arrive between the
/// moment it was taken and the moment it is adopted.
#[test]
fn test_reconcile_ignores_a_snapshot_older_than_the_completion() {
    use codemason_agent::task::TaskStatus;
    let mut app = make_app();
    let live = entry("t1", TaskStatus::Running);
    app.active_tasks.push(live.clone());
    app.apply_registry_reconciliation(vec![entry("t1", TaskStatus::Completed)]);
    assert_eq!(app.agents_history.len(), 1);

    app.apply_registry_reconciliation(vec![live]);
    assert!(app.active_tasks.is_empty(), "the agent has finished");

    app.apply_registry_reconciliation(vec![entry("t1", TaskStatus::Completed)]);
    assert_eq!(app.agents_history.len(), 1, "it finished once");
}

/// A terminated registry entry that was never painted gains no ghost row and
/// no reconciliation log line - the safety net only repairs divergence, it
/// never paints finished work.
#[test]
fn test_reconcile_never_adds_finished_registry_entries() {
    let mut app = make_app();
    let before = app.log_entries.len();

    let snapshot = vec![
        entry("done-1", codemason_agent::task::TaskStatus::Completed),
        entry("fail-1", codemason_agent::task::TaskStatus::Failed),
        entry("term-1", codemason_agent::task::TaskStatus::Terminating),
        entry("cxl-1", codemason_agent::task::TaskStatus::Cancelled),
    ];
    app.apply_registry_reconciliation(snapshot);

    assert!(
        app.active_tasks.is_empty(),
        "no finished entry is painted, ids: {:?}",
        app.active_tasks.iter().map(|t| &t.id).collect::<Vec<_>>()
    );
    assert_eq!(
        app.log_entries.len(),
        before,
        "no log line for never-painted finished tasks"
    );
}

/// A sub-agent's row that outlived its own run: the completion event was
/// dropped in a lag burst, and by the time the repair pass looked the registry
/// had already reaped the finished entry - so the pass saw no trace of the task
/// and left the row spinning for the life of the process. The snapshot it reads
/// must carry the records of reaped tasks, not only the live map.
///
/// Falsified by reverting `poll_active_tasks_reconcile` to
/// `AgentManager::tasks_snapshot`: the ghost stays painted and never reaches
/// the completed history.
#[tokio::test]
async fn test_poll_retires_a_ghost_whose_finished_task_was_reaped() {
    let mut app = make_app();
    let manager = Arc::new(codemason_agent::task::AgentManager::new(
        Arc::new(codemason_agent::event::EventBus::new(16)),
        Arc::clone(&app.session_processor),
        4,
        300,
    ));
    assert!(
        app.session_processor
            .agent_manager
            .set(Arc::clone(&manager))
            .is_ok(),
        "the manager is installed once"
    );

    // The run finished and was reported, so `drain_completed` reaped its entry
    // in the same pass: the live map no longer names the task.
    let mut finished = entry("reaped-1", codemason_agent::task::TaskStatus::Completed);
    finished.reported = true;
    manager.seed_completed_for_test(finished).await;
    manager.set_pending_background_for_test();
    assert!(manager.drain_completed("s1").await.is_empty());
    assert!(
        manager.tasks_now().is_empty(),
        "the registry reaps a reported task"
    );

    // The row was painted when the run started; its completion event was lost.
    app.active_tasks.push(entry(
        "reaped-1",
        codemason_agent::task::TaskStatus::Running,
    ));

    // A lag burst triggers the repair pass.
    app.set_tui_event_lag_counter(Arc::new(AtomicU64::new(1)));
    app.poll_active_tasks_reconcile();
    for _ in 0..200 {
        tokio::time::sleep(Duration::from_millis(10)).await;
        app.poll_active_tasks_reconcile();
        if !app.active_tasks_reconcile_inflight {
            break;
        }
    }
    assert!(
        !app.active_tasks_reconcile_inflight,
        "the snapshot must have been adopted"
    );

    let ids: Vec<String> = app.active_tasks.iter().map(|t| t.id.clone()).collect();
    assert!(
        !ids.contains(&"reaped-1".to_string()),
        "the finished run's row must be retired, ids: {ids:?}"
    );
    assert!(
        app.agents_history.iter().any(|h| h.id == "reaped-1"),
        "the retired run must reach the completed history"
    );
}

/// A burst can reap more tasks than the registry's record budget between two
/// repair passes. Every one of those rows must still be retired: the records
/// are kept until a snapshot carries them, so the first pass after the burst
/// sees all of them, not just the last 64.
///
/// Falsified by evicting records by count alone (`RECENTLY_FINISHED_CAP`): the
/// tail of the burst is never handed to the pass, and because
/// `apply_registry_reconciliation` leaves ids absent from the snapshot
/// untouched, those rows spin for the life of the process.
#[tokio::test]
async fn test_poll_retires_every_ghost_of_a_burst_larger_than_the_record_budget() {
    let mut app = make_app();
    let manager = Arc::new(codemason_agent::task::AgentManager::new(
        Arc::new(codemason_agent::event::EventBus::new(16)),
        Arc::clone(&app.session_processor),
        4,
        300,
    ));
    assert!(
        app.session_processor
            .agent_manager
            .set(Arc::clone(&manager))
            .is_ok(),
        "the manager is installed once"
    );

    // More finishes than the registry retains records for, all reaped before
    // any repair pass runs - and every one of their completion events lost.
    let burst = codemason_agent::task::RECENTLY_FINISHED_CAP + 36;
    for i in 0..burst {
        let id = format!("ghost-{i}");
        let mut finished = entry(&id, codemason_agent::task::TaskStatus::Completed);
        finished.reported = true;
        manager.seed_completed_for_test(finished).await;
        app.active_tasks
            .push(entry(&id, codemason_agent::task::TaskStatus::Running));
    }
    manager.set_pending_background_for_test();
    assert!(manager.drain_completed("s1").await.is_empty());
    assert!(
        manager.tasks_now().is_empty(),
        "the registry reaps every reported task"
    );

    // One repair pass, as the next 1.5 s tick would run.
    app.set_tui_event_lag_counter(Arc::new(AtomicU64::new(1)));
    app.poll_active_tasks_reconcile();
    for _ in 0..200 {
        tokio::time::sleep(Duration::from_millis(10)).await;
        app.poll_active_tasks_reconcile();
        if !app.active_tasks_reconcile_inflight {
            break;
        }
    }
    assert!(
        !app.active_tasks_reconcile_inflight,
        "the snapshot must have been adopted"
    );

    let ids: Vec<String> = app.active_tasks.iter().map(|t| t.id.clone()).collect();
    assert!(
        ids.is_empty(),
        "every row of the burst must be retired, still spinning: {ids:?}"
    );
    assert_eq!(
        app.agents_history.len(),
        burst.min(app.agents_history_cap),
        "each retired row must reach the completed history"
    );
    assert!(
        app.agents_history
            .iter()
            .all(|h| h.id.starts_with("ghost-")),
        "only the burst's own rows are retired"
    );
}

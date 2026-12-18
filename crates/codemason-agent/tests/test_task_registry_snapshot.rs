//! Tests for `AgentManager::tasks_snapshot`.
//!
//! The TUI reconciles its event-driven `active_tasks` view against this
//! snapshot after a broadcast-channel `Lagged` burst drops
//! `SubagentStart`/`SubagentComplete` events; the snapshot must return every
//! entry in the map (running and completed) regardless of parent session so
//! the merge can both re-add missing agents and remove stale ghosts.

#[path = "support/processor_fixture.rs"]
mod processor_fixture;

use std::sync::Arc;

use chrono::Utc;
use codemason_agent::event::EventBus;
use codemason_agent::permission::PermissionChecker;
use codemason_agent::session::SessionManager;
use codemason_agent::session::processor::SessionProcessor;
use codemason_agent::storage::Storage;
use codemason_agent::task::{AgentManager, TaskEntry, TaskStatus};
use codemason_agent::tool::ToolRegistry;
use codemason_llm::provider::ProviderRegistry;
use parking_lot::RwLock;

fn test_processor() -> Arc<SessionProcessor> {
    let storage = Arc::new(Storage::open_in_memory().expect("in-memory storage"));
    let event_bus = Arc::new(EventBus::new(16));
    let session_manager = Arc::new(SessionManager::new(storage, event_bus.clone()));
    Arc::new(processor_fixture::processor(
        session_manager,
        Arc::new(ProviderRegistry::new()),
        Arc::new(ToolRegistry::new()),
        Arc::new(RwLock::new(PermissionChecker::new(vec![]))),
        event_bus,
        None,
    ))
}

/// Build a task entry with an arbitrary status (used to seed the registry).
fn entry(id: &str, status: TaskStatus) -> TaskEntry {
    TaskEntry {
        id: id.to_string(),
        parent_session_id: "parent-sess".to_string(),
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

#[tokio::test]
async fn test_tasks_snapshot_returns_every_entry_regardless_of_status() {
    let event_bus = Arc::new(EventBus::new(16));
    let manager = Arc::new(AgentManager::new(event_bus, test_processor(), 4, 300));

    // `seed_completed_for_test` inserts any entry directly into the map;
    // the name only reflects its original purpose.
    manager
        .seed_completed_for_test(entry("t-running", TaskStatus::Running))
        .await;
    manager
        .seed_completed_for_test(entry("t-completed", TaskStatus::Completed))
        .await;
    manager
        .seed_completed_for_test(entry("t-failed", TaskStatus::Failed))
        .await;
    manager
        .seed_completed_for_test(entry("t-cancelled", TaskStatus::Cancelled))
        .await;

    let snapshot = manager.tasks_snapshot().await;
    let ids: Vec<String> = snapshot.iter().map(|e| e.id.clone()).collect();
    assert_eq!(ids.len(), 4, "all entries returned, got: {ids:?}");
    assert!(ids.contains(&"t-running".to_string()));
    assert!(ids.contains(&"t-completed".to_string()));
    assert!(ids.contains(&"t-failed".to_string()));
    assert!(ids.contains(&"t-cancelled".to_string()));

    // Statuses round-trip so the reconciler can distinguish live agents
    // from ghosts of dropped completions.
    let by_id: std::collections::HashMap<String, TaskStatus> =
        snapshot.into_iter().map(|e| (e.id, e.status)).collect();
    assert_eq!(by_id.get("t-running"), Some(&TaskStatus::Running));
    assert_eq!(by_id.get("t-completed"), Some(&TaskStatus::Completed));
}

#[tokio::test]
async fn test_tasks_snapshot_empty_when_no_tasks() {
    let event_bus = Arc::new(EventBus::new(16));
    let manager = Arc::new(AgentManager::new(event_bus, test_processor(), 4, 300));
    let snapshot = manager.tasks_snapshot().await;
    assert!(
        snapshot.is_empty(),
        "expected empty snapshot, got {:?}",
        snapshot.iter().map(|e| e.id.clone()).collect::<Vec<_>>()
    );
}

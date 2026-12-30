//! FR-015: a suspended task is not reported as running by `wait_agents`.
//!
//! A parked (suspended) background task is still awaited - only a terminal
//! status settles a wait (FR-030) - but it produces no work while it is parked.
//! A wait that returns with such a task still parked must therefore say so:
//!
//! - the content must report the task as `suspended`, never as "still running";
//! - `metadata.suspended` / `metadata.suspended_count` must name it;
//! - `metadata.still_running` / `metadata.still_running_count` must not include
//!   it, so a caller cannot mistake a parked task for live work;
//! - `metadata.unsettled[*].status` must carry the canonical `suspended` label;
//! - the task must never be reported as completed.
//!
//! The registry is seeded directly (the same state `suspend_task` leaves an
//! entry in) because driving a real background sub-agent to a parked state
//! needs a live provider.

#[path = "support/processor_fixture.rs"]
mod processor_fixture;

use std::path::PathBuf;
use std::sync::Arc;

use chrono::Utc;
use codemason_agent::event::EventBus;
use codemason_agent::permission::PermissionChecker;
use codemason_agent::session::SessionManager;
use codemason_agent::session::processor::SessionProcessor;
use codemason_agent::storage::Storage;
use codemason_agent::task::{AgentManager, TaskEntry, TaskStatus};
use codemason_agent::tool::wait_agents::WaitAgentsTool;
use codemason_agent::tool::{Tool, ToolContext, ToolOutput, ToolRegistry};
use codemason_llm::provider::ProviderRegistry;
use parking_lot::RwLock;
use serde_json::json;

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

fn make_ctx(
    session_id: &str,
    event_bus: Arc<EventBus>,
    agent_manager: Arc<AgentManager>,
) -> ToolContext {
    ToolContext {
        session_id: session_id.to_string(),
        working_dir: PathBuf::from("target/temp"),
        event_bus,
        storage: None,
        agent_manager: Some(agent_manager),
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
        read_timestamps: Arc::new(std::sync::RwLock::new(std::collections::HashMap::new())),
        cached_team_dir: Arc::new(std::sync::Mutex::new(None)),
        agent_role: codemason_agent::agent::AgentRole::Standard,
        user_input_pending: None,
        permission_checker: None,
        tool_registry: ToolContext::default_tool_registry(),
        canonical_cache: std::sync::Arc::new(codemason_tools_core::CanonicalPathCache::new()),
    }
}

/// Seed one background task in an arbitrary status straight into the registry.
async fn seed_task(
    manager: &AgentManager,
    parent_session_id: &str,
    task_id: &str,
    status: TaskStatus,
) {
    let entry = TaskEntry {
        id: task_id.to_string(),
        parent_session_id: parent_session_id.to_string(),
        child_session_id: format!("child-{task_id}"),
        agent_name: "explore".to_string(),
        task_prompt: "ignored".to_string(),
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
    };
    manager.seed_completed_for_test(entry).await;
}

/// `metadata.<key>` as an array of strings, or an empty vector when absent.
fn string_array(output: &ToolOutput, key: &str) -> Vec<String> {
    output
        .metadata
        .as_ref()
        .and_then(|m| m.get(key))
        .and_then(serde_json::Value::as_array)
        .map(|items| {
            items
                .iter()
                .filter_map(serde_json::Value::as_str)
                .map(str::to_string)
                .collect()
        })
        .unwrap_or_default()
}

/// `metadata.<key>` as a number.
fn number(output: &ToolOutput, key: &str) -> u64 {
    output
        .metadata
        .as_ref()
        .and_then(|m| m.get(key))
        .and_then(serde_json::Value::as_u64)
        .unwrap_or_else(|| {
            panic!(
                "metadata.{key} must be a number; got {:#?}",
                output.metadata
            )
        })
}

/// A parked task is reported as `suspended` in every place the wait names it,
/// and never as running.
#[tokio::test]
async fn test_wait_agents_reports_suspended_task_as_suspended() {
    let event_bus = Arc::new(EventBus::new(16));
    let manager = Arc::new(AgentManager::new(
        event_bus.clone(),
        test_processor(),
        4,
        300,
    ));
    let parent_sid = "parent-sess";

    seed_task(
        &manager,
        parent_sid,
        "task-parked-001",
        TaskStatus::Suspended,
    )
    .await;

    let ctx = make_ctx(parent_sid, event_bus.clone(), Arc::clone(&manager));
    let output = WaitAgentsTool
        .execute(
            json!({"task_ids": ["task-parked-001"], "timeout_secs": 1}),
            &ctx,
        )
        .await
        .expect("wait_agents should succeed");

    // The parked task is named as suspended, not as still running.
    assert_eq!(
        number(&output, "suspended_count"),
        1,
        "FR-015: the parked task must be counted in suspended_count; got: {}",
        output.content
    );
    assert_eq!(
        string_array(&output, "suspended"),
        vec!["task-parked-001".to_string()],
        "FR-015: the parked task id must be listed under `suspended`"
    );
    assert_eq!(
        number(&output, "still_running_count"),
        0,
        "FR-015: a parked task must not be counted as still running"
    );
    assert!(
        string_array(&output, "still_running").is_empty(),
        "FR-015: `still_running` must not name a parked task"
    );

    // The content must say `suspended` and must not call the task running.
    assert!(
        output.content.contains("suspended"),
        "FR-015: the content must report the task as suspended; got: {}",
        output.content
    );
    assert!(
        !output.content.contains("still running"),
        "FR-015: the content must not describe a parked task as still running; got: {}",
        output.content
    );
}

/// The per-task entries of the tasks that did not settle carry their real
/// status, so a caller can branch on `suspended` without parsing prose.
#[tokio::test]
async fn test_wait_agents_unsettled_entries_carry_the_suspended_status() {
    let event_bus = Arc::new(EventBus::new(16));
    let manager = Arc::new(AgentManager::new(
        event_bus.clone(),
        test_processor(),
        4,
        300,
    ));
    let parent_sid = "parent-sess";

    seed_task(
        &manager,
        parent_sid,
        "task-parked-002",
        TaskStatus::Suspended,
    )
    .await;

    let ctx = make_ctx(parent_sid, event_bus.clone(), Arc::clone(&manager));
    let output = WaitAgentsTool
        .execute(
            json!({"task_ids": ["task-parked-002"], "timeout_secs": 1}),
            &ctx,
        )
        .await
        .expect("wait_agents should succeed");

    let unsettled = output
        .metadata
        .as_ref()
        .and_then(|m| m.get("unsettled"))
        .and_then(serde_json::Value::as_array)
        .expect("metadata.unsettled must be an array");

    let entry = unsettled
        .iter()
        .find(|e| e.get("task_id").and_then(serde_json::Value::as_str) == Some("task-parked-002"))
        .expect("the parked task must appear in metadata.unsettled");

    assert_eq!(
        entry.get("status").and_then(serde_json::Value::as_str),
        Some(TaskStatus::Suspended.as_str()),
        "FR-015/FR-007: an unsettled entry must carry the canonical status label"
    );

    // A parked task never settled, so it must not appear in the completed set.
    assert_eq!(
        number(&output, "completed_count"),
        0,
        "FR-015: the wait must not claim the parked task completed"
    );
}

/// A running task is still reported as running and is not folded into the
/// suspended set - the distinction is real in both directions.
#[tokio::test]
async fn test_wait_agents_keeps_a_running_task_out_of_the_suspended_set() {
    let event_bus = Arc::new(EventBus::new(16));
    let manager = Arc::new(AgentManager::new(
        event_bus.clone(),
        test_processor(),
        4,
        300,
    ));
    let parent_sid = "parent-sess";

    seed_task(&manager, parent_sid, "task-running-01", TaskStatus::Running).await;

    let ctx = make_ctx(parent_sid, event_bus.clone(), Arc::clone(&manager));
    let output = WaitAgentsTool
        .execute(
            json!({"task_ids": ["task-running-01"], "timeout_secs": 1}),
            &ctx,
        )
        .await
        .expect("wait_agents should succeed");

    assert_eq!(
        number(&output, "still_running_count"),
        1,
        "a running task must still be counted as running; got: {}",
        output.content
    );
    assert_eq!(
        number(&output, "suspended_count"),
        0,
        "a running task must not be counted as suspended"
    );
    assert!(
        output.content.contains("still running"),
        "a genuinely running task keeps the still-running wording; got: {}",
        output.content
    );
    assert!(
        !output.content.contains("suspended"),
        "a running task must not be described as suspended; got: {}",
        output.content
    );
}

/// Both kinds in one wait: each is named under its own state, and the summary
/// tells the caller that the parked one needs a resume or cancel to progress.
#[tokio::test]
async fn test_wait_agents_mixed_running_and_suspended_are_reported_separately() {
    let event_bus = Arc::new(EventBus::new(16));
    let manager = Arc::new(AgentManager::new(
        event_bus.clone(),
        test_processor(),
        4,
        300,
    ));
    let parent_sid = "parent-sess";

    seed_task(&manager, parent_sid, "task-running-02", TaskStatus::Running).await;
    seed_task(
        &manager,
        parent_sid,
        "task-parked-003",
        TaskStatus::Suspended,
    )
    .await;

    let ctx = make_ctx(parent_sid, event_bus.clone(), Arc::clone(&manager));
    let output = WaitAgentsTool
        .execute(
            json!({"task_ids": ["task-running-02", "task-parked-003"], "timeout_secs": 1}),
            &ctx,
        )
        .await
        .expect("wait_agents should succeed");

    assert_eq!(number(&output, "still_running_count"), 1);
    assert_eq!(number(&output, "suspended_count"), 1);
    assert_eq!(
        string_array(&output, "still_running"),
        vec!["task-running-02".to_string()]
    );
    assert_eq!(
        string_array(&output, "suspended"),
        vec!["task-parked-003".to_string()]
    );
    assert!(
        output.content.contains("resumed or cancelled"),
        "FR-015: the summary must say the parked task needs a resume or cancel; got: {}",
        output.content
    );
    assert_eq!(
        number(&output, "completed_count"),
        0,
        "neither task settled, so neither may be reported as completed"
    );
}

/// Two running sub-agents of the same kind are named by ids that differ: cut to
/// 8 characters, both read `general-` and neither could be cancelled.
#[tokio::test]
async fn test_wait_agents_tells_two_running_tasks_of_one_agent_apart() {
    let event_bus = Arc::new(EventBus::new(16));
    let manager = Arc::new(AgentManager::new(
        event_bus.clone(),
        test_processor(),
        4,
        300,
    ));
    let ids = ["general-96c996dc", "general-954eb15d"];
    for id in ids {
        seed_task(&manager, "parent-sess", id, TaskStatus::Running).await;
    }

    let ctx = make_ctx("parent-sess", event_bus.clone(), Arc::clone(&manager));
    let output = WaitAgentsTool
        .execute(json!({"task_ids": ids, "timeout_secs": 1}), &ctx)
        .await
        .expect("wait_agents should succeed");

    let headline = output.content.lines().next().unwrap_or_default();
    for id in ids {
        assert!(headline.contains(id), "{headline}");
    }
}

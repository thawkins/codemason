//! Tests for the hooks the workflow runner uses in existing code: checks that
//! never prompt, whether an agent exists, and cancelling a tree of sub-agents.

use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};
use std::time::Duration;

use codemason_agent::Config;
use codemason_agent::agent::agent_exists;
use codemason_agent::event::{Event, EventBus};
use codemason_agent::permission::{PermissionAction, PermissionChecker};
use codemason_agent::session::permissions::{
    PermissionDecisionRecord, PermissionDecisionSink, check_permission_with_prompt,
    with_permission_log, without_permission_prompts,
};
use codemason_agent::task::{AgentManager, TaskStatus};
use codemason_config::permission::{Permission, PermissionRule};
use codemason_types::activity::{BoundaryTarget, Principal};

#[path = "task_support/mod.rs"]
mod task_support;
use task_support::{entry_full, manager};

/// Checks `Bash` running `resource` in session `s`. The rules allow `ls` and
/// deny `rm`; anything else asks. A forced checkpoint waits one second.
async fn check(
    event_bus: &Arc<EventBus>,
    resource: &str,
    auto_approve: Option<bool>,
    checkpoint_forced: bool,
) -> PermissionAction {
    let rule = |pattern: &str, action| PermissionRule {
        permission: Permission::from("bash:execute"),
        pattern: Some(pattern.to_string()),
        action,
    };
    let checker = Arc::new(parking_lot::RwLock::new(PermissionChecker::new(vec![
        rule("ls", PermissionAction::Allow),
        rule("rm", PermissionAction::Deny),
    ])));
    check_permission_with_prompt(
        &checker,
        event_bus,
        "s",
        "bash:execute",
        resource,
        "Bash",
        auto_approve,
        None,
        checkpoint_forced,
        1,
        false,
        false,
        &std::env::current_dir().unwrap(),
    )
    .await
    .unwrap()
}

/// Whether a permission request was published since the last call.
fn prompted(rx: &mut tokio::sync::broadcast::Receiver<Event>) -> bool {
    std::iter::from_fn(|| rx.try_recv().ok())
        .any(|event| matches!(event, Event::PermissionRequested { .. }))
}

#[tokio::test]
async fn no_prompt_scope_denies_at_once() {
    let event_bus = Arc::new(EventBus::new(16));
    let mut rx = event_bus.subscribe();
    let records = Arc::new(Mutex::new(Vec::new()));
    let sink_records = Arc::clone(&records);
    let sink: PermissionDecisionSink =
        Arc::new(move |record| sink_records.lock().unwrap().push(record));

    // The ordinary prompt would wait two minutes.
    let action = tokio::time::timeout(
        Duration::from_secs(1),
        with_permission_log(
            Some(sink),
            without_permission_prompts(check(&event_bus, "make", Some(false), false)),
        ),
    )
    .await
    .expect("the check must not wait for a reply");
    assert_eq!(action, PermissionAction::Deny);
    assert!(!prompted(&mut rx), "nobody is asked");
    assert_eq!(
        *records.lock().unwrap(),
        [PermissionDecisionRecord {
            tool: "Bash".to_string(),
            principal: Principal::Policy,
            boundary: BoundaryTarget::Shell,
            granted: false,
        }]
    );

    // Outside the scope the same check asks again.
    let asked = tokio::time::timeout(
        Duration::from_millis(200),
        check(&event_bus, "make", Some(false), false),
    )
    .await;
    assert!(asked.is_err(), "it waits for a reply: {asked:?}");
    assert!(prompted(&mut rx));
}

#[tokio::test]
async fn no_prompt_scope_keeps_allow_and_deny_rules() {
    use PermissionAction::{Allow, Deny};
    let event_bus = Arc::new(EventBus::new(16));
    let mut rx = event_bus.subscribe();
    let (ask, yes) = (Some(false), Some(true));
    for (resource, auto_approve, checkpoint_forced, expected) in [
        ("ls", ask, false, Allow),
        ("rm", ask, false, Deny),
        // `--yes` still answers what would have been asked.
        ("make", yes, false, Allow),
        // A destructive call under an allow rule needs a person; none is there.
        ("ls", None, true, Deny),
    ] {
        let action = without_permission_prompts(check(
            &event_bus,
            resource,
            auto_approve,
            checkpoint_forced,
        ))
        .await;
        assert_eq!(
            action, expected,
            "{resource}, auto_approve {auto_approve:?}, forced {checkpoint_forced}"
        );
    }
    assert!(!prompted(&mut rx));
}

#[test]
fn agent_exists_knows_builtin_custom_and_config_agents() {
    let dir = crate::test_temp_dir().unwrap();
    let agents = dir.path().join(".codemason").join("agents");
    std::fs::create_dir_all(&agents).unwrap();
    // `general` collides with a built-in, so it is also `custom:general`.
    for name in ["wf-reviewer", "general"] {
        std::fs::write(
            agents.join(format!("{name}.md")),
            format!("---\nname: {name}\ndescription: Test agent\n---\nYou review.\n"),
        )
        .unwrap();
    }
    let config: Config =
        serde_json::from_value(serde_json::json!({ "agent": { "wf-writer": {} } })).unwrap();
    let exists = |name| agent_exists(name, &config, dir.path());

    for name in [
        "general",
        "wf-reviewer",
        "custom:wf-reviewer",
        "custom:general",
        "wf-writer",
    ] {
        assert!(exists(name), "{name}");
    }
    for name in [
        "coder",
        "",
        "General",
        "custom:",
        "custom:explore",
        "custom:wf-writer",
    ] {
        assert!(!exists(name), "{name:?}");
    }
    let elsewhere = crate::test_temp_dir().unwrap();
    assert!(!agent_exists("wf-reviewer", &config, elsewhere.path()));
}

/// Registers a task of session `parent` whose own session is `child-<id>`.
fn task(mgr: &AgentManager, id: &str, parent: &str, status: TaskStatus) -> Arc<AtomicBool> {
    mgr.insert_task_for_test(entry_full(id, status, parent, true, false))
}

#[tokio::test]
async fn cancel_tree_reaches_grandchildren() {
    let mgr = manager(8);
    let a = task(&mgr, "a", "root", TaskStatus::Running);
    let b = task(&mgr, "b", "child-a", TaskStatus::Running);
    // A finished task can leave its own background task running.
    task(&mgr, "done", "root", TaskStatus::Completed);
    let below_done = task(&mgr, "c", "child-done", TaskStatus::Running);
    // A task that leads back to a session already seen must not loop.
    let mut back = entry_full("back", TaskStatus::Running, "child-b", true, false);
    back.child_session_id = "root".to_string();
    let back = mgr.insert_task_for_test(back);
    let unrelated = task(&mgr, "x", "other", TaskStatus::Running);

    mgr.cancel_tree("root").await;

    for (name, flag) in [("a", a), ("b", b), ("c", below_done), ("back", back)] {
        assert!(flag.load(Ordering::Relaxed), "{name} is cancelled");
    }
    assert!(!unrelated.load(Ordering::Relaxed));
}

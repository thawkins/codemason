//! FR-005: the permission layer reports the decisions the activity log
//! records - every answered or timed-out prompt, and every refusal by policy -
//! to the sink scoped around the check with `with_permission_log`.
//!
//! A rule or mode that lets a call through without asking is not reported: the
//! tool-call event already records that the call ran.

use std::sync::{Arc, Mutex};
use std::time::Duration;

use codemason_agent::event::{Event, EventBus};
use codemason_agent::permission::{PermissionAction, PermissionChecker};
use codemason_agent::session::permissions::{
    PermissionDecisionRecord, PermissionDecisionSink, boundary_for_permission, with_permission_log,
};
use codemason_agent::session::processor::check_permission_with_prompt;
use codemason_config::permission::{Permission, PermissionRule};
use codemason_types::activity::{BoundaryTarget, Principal};
use codemason_types::permission::PermissionDecision;

/// A sink that collects every record into a shared list.
fn collector() -> (
    PermissionDecisionSink,
    Arc<Mutex<Vec<PermissionDecisionRecord>>>,
) {
    let records = Arc::new(Mutex::new(Vec::new()));
    let sink_records = Arc::clone(&records);
    let sink: PermissionDecisionSink = Arc::new(move |record| {
        sink_records.lock().expect("records lock").push(record);
    });
    (sink, records)
}

fn checker(rules: Vec<PermissionRule>) -> Arc<parking_lot::RwLock<PermissionChecker>> {
    Arc::new(parking_lot::RwLock::new(PermissionChecker::new(rules)))
}

fn rule(action: PermissionAction) -> PermissionRule {
    PermissionRule {
        permission: Permission::from("bash:execute"),
        pattern: Some("rm".to_string()),
        action,
    }
}

/// One `bash:execute` check for `rm`, scoped to `sink`. `auto_approve` is
/// `Some(false)` (interactive) unless given; the forced checkpoint path is
/// used for prompts so `timeout_secs` applies.
async fn check(
    checker: &Arc<parking_lot::RwLock<PermissionChecker>>,
    event_bus: &Arc<EventBus>,
    session_id: &str,
    auto_approve: Option<bool>,
    checkpoint_forced: bool,
    sink: PermissionDecisionSink,
) -> PermissionAction {
    with_permission_log(
        Some(sink),
        check_permission_with_prompt(
            checker,
            event_bus,
            session_id,
            "bash:execute",
            "rm",
            "Bash",
            auto_approve,
            None,
            checkpoint_forced,
            1,
            false,
            false,
            &std::env::current_dir().expect("cwd"),
        ),
    )
    .await
    .expect("permission check must not error")
}

/// Answer the next prompt for `session_id` with `allowed`.
fn reply(event_bus: &Arc<EventBus>, session_id: &'static str, allowed: bool) {
    let mut rx = event_bus.subscribe();
    let bus = Arc::clone(event_bus);
    tokio::spawn(async move {
        let deadline = tokio::time::Instant::now() + Duration::from_secs(5);
        loop {
            let remaining = deadline.saturating_duration_since(tokio::time::Instant::now());
            match tokio::time::timeout(remaining, rx.recv()).await {
                Ok(Ok(Event::PermissionRequested {
                    session_id: sid,
                    request_id,
                    ..
                })) if sid == session_id => {
                    bus.publish(Event::PermissionReplied {
                        session_id: session_id.to_string(),
                        request_id,
                        allowed,
                        decision: PermissionDecision::Once,
                    });
                    return;
                }
                Ok(Ok(_)) => continue,
                other => panic!("no PermissionRequested for {session_id}: {other:?}"),
            }
        }
    });
}

fn record(principal: Principal, granted: bool) -> PermissionDecisionRecord {
    PermissionDecisionRecord {
        tool: "Bash".to_string(),
        principal,
        boundary: BoundaryTarget::Shell,
        granted,
    }
}

#[tokio::test]
async fn test_permission_log_records_an_operator_grant() {
    let (sink, records) = collector();
    let event_bus = Arc::new(EventBus::new(64));
    reply(&event_bus, "log-grant", true);

    let action = check(
        &checker(vec![]),
        &event_bus,
        "log-grant",
        Some(false),
        true,
        sink,
    )
    .await;

    assert_eq!(action, PermissionAction::Allow);
    assert_eq!(
        *records.lock().unwrap(),
        vec![record(Principal::Operator, true)]
    );
}

#[tokio::test]
async fn test_permission_log_records_an_operator_refusal() {
    let (sink, records) = collector();
    let event_bus = Arc::new(EventBus::new(64));
    reply(&event_bus, "log-refuse", false);

    let action = check(
        &checker(vec![]),
        &event_bus,
        "log-refuse",
        Some(false),
        true,
        sink,
    )
    .await;

    assert_eq!(action, PermissionAction::Deny);
    assert_eq!(
        *records.lock().unwrap(),
        vec![record(Principal::Operator, false)]
    );
}

#[tokio::test]
async fn test_permission_log_records_a_timed_out_prompt_as_a_policy_denial() {
    // Nobody answered, so the safe default (FR-015) decided, not a person.
    let (sink, records) = collector();
    let event_bus = Arc::new(EventBus::new(64));

    let action = check(
        &checker(vec![]),
        &event_bus,
        "log-timeout",
        Some(false),
        true,
        sink,
    )
    .await;

    assert_eq!(action, PermissionAction::Deny);
    assert_eq!(
        *records.lock().unwrap(),
        vec![record(Principal::Policy, false)]
    );
}

#[tokio::test]
async fn test_permission_log_records_a_policy_deny_rule() {
    let (sink, records) = collector();
    let event_bus = Arc::new(EventBus::new(64));

    let action = check(
        &checker(vec![rule(PermissionAction::Deny)]),
        &event_bus,
        "log-deny-rule",
        Some(false),
        false,
        sink,
    )
    .await;

    assert_eq!(action, PermissionAction::Deny);
    assert_eq!(
        *records.lock().unwrap(),
        vec![record(Principal::Policy, false)]
    );
}

#[tokio::test]
async fn test_permission_log_skips_a_rule_allow() {
    let (sink, records) = collector();
    let event_bus = Arc::new(EventBus::new(64));

    let action = check(
        &checker(vec![rule(PermissionAction::Allow)]),
        &event_bus,
        "log-allow-rule",
        Some(false),
        false,
        sink,
    )
    .await;

    assert_eq!(action, PermissionAction::Allow);
    assert!(records.lock().unwrap().is_empty());
}

#[tokio::test]
async fn test_permission_log_skips_auto_approve() {
    let (sink, records) = collector();
    let event_bus = Arc::new(EventBus::new(64));

    let action = check(
        &checker(vec![]),
        &event_bus,
        "log-auto",
        Some(true),
        false,
        sink,
    )
    .await;

    assert_eq!(action, PermissionAction::Allow);
    assert!(records.lock().unwrap().is_empty());
}

#[tokio::test]
async fn test_permission_log_without_a_sink_still_decides() {
    let event_bus = Arc::new(EventBus::new(64));
    let action = with_permission_log(
        None,
        check_permission_with_prompt(
            &checker(vec![rule(PermissionAction::Deny)]),
            &event_bus,
            "log-none",
            "bash:execute",
            "rm",
            "Bash",
            Some(false),
            None,
            false,
            1,
            false,
            false,
            &std::env::current_dir().expect("cwd"),
        ),
    )
    .await
    .expect("permission check must not error");
    assert_eq!(action, PermissionAction::Deny);
}

#[test]
fn test_boundary_for_permission_maps_categories() {
    assert_eq!(
        boundary_for_permission("file:write"),
        BoundaryTarget::FileSystem
    );
    assert_eq!(boundary_for_permission("read"), BoundaryTarget::FileSystem);
    assert_eq!(
        boundary_for_permission("bash:execute"),
        BoundaryTarget::Shell
    );
    assert_eq!(
        boundary_for_permission("shell:execute"),
        BoundaryTarget::Shell
    );
    assert_eq!(
        boundary_for_permission("network:fetch"),
        BoundaryTarget::Network
    );
    assert_eq!(boundary_for_permission("web"), BoundaryTarget::Network);
    assert_eq!(boundary_for_permission("mcp"), BoundaryTarget::Mcp);
    assert_eq!(
        boundary_for_permission("git:write"),
        BoundaryTarget::Other("git:write".to_string())
    );
}

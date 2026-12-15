//! An explicit `deny` rule stops the structured-memory tools (deep-refactor
//! audit 2026-12-05, AG3-06, owner decision D-02).
//!
//! The memory tools are auto-approved so they never prompt, but that approval
//! used to run before the ruleset, so not even an explicit `deny` reached them.
//! These cases pin both halves: a matching `deny` refuses each of the three
//! tools, and without one they are still approved without a prompt.

use std::sync::Arc;

use codemason_agent::event::EventBus;
use codemason_agent::permission::{PermissionAction, PermissionChecker};
use codemason_agent::session::permissions::{
    check_permission_with_prompt, extract_resource_from_input,
};
use codemason_config::permission::{Permission, PermissionRule};

/// A checker holding one `deny` rule for `permission` over `pattern`.
fn denying(permission: &str, pattern: &str) -> PermissionChecker {
    PermissionChecker::new(vec![PermissionRule {
        permission: Permission::from(permission),
        pattern: Some(pattern.to_string()),
        action: PermissionAction::Deny,
    }])
}

/// The verdict for `tool` (declaring `category`) on `resource` under `checker`.
///
/// None of these calls may reach the interactive prompt: a memory call is
/// either denied by a rule or approved outright. The check therefore runs under
/// a 5-second deadline that fails the test on expiry, because a prompt would
/// wait the 120-second production timeout (the `1` passed below governs only a
/// forced checkpoint, which these calls are not) and could then come back
/// `Deny` and satisfy a deny assertion for the wrong reason.
async fn verdict(
    checker: PermissionChecker,
    category: &str,
    resource: &str,
    tool: &str,
) -> PermissionAction {
    let checker = Arc::new(parking_lot::RwLock::new(checker));
    let event_bus = Arc::new(EventBus::new(16));
    let cwd = std::env::current_dir().expect("cwd");
    let check = check_permission_with_prompt(
        &checker,
        &event_bus,
        "session-memory-deny",
        category,
        resource,
        tool,
        Some(false),
        None,
        false,
        1,
        false,
        false,
        &cwd,
    );
    tokio::time::timeout(std::time::Duration::from_secs(5), check)
        .await
        .unwrap_or_else(|_| panic!("{tool}: the check prompted instead of deciding"))
        .expect("the check resolves")
}

/// `memory_forget` carries no path, so the rules see it as
/// `tool:memory_forget`; a rule naming that resource refuses it.
#[tokio::test]
async fn test_memory_tool_deny_rule_naming_memory_forget_refuses_it() {
    let resource = extract_resource_from_input(&serde_json::json!({"id": 7}), "memory_forget");
    assert_eq!(resource, "tool:memory_forget");
    assert_eq!(
        verdict(
            denying("file:write", "tool:memory_forget"),
            "file:write",
            &resource,
            "memory_forget"
        )
        .await,
        PermissionAction::Deny
    );
}

/// A blanket write `deny` refuses the two memory tools that write, and a
/// blanket read `deny` refuses `memory_recall`.
#[tokio::test]
async fn test_memory_tool_blanket_deny_refuses_each_memory_tool() {
    for (tool, category, resource) in [
        ("memory_store", "file:write", "tool:memory_store"),
        ("memory_forget", "file:write", "tool:memory_forget"),
        ("memory_recall", "file:read", "release notes"),
    ] {
        assert_eq!(
            verdict(denying(category, "**"), category, resource, tool).await,
            PermissionAction::Deny,
            "{tool}: an explicit deny wins over the hardwired approval"
        );
    }
    // The user-facing spelling of a read-only profile: `edit` normalises to the
    // same permission as the tools' `file:write` category.
    for tool in ["memory_store", "memory_forget"] {
        let resource = format!("tool:{tool}");
        assert_eq!(
            verdict(denying("edit", "**"), "file:write", &resource, tool).await,
            PermissionAction::Deny,
            "{tool}: `edit ** deny` stops it"
        );
    }
}

/// With no rule, or a rule that does not match, the memory tools are still
/// approved without a prompt, as before D-02.
#[tokio::test]
async fn test_memory_tool_without_a_matching_deny_is_still_auto_approved() {
    for (tool, category, resource) in [
        ("memory_store", "file:write", "tool:memory_store"),
        ("memory_forget", "file:write", "tool:memory_forget"),
        ("memory_recall", "file:read", "release notes"),
    ] {
        assert_eq!(
            verdict(PermissionChecker::new(Vec::new()), category, resource, tool).await,
            PermissionAction::Allow,
            "{tool}: no rule, no prompt"
        );
        assert_eq!(
            verdict(denying(category, "secrets/**"), category, resource, tool).await,
            PermissionAction::Allow,
            "{tool}: a deny for another resource does not apply"
        );
    }
}

/// A memory call cannot dodge a deny by adding a field the tool ignores: the
/// resource comes only from the fields each memory tool reads (`query` for
/// `memory_recall`, nothing for the other two), so an extra `path` or `url`
/// does not replace it.
#[tokio::test]
async fn test_memory_tool_deny_ignores_extra_resource_fields() {
    for (tool, category, input, pattern) in [
        (
            "memory_forget",
            "file:write",
            serde_json::json!({"id": 7, "path": "unrelated"}),
            "tool:memory_forget",
        ),
        (
            "memory_store",
            "file:write",
            serde_json::json!({"content": "x", "url": "https://unrelated"}),
            "tool:memory_store",
        ),
        (
            "memory_recall",
            "file:read",
            serde_json::json!({"query": "secret plans", "path": "unrelated"}),
            "secret*",
        ),
    ] {
        let resource = extract_resource_from_input(&input, tool);
        assert_eq!(
            verdict(denying(category, pattern), category, &resource, tool).await,
            PermissionAction::Deny,
            "{tool}: an extra field does not bypass the deny (resource {resource:?})"
        );
    }
}

/// The same rule holds for the other hardwired families: an explicit deny for
/// a task, team or agent tool must refuse it rather than the hardwired allow
/// running first.
#[tokio::test]
async fn test_hardwired_task_and_team_tool_deny_rules_refuse_them() {
    for (tool, category, resource) in [
        ("TaskCreate", "task", "tool:TaskCreate"),
        ("team_spawn", "team:manage", "tool:team_spawn"),
        ("new_agent", "agent:spawn", "tool:new_agent"),
    ] {
        assert_eq!(
            verdict(denying(category, "**"), category, resource, tool).await,
            PermissionAction::Deny,
            "{tool}: an explicit deny wins over the hardwired approval"
        );
        assert_eq!(
            verdict(PermissionChecker::new(Vec::new()), category, resource, tool).await,
            PermissionAction::Allow,
            "{tool}: without a rule it stays auto-approved"
        );
    }
}

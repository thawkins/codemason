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
/// The prompt window is 1 second, so a call that wrongly reached the prompt
/// would come back denied by its timeout rather than hang; the "no rule" case
/// below asserts `Allow`, which a timeout cannot produce.
async fn verdict(
    checker: PermissionChecker,
    category: &str,
    resource: &str,
    tool: &str,
) -> PermissionAction {
    let checker = Arc::new(parking_lot::RwLock::new(checker));
    let event_bus = Arc::new(EventBus::new(16));
    check_permission_with_prompt(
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
        &std::env::current_dir().expect("cwd"),
    )
    .await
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

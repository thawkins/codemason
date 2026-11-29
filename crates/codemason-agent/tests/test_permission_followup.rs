//! Locking tests for the 2026-11-29 audit pass on the permission layer and the
//! tool-result view (AUD-A-1, AUD-A-3, AUD-A-4).
//!
//! - The automatic sub-agent YOLO scope skips only the prompt: an explicit
//!   policy `Deny` still refuses the call.
//! - Edit's `file_path` and copy/move's `destination` are the permission
//!   resource, so path rules and the directory denylist see the written file.
//! - A tool result that is no longer than the kept head plus tail is sent
//!   whole instead of with its overlap repeated.

use std::sync::Arc;

use codemason_agent::event::EventBus;
use codemason_agent::permission::{PermissionAction, PermissionChecker};
use codemason_agent::session::history::tool_result_content_for_llm;
use codemason_agent::session::permissions::{
    check_permission_with_prompt, extract_resource_from_input,
};
use codemason_config::PermissionRule;
use codemason_config::permission::Permission;
use serde_json::json;

/// An explicit `Deny` rule refuses a sub-agent's write even though the
/// automatic sub-agent scope is set for the call (docs/howtos/permissions.md,
/// "Only the prompt is skipped").
#[tokio::test]
async fn test_subagent_yolo_scope_still_honours_an_explicit_deny() {
    let checker = Arc::new(parking_lot::RwLock::new(PermissionChecker::new(vec![
        PermissionRule {
            permission: Permission::from("file:write"),
            pattern: Some("**/secrets/**".to_string()),
            action: PermissionAction::Deny,
        },
    ])));
    let event_bus = Arc::new(EventBus::new(16));

    let action = check_permission_with_prompt(
        &checker,
        &event_bus,
        "session-subagent",
        "file:write",
        "/nonexistent/project/secrets/key.pem",
        "create",
        Some(false),
        None,
        false,
        1,
        false,
        true,
        &std::env::current_dir().expect("cwd"),
    )
    .await
    .expect("an explicit rule resolves without a prompt");
    assert_eq!(
        action,
        PermissionAction::Deny,
        "the sub-agent scope must not override an explicit Deny rule"
    );
}

/// The file-writing tools name their target `file_path` (Edit) or
/// `destination` (copy/move); both are the resource, not `tool:<name>`.
#[test]
fn test_permission_resource_uses_file_path_and_destination() {
    assert_eq!(
        extract_resource_from_input(
            &json!({"file_path": ".env", "old_string": "a", "new_string": "b"}),
            "Edit"
        ),
        ".env"
    );
    assert_eq!(
        extract_resource_from_input(
            &json!({"source": "a.txt", "destination": "secrets/a.txt"}),
            "move_file"
        ),
        "secrets/a.txt"
    );
    // `path` still wins when present.
    assert_eq!(
        extract_resource_from_input(&json!({"path": "p", "file_path": "f"}), "x"),
        "p"
    );
}

/// 13,000 ASCII characters is past the byte threshold but no longer than the
/// 10,000-char head plus the 4,000-char tail: nothing can be omitted, so the
/// result is sent unchanged rather than with 1,000 characters repeated.
#[test]
fn test_tool_result_between_threshold_and_head_plus_tail_is_sent_whole() {
    let content: String = (0..13_000)
        .map(|i| char::from(b'a' + (i % 26) as u8))
        .collect();
    let out = tool_result_content_for_llm("read", &content, None);
    assert_eq!(&*out, content.as_str());

    // Multi-byte text over the byte threshold but under the char budget.
    let wide = "\u{2500}".repeat(5_000);
    let out = tool_result_content_for_llm("read", &wide, None);
    assert_eq!(&*out, wide.as_str());

    // Past head plus tail it is still truncated.
    let big = "x".repeat(20_000);
    let out = tool_result_content_for_llm("read", &big, None);
    assert!(out.len() < big.len(), "a 20,000-char result is truncated");
}

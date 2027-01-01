//! The permission card of the transcript block model: a pending permission request
//! is a `TranscriptBlock::Permission` carrying its request id, the permission and the
//! first pattern, and it never folds into an activity group.

use codemason_agent::permission::PermissionRequest;
use codemason_app_core::activity::{ActivityGroup, group_activity};
use codemason_app_core::message_blocks::TranscriptBlock;
use codemason_app_core::transcript_prefs::Verbosity;

/// A permission request with `id`, asking for `permission` to do `pattern`.
fn request(id: &str, permission: &str, pattern: &str) -> PermissionRequest {
    PermissionRequest {
        id: id.to_string(),
        session_id: "session-permission".to_string(),
        permission: permission.to_string(),
        patterns: vec![pattern.to_string()],
        metadata: serde_json::json!({ "anchor": "msg-7" }),
        tool_call_id: None,
    }
}

#[test]
fn test_permission_block_carries_request_id_permission_and_first_pattern() {
    let block = TranscriptBlock::permission(&request("perm-1", "file:write", "src/lib.rs"));
    assert_eq!(
        block,
        TranscriptBlock::Permission {
            request_id: "perm-1".to_string(),
            permission: "file:write".to_string(),
            detail: "src/lib.rs".to_string(),
        }
    );
}

#[test]
fn test_permission_block_is_never_folded_into_an_activity_group() {
    let blocks = vec![
        TranscriptBlock::permission(&request("perm-2", "shell", "cargo test")),
        TranscriptBlock::Markdown("done".to_string()),
    ];
    let grouped = group_activity(blocks, Verbosity::Low);
    assert!(
        grouped
            .iter()
            .all(|block| !matches!(block, TranscriptBlock::Activity(ActivityGroup { .. }))),
        "the card must stay visible: {grouped:?}"
    );
    assert!(
        grouped
            .iter()
            .any(|block| matches!(block, TranscriptBlock::Permission { .. }))
    );
}

#[test]
fn test_permission_block_plain_text_names_the_permission() {
    let block = TranscriptBlock::permission(&request("perm-3", "shell", "rm -rf target"));
    assert_eq!(
        block.plain_text(),
        "Permission required: shell\nrm -rf target"
    );
}

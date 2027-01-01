//! The permission card of the transcript block model: a pending permission request
//! is a `TranscriptBlock::Permission` carrying its request id, the permission and the
//! first pattern, and it never folds into an activity group.

use codemason_agent::permission::PermissionRequest;
use codemason_app_core::activity::{ActivityGroup, group_activity};
use codemason_app_core::message_blocks::{PermissionDetails, TranscriptBlock};
use codemason_app_core::permission_preview::PermissionPreview;
use codemason_app_core::transcript_prefs::Verbosity;
use std::path::Path;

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
    let block = TranscriptBlock::permission(
        &request("perm-1", "file:write", "src/lib.rs"),
        Path::new("."),
        1,
    );
    let TranscriptBlock::Permission {
        request_id,
        permission,
        detail,
        ..
    } = block
    else {
        panic!("a permission request is a permission block");
    };
    assert_eq!(
        (request_id.as_str(), permission.as_str(), detail.as_str()),
        ("perm-1", "file:write", "src/lib.rs")
    );
}

#[test]
fn test_permission_block_is_never_folded_into_an_activity_group() {
    let blocks = vec![
        TranscriptBlock::permission(&request("perm-2", "shell", "cargo test"), Path::new("."), 1),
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
    let block = TranscriptBlock::permission(
        &request("perm-3", "shell", "rm -rf target"),
        Path::new("."),
        1,
    );
    assert_eq!(
        block.plain_text(),
        "Permission required: shell\nrm -rf target"
    );
}

#[test]
fn test_permission_details_tell_who_asked_for_what_and_for_how_long() {
    let mut request = request("perm-4", "bash", "cargo");
    request.metadata = serde_json::json!({
        "subagent": "coder",
        "workflow_step": "release / build",
        "created_at": 0,
        "timeout_secs": 30,
        "tool_call": { "name": "bash", "input": { "command": "cargo test" }, "note": "why" },
    });
    let details = PermissionDetails::of(&request, Path::new("."), 2);
    assert_eq!(
        details,
        PermissionDetails {
            subagent: Some("coder".to_string()),
            workflow_step: Some("release / build".to_string()),
            note: Some("why".to_string()),
            preview: Some(PermissionPreview::Command("cargo test".to_string())),
            remaining_secs: 0,
            queued: 2,
        }
    );

    // A request that does not say when it was asked has all of its time.
    request.metadata = serde_json::json!({ "timeout_secs": 30 });
    let details = PermissionDetails::of(&request, Path::new("."), 1);
    assert_eq!(details.remaining_secs, 30);
}

/// What is allowed must read as what runs, so a hidden character of the target shows.
#[test]
fn test_permission_block_writes_out_the_hidden_characters_of_its_target() {
    let asked = request("perm-9", "file:write", "foo\u{202e}txt.rs\u{1b}[2J");
    let block = TranscriptBlock::permission(&asked, Path::new("."), 1);
    assert_eq!(
        block.plain_text(),
        r"Permission required: file:write
foo\u{202e}txt.rs\u{1b}[2J"
    );
}

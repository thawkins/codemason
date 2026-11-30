//! A multi-file edit is checked once per file it writes (AUD-A-3 follow-up).
//!
//! `multi_edit`, `patch` and `apply_patch` can write several files in one
//! call. The permission resource used to be the first path field only, so a
//! rule denying the second file never matched. Each file is now its own
//! resource, the same way each `Bash` sub-command is.

use codemason_agent::permission::{PermissionAction, PermissionChecker};
use codemason_agent::session::permissions::{agent_rules_deny, extract_resources_from_input};
use codemason_config::PermissionRule;
use codemason_config::permission::Permission;
use serde_json::json;

/// A checker that denies writes under any `secrets/` directory.
fn deny_secrets() -> PermissionChecker {
    PermissionChecker::new(vec![PermissionRule {
        permission: Permission::from("file:write"),
        pattern: Some("**/secrets/**".to_string()),
        action: PermissionAction::Deny,
    }])
}

#[test]
fn test_multi_edit_deny_rule_matches_a_later_file() {
    let input = json!({ "edits": [
        { "file_path": "src/a.rs", "old_string": "a", "new_string": "b" },
        { "file_path": "src/secrets/key.rs", "old_string": "a", "new_string": "b" },
    ]});
    assert!(agent_rules_deny(
        &deny_secrets(),
        "file:write",
        "multi_edit",
        &input
    ));
    assert_eq!(
        extract_resources_from_input(&input, "multi_edit"),
        vec!["src/a.rs".to_string(), "src/secrets/key.rs".to_string()]
    );
}

#[test]
fn test_multi_edit_resources_are_distinct_and_accept_the_legacy_path() {
    let input = json!({ "edits": [
        { "file_path": "src/a.rs", "old_string": "a", "new_string": "b" },
        { "path": "src/a.rs", "old_str": "c", "new_str": "d" },
        { "path": "src/b.rs", "old_str": "c", "new_str": "d" },
    ]});
    assert_eq!(
        extract_resources_from_input(&input, "multiedit"),
        vec!["src/a.rs".to_string(), "src/b.rs".to_string()]
    );
}

#[test]
fn test_unified_patch_deny_rule_matches_a_later_file() {
    let patch = "--- a/src/a.rs\n+++ b/src/a.rs\n@@ -1 +1 @@\n-x\n+y\n\
                 --- a/src/secrets/key.rs\n+++ b/src/secrets/key.rs\n@@ -1 +1 @@\n-x\n+y\n";
    let input = json!({ "patch": patch });
    assert!(agent_rules_deny(
        &deny_secrets(),
        "file:write",
        "patch",
        &input
    ));
    assert_eq!(
        extract_resources_from_input(&input, "patch"),
        vec!["src/a.rs".to_string(), "src/secrets/key.rs".to_string()]
    );
}

#[test]
fn test_apply_patch_checks_every_added_updated_and_moved_file() {
    let patch = "*** Begin Patch\n\
                 *** Add File: src/new.rs\n+fn main() {}\n\
                 *** Update File: src/old.rs\n*** Move to: src/secrets/moved.rs\n@@\n-x\n+y\n\
                 *** End Patch\n";
    let input = json!({ "patch": patch });
    assert!(agent_rules_deny(
        &deny_secrets(),
        "file:write",
        "apply_patch",
        &input
    ));
    assert_eq!(
        extract_resources_from_input(&input, "apply_patch"),
        vec![
            "src/new.rs".to_string(),
            "src/old.rs".to_string(),
            "src/secrets/moved.rs".to_string(),
        ]
    );
}

#[test]
fn test_single_path_tools_and_unparsable_patches_keep_one_resource() {
    let edit = json!({ "file_path": "src/a.rs", "old_string": "a", "new_string": "b" });
    assert_eq!(
        extract_resources_from_input(&edit, "Edit"),
        vec!["src/a.rs".to_string()]
    );
    let bad = json!({ "patch": "not a patch" });
    assert_eq!(
        extract_resources_from_input(&bad, "patch"),
        vec!["tool:patch".to_string()]
    );
}

//! Coverage for the permission-engine helpers that previously had no test
//! references: `extract_resource_from_input`, `is_hardwired_auto_approved_tool`
//! and `is_interactive_tool`.

use codemason_agent::session::permissions::{
    extract_resource_from_input_for_test, is_hardwired_auto_approved_tool_for_test,
    is_interactive_tool,
};
use serde_json::json;

#[test]
fn test_extract_resource_prefers_path() {
    let input = json!({ "path": "src/main.rs", "command": "ignored" });
    assert_eq!(
        extract_resource_from_input_for_test(&input, "read"),
        "src/main.rs"
    );
}

#[test]
fn test_extract_resource_falls_back_through_known_keys() {
    assert_eq!(
        extract_resource_from_input_for_test(&json!({ "command": "ls" }), "Bash"),
        "ls"
    );
    assert_eq!(
        extract_resource_from_input_for_test(&json!({ "url": "https://x" }), "webfetch"),
        "https://x"
    );
    assert_eq!(
        extract_resource_from_input_for_test(&json!({ "pattern": "fn main" }), "Grep"),
        "fn main"
    );
    assert_eq!(
        extract_resource_from_input_for_test(&json!({ "query": "rust tui" }), "memory_recall"),
        "rust tui"
    );
}

#[test]
fn test_extract_resource_falls_back_to_tool_name() {
    assert_eq!(
        extract_resource_from_input_for_test(&json!({}), "mystery_tool"),
        "tool:mystery_tool"
    );
    // A non-string path value is ignored, not coerced.
    assert_eq!(
        extract_resource_from_input_for_test(&json!({ "path": 42 }), "read"),
        "tool:read"
    );
}

#[test]
fn test_extract_resource_for_bash_reads_command_not_decoy_path() {
    // Bash executes only `command`; an extra `path` field must not steer the
    // permission check onto a harmless decoy.
    assert_eq!(
        extract_resource_from_input_for_test(
            &json!({ "command": "rm -rf src", "path": "ls" }),
            "Bash"
        ),
        "rm -rf src"
    );
    // Without a command the resource is `tool:Bash`, not the decoy path.
    assert_eq!(
        extract_resource_from_input_for_test(&json!({ "path": "ls" }), "Bash"),
        "tool:Bash"
    );
}

#[test]
fn test_hardwired_auto_approved_covers_expected_families() {
    for tool in [
        "codeindex_search",
        "codeindex_status",
        "team_create",
        "new_agent",
        "agent_complete",
        "TaskList",
        "AskUserQuestion",
        "model_info",
        "codemason_info",
        "tool_info",
        "commands_info",
    ] {
        assert!(
            is_hardwired_auto_approved_tool_for_test(tool),
            "{tool} must be hardwired auto-approved"
        );
    }
}

#[test]
fn test_hardwired_auto_approved_rejects_untrusted_tools() {
    for tool in ["Bash", "Write", "Edit", "rm", "read", "Glob"] {
        assert!(
            !is_hardwired_auto_approved_tool_for_test(tool),
            "{tool} must NOT be hardwired auto-approved"
        );
    }
}

#[test]
fn test_memory_tools_are_hardwired_auto_approved() {
    // The three structured-memory tools write to codemason's own SQLite store,
    // never to the working tree, and they are called *while the agent works*.
    // Left off this list they reached the interactive prompt on every call -
    // which either interrupted the user for a note they would read later or,
    // on the 120-second timeout that counts as denial, silently discarded the
    // memory. That is why memories were almost never written.
    //
    // There is no configuration switch over their availability or their
    // auto-approval: all three are on the list unconditionally.
    let _guard = crate::global_env_lock();
    for tool in ["memory_store", "memory_recall", "memory_forget"] {
        assert!(
            is_hardwired_auto_approved_tool_for_test(tool),
            "{tool} stores codemason's own notes, not the user's files, and must never prompt"
        );
    }
    // An explicit list, not a `memory_` prefix: a future tool with that prefix
    // must be classified on its own merits, not auto-approved by name shape.
    assert!(
        !is_hardwired_auto_approved_tool_for_test("memory_write"),
        "the retired file-block tool must not be auto-approved by name shape"
    );
    assert!(!is_hardwired_auto_approved_tool_for_test("memory_snapshot"));
}

#[test]
fn test_is_interactive_tool_only_ask_user() {
    assert!(is_interactive_tool("AskUserQuestion"));
    assert!(!is_interactive_tool("Bash"));
    assert!(!is_interactive_tool("read"));
    // The retired spelling is not a tool any more, so it is not interactive.
    assert!(!is_interactive_tool("ask_user"));
}

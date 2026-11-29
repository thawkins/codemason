//! CO-19 (O-03): the `deny` rules of `agent.<name>.permission` are enforced.
//!
//! `agent_deny_checker` compiles only the deny rules of the agent's config
//! entry, and `agent_rules_deny` is the check the dispatch pipeline runs
//! before any prompt, auto-approve or YOLO path.

use codemason_agent::session::permissions::{agent_deny_checker, agent_rules_deny};
use serde_json::json;

fn config_with_reviewer_rules(rules: serde_json::Value) -> codemason_config::Config {
    serde_json::from_value(json!({ "agent": { "reviewer": { "permission": rules } } }))
        .expect("config parses")
}

#[test]
fn test_agent_deny_rule_refuses_matching_call() {
    let config = config_with_reviewer_rules(json!([
        { "permission": "edit", "pattern": "**", "action": "deny" }
    ]));
    let rules = agent_deny_checker(&config, "reviewer").expect("deny rules compiled");
    assert!(agent_rules_deny(
        &rules,
        "file:write",
        "Edit",
        &json!({ "path": "src/lib.rs" })
    ));
    // A permission the rules do not name is left to the session checker.
    assert!(!agent_rules_deny(
        &rules,
        "file:read",
        "Read",
        &json!({ "path": "src/lib.rs" })
    ));
}

#[test]
fn test_agent_deny_rule_matches_any_bash_sub_command() {
    let config = config_with_reviewer_rules(json!([
        { "permission": "bash", "pattern": "rm", "action": "deny" }
    ]));
    let rules = agent_deny_checker(&config, "reviewer").expect("deny rules compiled");
    assert!(agent_rules_deny(
        &rules,
        "bash:execute",
        "Bash",
        &json!({ "command": "ls && rm -rf target" })
    ));
    assert!(!agent_rules_deny(
        &rules,
        "bash:execute",
        "Bash",
        &json!({ "command": "ls -la" })
    ));
}

#[test]
fn test_agent_allow_rules_are_not_enforced() {
    let config = config_with_reviewer_rules(json!([
        { "permission": "bash", "pattern": "**", "action": "allow" },
        { "permission": "edit", "pattern": "**", "action": "ask" }
    ]));
    assert!(agent_deny_checker(&config, "reviewer").is_none());
    assert!(agent_deny_checker(&config, "someone-else").is_none());
}

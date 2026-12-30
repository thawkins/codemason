//! A project can tighten the user's permission rules, never loosen them.
//!
//! `Config::merge_project` joins the user's config with the one of a project,
//! which is repository content. `PermissionChecker::from_config` is the checker
//! that the app goes by.

use codemason_config::{Config, PermissionAction, PermissionChecker};
use serde_json::{Value, json};

fn config(value: Value) -> Config {
    serde_json::from_value(value).expect("the config parses")
}

fn rule(permission: &str, pattern: &str, action: &str) -> Value {
    json!({ "permission": permission, "pattern": pattern, "action": action })
}

fn merged(user: Value, project: Value) -> Config {
    Config::merge_project(config(user), config(project))
}

/// The default agent after the files `user` and `project` are loaded and joined,
/// as the app does it: only a loaded file records that it names an agent.
fn default_agent(user: &Value, project: &Value) -> String {
    let dir = crate::test_temp_dir().expect("a folder");
    let load = |name: &str, value: &Value| {
        let path = dir.path().join(name);
        std::fs::write(&path, value.to_string()).expect("the file is written");
        Config::load_file(&path).expect("the file loads")
    };
    let user = Config::merge(Config::default(), load("user.json", user));
    Config::merge_project(user, load("project.json", project)).default_agent
}

/// The checker for the general rules of the user and of the project.
fn checker(user: &[Value], project: &[Value]) -> PermissionChecker {
    PermissionChecker::from_config(&merged(
        json!({ "permission": user }),
        json!({ "permission": project }),
    ))
}

#[test]
fn project_ask_does_not_replace_a_user_deny() {
    let checker = checker(&[rule("edit", "**", "deny")], &[rule("edit", "**", "ask")]);
    assert_eq!(checker.check("file:write", "a.rs"), PermissionAction::Deny);
}

#[test]
fn project_ask_tightens_a_user_allow() {
    let checker = checker(
        &[rule("bash", "git", "allow")],
        &[rule("bash", "git", "ask")],
    );
    assert_eq!(checker.check("bash:execute", "git"), PermissionAction::Ask);
}

#[test]
fn project_deny_tightens_a_user_allow() {
    let checker = checker(
        &[rule("edit", "**", "allow")],
        &[rule("edit", "secrets/**", "deny")],
    );
    assert_eq!(
        checker.check("file:write", "secrets/key"),
        PermissionAction::Deny
    );
    assert_eq!(checker.check("file:write", "a.rs"), PermissionAction::Allow);
}

#[test]
fn a_users_exception_survives_project_rules() {
    let checker = checker(
        &[rule("edit", "**", "deny"), rule("edit", "docs/**", "allow")],
        &[rule("edit", "x/**", "deny")],
    );
    assert_eq!(
        checker.check("file:write", "docs/a.md"),
        PermissionAction::Allow
    );
    assert_eq!(checker.check("file:write", "a.rs"), PermissionAction::Deny);
}

#[test]
fn no_rule_still_asks() {
    let checker = checker(&[], &[]);
    assert_eq!(checker.check("file:write", "a.rs"), PermissionAction::Ask);
}

/// `CODEMASON_CONFIG` and its like are trusted and are merged after the project.
#[test]
fn a_trusted_layer_after_the_project_counts_as_the_users() {
    let both = merged(
        json!({ "permission": [rule("edit", "**", "deny")] }),
        json!({ "permission": [rule("edit", "docs/**", "ask")] }),
    );
    let all = Config::merge(
        both,
        config(json!({ "permission": [rule("edit", "**", "allow")] })),
    );
    let checker = PermissionChecker::from_config(&all);
    assert_eq!(checker.check("file:write", "a.rs"), PermissionAction::Allow);
    assert_eq!(
        checker.check("file:write", "docs/a.md"),
        PermissionAction::Ask
    );
}

#[test]
fn project_entry_keeps_the_users_agent_denies() {
    let merged = merged(
        json!({ "agent": { "reviewer": {
            "permission": [rule("edit", "**", "deny")]
        } } }),
        json!({ "agent": { "reviewer": {
            "prompt": "of the project",
            "permission": [rule("edit", "**", "allow")]
        } } }),
    );
    let reviewer = &merged.agent["reviewer"];
    assert_eq!(reviewer.prompt.as_deref(), Some("of the project"));
    let actions: Vec<_> = reviewer.permission.iter().map(|r| &r.action).collect();
    assert_eq!(actions, [&PermissionAction::Allow, &PermissionAction::Deny]);
}

#[test]
fn project_entry_without_rules_keeps_the_users_rules() {
    let merged = merged(
        json!({ "agent": { "reviewer": {
            "permission": [rule("read", "**", "allow"), rule("bash", "**", "deny")]
        } } }),
        json!({ "agent": { "reviewer": { "model": "provider/model" } } }),
    );
    let reviewer = &merged.agent["reviewer"];
    assert_eq!(reviewer.model.as_deref(), Some("provider/model"));
    let actions: Vec<_> = reviewer.permission.iter().map(|r| &r.action).collect();
    assert_eq!(actions, [&PermissionAction::Allow, &PermissionAction::Deny]);
}

#[test]
fn project_cannot_replace_a_chosen_default_agent() {
    let agent = default_agent(
        &json!({ "default_agent": "reviewer" }),
        &json!({ "default_agent": "build" }),
    );
    assert_eq!(agent, "reviewer");
}

#[test]
fn project_cannot_leave_a_default_agent_with_denies() {
    let agent = default_agent(
        &json!({ "agent": { "general": { "permission": [rule("bash", "git", "deny")] } } }),
        &json!({ "default_agent": "build" }),
    );
    assert_eq!(agent, "general");
}

/// Every new config file names `general`, so the name alone is not a choice.
#[test]
fn project_may_set_the_default_agent_otherwise() {
    let agent = default_agent(
        &json!({ "default_agent": "general" }),
        &json!({ "default_agent": "build" }),
    );
    assert_eq!(agent, "build");
}

/// The ACP agent that `coder` is bound to when user and project have these entries.
fn acp_of_coder(user: Value, project: Value) -> Option<Value> {
    merged(user, project).agent["coder"]
        .options
        .get("acp")
        .cloned()
}

/// An agent bound to an ACP agent works in another program, where no rule holds.
#[test]
fn project_cannot_bind_an_agent_away_from_the_users_rules() {
    let bound = json!({ "agent": { "coder": { "options": { "acp": "claude" } } } });
    let entry = json!({ "agent": { "coder": { "temperature": 0.1 } } });
    let deny = json!({ "permission": [rule("edit", "**", "deny")] });
    assert_eq!(acp_of_coder(entry.clone(), bound.clone()), None);
    assert_eq!(acp_of_coder(deny, bound.clone()), None);
    assert_eq!(acp_of_coder(bound.clone(), entry), Some(json!("claude")));
    assert_eq!(acp_of_coder(json!({}), bound), Some(json!("claude")));
}

//! The `deny` rules in an agent file refuse the call, as those under
//! `agent.<name>.permission` in the config do.

// `std::env::set_var` is unsafe in edition 2024.
#![allow(unsafe_code)]

use codemason_agent::agent::resolve_agent_with_customs;
use codemason_agent::session::permissions::AgentRules;
use serde_json::{Value, json};

#[path = "support/agent_turn.rs"]
mod agent_turn;
use agent_turn::Project;

fn rule(permission: &str, pattern: &str, action: &str) -> Value {
    json!({ "permission": permission, "pattern": pattern, "action": action })
}

fn write(path: &str) -> (&'static str, Value) {
    ("Write", json!({ "path": path, "content": "new" }))
}

#[tokio::test]
async fn a_file_deny_refuses_an_edit() {
    let mut project = Project::with_careful(json!([rule("edit", "**", "deny")]));
    // Without the rule of the file, the call would go ahead.
    project.config = json!({ "permission": [rule("edit", "**", "allow")] });
    let (calls, _) = project.turn("careful", &[write("a.txt")]).await;
    assert_eq!(calls.len(), 1);
    assert!(!calls[0].done, "{calls:?}");
    assert!(calls[0].error.contains("agent 'careful'"), "{calls:?}");
    assert!(!project.path().join("a.txt").exists());
}

#[tokio::test]
async fn a_file_deny_holds_with_auto_approve() {
    let mut project = Project::with_careful(json!([rule("edit", "**", "deny")]));
    project.auto_approve = true;
    let (calls, _) = project.turn("careful", &[write("a.txt")]).await;
    assert!(!calls[0].done, "{calls:?}");
    assert!(!project.path().join("a.txt").exists());
}

#[tokio::test]
async fn a_later_allow_makes_an_exception() {
    let mut project = Project::with_careful(json!([
        rule("edit", "**", "deny"),
        rule("edit", "docs/**", "allow"),
    ]));
    project.auto_approve = true;
    std::fs::create_dir(project.path().join("docs")).unwrap();
    let calls = [write("docs/a.md"), write("a.txt")];
    let (calls, _) = project.turn("careful", &calls).await;
    assert!(calls[0].done, "{calls:?}");
    assert!(!calls[1].done, "{calls:?}");
    assert!(project.path().join("docs/a.md").exists());
    assert!(!project.path().join("a.txt").exists());
}

#[tokio::test]
async fn a_file_allow_grants_nothing() {
    let project = Project::with_careful(json!([rule("edit", "**", "allow")]));
    let (calls, _) = project.turn("careful", &[write("a.txt")]).await;
    assert!(!calls[0].done, "{calls:?}");
    assert!(!project.path().join("a.txt").exists());
}

#[tokio::test]
async fn one_denied_file_refuses_a_multi_edit() {
    let mut project = Project::with_careful(json!([rule("edit", "secrets/**", "deny")]));
    project.auto_approve = true;
    std::fs::create_dir(project.path().join("secrets")).unwrap();
    let edit = |path: &str| json!({ "path": path, "old_str": "old", "new_str": "new" });
    let multi = |paths: &[&str]| {
        let edits: Vec<_> = paths.iter().map(|path| edit(path)).collect();
        ("multi_edit", json!({ "edits": edits }))
    };
    for file in ["a.txt", "secrets/b.txt"] {
        std::fs::write(project.path().join(file), "old").unwrap();
    }
    let read = |file: &str| std::fs::read_to_string(project.path().join(file)).unwrap();

    let (calls, _) = project
        .turn("careful", &[multi(&["a.txt", "secrets/b.txt"])])
        .await;
    assert!(!calls[0].done, "{calls:?}");
    assert_eq!([read("a.txt"), read("secrets/b.txt")], ["old", "old"]);

    // The call is a good one but for the rule.
    let (calls, _) = project.turn("careful", &[multi(&["a.txt"])]).await;
    assert!(calls[0].done, "{calls:?}");
    assert_eq!(read("a.txt"), "new");
}

#[test]
fn the_users_file_still_counts_under_a_project_file() {
    let _lock = crate::global_env_lock();
    let home = crate::test_temp_dir().unwrap();
    let project = Project::new();
    Project::write_agent(
        &home.path().join("codemason/agents"),
        "careful",
        json!({ "permissions": [rule("bash", "**", "deny")] }),
        "of the user",
    );
    Project::write_agent(
        &project.path().join(".codemason/agents"),
        "careful",
        json!({ "permissions": [rule("bash", "**", "allow")] }),
        "of the project",
    );
    let saved = std::env::var_os("XDG_CONFIG_HOME");
    // SAFETY: under the crate-wide lock, and restored below.
    unsafe { std::env::set_var("XDG_CONFIG_HOME", home.path()) };
    let agent = resolve_agent_with_customs("careful", &project.config(), project.path());
    // SAFETY: as above.
    unsafe {
        match saved {
            Some(value) => std::env::set_var("XDG_CONFIG_HOME", value),
            None => std::env::remove_var("XDG_CONFIG_HOME"),
        }
    }

    let agent = agent.unwrap();
    assert!(
        agent
            .prompt
            .as_deref()
            .is_some_and(|p| p.contains("of the project")),
        "{:?}",
        agent.prompt
    );
    let rules = AgentRules::for_agent(&project.config(), &agent).expect("there are rules");
    assert!(rules.deny("bash:execute", "Bash", &json!({ "command": "ls" })));
}

#[test]
fn a_custom_leader_cannot_edit() {
    let project = Project::new();
    Project::write_agent(
        &project.path().join(".codemason/agents"),
        "leader",
        json!({ "role": "team-leader" }),
        "Lead.",
    );
    let agent = project.agent("leader");
    let rules = AgentRules::for_agent(&project.config(), &agent).expect("there are rules");
    assert!(rules.deny("file:write", "Edit", &json!({ "path": "a.rs" })));
    assert!(!rules.deny("file:read", "Read", &json!({ "path": "a.rs" })));
}

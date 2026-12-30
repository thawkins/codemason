//! Permission rules judge the file that a call touches, not how the model wrote
//! its path.

use std::path::Path;
use std::sync::Arc;

use codemason_agent::event::{Event, EventBus};
use codemason_agent::permission::{PermissionAction, PermissionChecker, PermissionDecision};
use codemason_agent::session::permissions::{AgentRules, check_permission_with_prompt};
use parking_lot::RwLock;
use serde_json::{Value, json};

/// A project with the files `secrets/key`, `docs/a.md` and `src/main.rs`.
fn project() -> tempfile::TempDir {
    // Without `..`: a rule with the absolute path is made from it.
    let workspace = Path::new(env!("CARGO_MANIFEST_DIR")).ancestors().nth(2);
    let scratch = workspace.unwrap().join("target/temp");
    std::fs::create_dir_all(&scratch).unwrap();
    let dir = tempfile::tempdir_in(scratch).unwrap();
    for file in ["secrets/key", "docs/a.md", "src/main.rs"] {
        let path = dir.path().join(file);
        std::fs::create_dir_all(path.parent().unwrap()).unwrap();
        std::fs::write(path, "text").unwrap();
    }
    dir
}

fn rule(permission: &str, pattern: &str, action: &str) -> Value {
    json!({ "permission": permission, "pattern": pattern, "action": action })
}

/// Whether an agent with the rule `deny <permission> <pattern>` is refused.
fn refused(dir: &Path, permission: &str, pattern: &str, tool: &str, input: &Value) -> bool {
    let config = serde_json::from_value(json!({ "agent": { "general": {
        "permission": [rule(permission, pattern, "deny")]
    } } }))
    .unwrap();
    let agent =
        codemason_agent::agent::resolve_agent_with_customs("general", &config, dir).unwrap();
    let rules = AgentRules::for_agent(&config, &agent, dir).expect("there are rules");
    let reads = ["read", "diff_files"].contains(&tool);
    let category = if reads { "file:read" } else { "file:write" };
    rules.deny(category, tool, input)
}

/// What the general rules say about `path`; `None` if they ask.
async fn general(
    checker: &Arc<RwLock<PermissionChecker>>,
    bus: &Arc<EventBus>,
    dir: &Path,
    path: &str,
) -> Option<PermissionAction> {
    let check = check_permission_with_prompt(
        checker,
        bus,
        "s",
        "file:write",
        path,
        "create",
        Some(false),
        None,
        false,
        120,
        false,
        false,
        dir,
    );
    let wait = std::time::Duration::from_millis(500);
    let answer = tokio::time::timeout(wait, check).await.ok()?;
    Some(answer.unwrap())
}

fn checker(rules: Value) -> Arc<RwLock<PermissionChecker>> {
    let rules = serde_json::from_value(rules).unwrap();
    Arc::new(RwLock::new(PermissionChecker::new(rules)))
}

#[test]
fn each_spelling_of_a_denied_path_is_refused() {
    let project = project();
    let dir = project.path();
    let absolute = dir.join("secrets/key").display().to_string();
    for path in [
        "secrets/key",
        "./secrets/key",
        "docs/../secrets/key",
        "docs/../secrets/new/file",
        "secrets//key",
        "secrets",
        absolute.as_str(),
    ] {
        let input = json!({ "path": path });
        assert!(refused(dir, "read", "secrets/**", "read", &input), "{path}");
        assert!(refused(dir, "edit", "secrets/**", "rm", &input), "{path}");
        let pattern = format!("{}/secrets/**", dir.display());
        assert!(refused(dir, "edit", &pattern, "rm", &input), "{path}");
    }
    for path in ["docs/a.md", "secrets/../docs/a.md", "secrets.txt"] {
        let input = json!({ "path": path });
        assert!(!refused(dir, "edit", "secrets/**", "rm", &input), "{path}");
    }
}

#[cfg(unix)]
#[test]
fn a_symlink_is_judged_at_both_ends() {
    use std::os::unix::fs::symlink;
    let project = project();
    let dir = project.path();
    std::fs::create_dir(dir.join("secrets/deep")).unwrap();
    symlink("../secrets", dir.join("docs/link")).unwrap();
    symlink("../secrets/deep", dir.join("docs/deep")).unwrap();
    symlink("../secrets/new", dir.join("docs/dangling")).unwrap();
    symlink("loop", dir.join("docs/loop")).unwrap();
    symlink("../docs/a.md", dir.join("secrets/public")).unwrap();
    for path in [
        "docs/link/key",
        "docs/link/new",
        // The system follows the link before it goes up.
        "docs/deep/../key",
        "docs/deep/../new",
        "docs/dangling",
        "secrets/public",
    ] {
        let input = json!({ "path": path });
        assert!(
            refused(dir, "edit", "secrets/**", "create", &input),
            "{path}"
        );
    }
    let input = json!({ "path": "docs/loop" });
    assert!(!refused(dir, "edit", "secrets/**", "create", &input));
}

#[test]
fn every_file_of_a_call_is_judged() {
    let project = project();
    let dir = project.path();
    let out = json!({ "source": "secrets/key", "destination": "docs/key" });
    let decoy = json!({ "path": "docs/a", "source": "docs/a.md", "destination": "secrets/a" });
    assert!(refused(dir, "edit", "secrets/**", "move_file", &out));
    assert!(refused(dir, "read", "secrets/**", "copy_file", &out));
    assert!(!refused(dir, "edit", "secrets/**", "copy_file", &out));
    for tool in ["move_file", "copy_file"] {
        assert!(refused(dir, "edit", "secrets/**", tool, &decoy), "{tool}");
    }
    for input in [
        json!({ "path": "docs/a.md", "file_path": "secrets/key" }),
        json!({ "path": null, "file_path": "secrets/key" }),
        json!({ "path": "secrets/key", "file_path": "docs/a.md" }),
    ] {
        assert!(
            refused(dir, "edit", "secrets/**", "Edit", &input),
            "{input}"
        );
    }
    for input in [
        json!({ "path_a": "secrets/key", "text_b": "" }),
        json!({ "path_a": "docs/a.md", "path_b": "secrets/key" }),
    ] {
        assert!(
            refused(dir, "read", "secrets/**", "diff_files", &input),
            "{input}"
        );
    }
}

#[tokio::test]
async fn the_general_rules_go_by_the_file() {
    let project = project();
    let bus = Arc::new(EventBus::new(16));
    let rules = checker(json!([
        rule("edit", "**", "deny"),
        rule("edit", "docs/**", "allow")
    ]));
    let absolute = project.path().join("docs/new.md").display().to_string();
    for (path, expected) in [
        ("docs/new.md", PermissionAction::Allow),
        ("./docs/new.md", PermissionAction::Allow),
        (absolute.as_str(), PermissionAction::Allow),
        ("docs/../src/main.rs", PermissionAction::Deny),
        ("src/../docs/new.md", PermissionAction::Allow),
    ] {
        let answer = general(&rules, &bus, project.path(), path).await;
        assert_eq!(answer, Some(expected), "{path}");
    }
}

#[tokio::test]
async fn the_folder_lists_go_by_the_file() {
    let project = project();
    let bus = Arc::new(EventBus::new(16));
    let config = serde_json::from_value(json!({
        "dirs": { "allowlist": ["docs/**"], "denylist": ["secrets/**"] }
    }))
    .unwrap();
    let rules = Arc::new(RwLock::new(PermissionChecker::for_config(&config)));
    for (path, expected) in [
        ("./docs/new.md", Some(PermissionAction::Allow)),
        ("docs/../secrets/key", Some(PermissionAction::Deny)),
        ("docs/../src/main.rs", None),
    ] {
        let answer = general(&rules, &bus, project.path(), path).await;
        assert_eq!(answer, expected, "{path}");
    }
}

#[tokio::test]
async fn always_holds_for_the_file_and_no_other() {
    let project = project();
    let bus = Arc::new(EventBus::new(16));
    let rules = checker(json!([]));
    let mut events = bus.subscribe();
    let replier = Arc::clone(&bus);
    let reply = tokio::spawn(async move {
        loop {
            if let Event::PermissionRequested { request_id, .. } = events.recv().await.unwrap() {
                replier.publish(Event::PermissionReplied {
                    session_id: "s".to_string(),
                    request_id,
                    allowed: true,
                    decision: PermissionDecision::Always,
                });
                return;
            }
        }
    });
    let allowed = Some(PermissionAction::Allow);
    let path = "docs/../src/main.rs";
    assert_eq!(general(&rules, &bus, project.path(), path).await, allowed);
    reply.await.unwrap();
    for (path, expected) in [
        ("src/main.rs", allowed.clone()),
        ("./src/main.rs", allowed),
        ("docs/a.md", None),
    ] {
        let answer = general(&rules, &bus, project.path(), path).await;
        assert_eq!(answer, expected, "{path}");
    }
}

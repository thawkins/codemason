//! The system prompt of a session whose tools run in a sandbox describes the
//! sandbox, not the project folder on the user's computer.

use std::path::Path;
use std::sync::Arc;

use codemason_agent::agent::{
    AgentInfo, build_system_prompt_with_storage_and_memory_and_config as build,
};
use codemason_config::Config;

const HOST: &str = "/home/someone/secret-project";

/// The prompt for `config`, by an agent whose own prompt is `own`.
fn prompt(own: &str, config: &str) -> String {
    let config: Config = serde_json::from_str(config).expect("config");
    let mut agent = AgentInfo::new("general", "General-purpose agent");
    agent.prompt = Some(Arc::from(own));
    build(
        &agent,
        Path::new(HOST),
        "src/host_only.rs",
        None,
        Some("M src/host_changed.rs"),
        Some("the readme"),
        Some("the project rules"),
        None,
        None,
        Some(""),
        Some(&config),
    )
}

fn assert_describes_sandbox(prompt: &str, folder: &str) {
    assert!(prompt.contains(folder), "{folder} is missing");
    assert!(prompt.contains("starts empty"));
    for host_only in [HOST, "host_only.rs", "host_changed.rs"] {
        assert!(!prompt.contains(host_only), "{host_only} is not there");
    }
    // What holds for the project wherever its tools run.
    assert!(prompt.contains("the project rules"));
    assert!(prompt.contains("the readme"));
}

#[test]
fn a_sandbox_session_is_told_about_the_sandbox() {
    for kind in ["docker", "podman", "kubernetes"] {
        let config = format!(
            r#"{{"execution_backend": "{kind}",
                "backends": [{{"id": "b", "kind": "{kind}", "image": "alpine"}}]}}"#
        );
        assert_describes_sandbox(
            &prompt("Hello.", &config),
            "You are operating in: /projects\n",
        );
    }
}

#[test]
fn the_folder_is_the_configured_one() {
    let config = r#"{"execution_backend": "b",
        "backends": [{"id": "b", "kind": "podman", "image": "alpine", "workspace": "/work"}]}"#;
    assert_describes_sandbox(&prompt("Hello.", config), "You are operating in: /work\n");
}

#[test]
fn a_prompt_that_embeds_the_project_gets_the_sandbox_too() {
    let config = r#"{"execution_backend": "docker"}"#;
    let own = "In {{WORKING_DIR}} with [{{FILE_TREE}}] and [{{GIT_STATUS}}].";
    let prompt = prompt(own, config);
    assert!(prompt.contains("In /projects with [] and []."));
    assert_describes_sandbox(&prompt, "/projects");
}

#[test]
fn a_session_on_the_host_or_a_remote_server_is_unchanged() {
    for config in ["{}", r#"{"execution_backend": "remote"}"#] {
        let prompt = prompt("Hello.", config);
        assert!(prompt.contains(&format!("You are operating in: {HOST}\n")));
        assert!(prompt.contains("host_only.rs") && prompt.contains("host_changed.rs"));
        assert!(!prompt.contains("## Sandbox"));
    }
}

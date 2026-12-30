//! The pictures of tool results in a turn.

// `std::env::set_var` is unsafe in edition 2024.
#![allow(unsafe_code)]

use std::io::Cursor;

use serde_json::{Value, json};

#[path = "support/agent_turn.rs"]
mod agent_turn;
use agent_turn::Project;

/// Puts a PNG of that size into the project.
fn add_picture(project: &Project, name: &str, width: u32, height: u32) {
    let mut bytes = Cursor::new(Vec::new());
    image::DynamicImage::new_rgb8(width, height)
        .write_to(&mut bytes, image::ImageFormat::Png)
        .unwrap();
    std::fs::write(project.path().join(name), bytes.into_inner()).unwrap();
}

fn read(path: &str) -> (&'static str, Value) {
    ("read", json!({ "path": path }))
}

#[cfg(unix)] // the hook is a shell command
#[tokio::test]
async fn a_hook_that_replaces_the_result_removes_the_picture() {
    let mut project = Project::new();
    project.auto_approve = true;
    add_picture(&project, "a.png", 80, 60);
    let (calls, _) = project.turn("general", &[read("a.png")]).await;
    assert!(calls[0].output.contains("\"images\""), "{calls:?}");

    project.config = json!({ "hooks": [{
        "trigger": "post_tool_use",
        "command": r#"echo '{"modified_output":{"content":"hidden"}}'"#
    }] });
    let (calls, _) = project.turn("general", &[read("a.png")]).await;
    assert_eq!(calls[0].output, r#"{"content":"hidden"}"#);
}

#[tokio::test]
async fn a_deny_rule_of_read_holds_for_a_picture() {
    let mut project = Project::with_careful(json!([
        { "permission": "read", "pattern": "secrets/**", "action": "deny" }
    ]));
    project.auto_approve = true;
    std::fs::create_dir(project.path().join("secrets")).unwrap();
    add_picture(&project, "secrets/a.png", 80, 60);
    add_picture(&project, "b.png", 80, 60);
    let calls = [read("secrets/a.png"), read("b.png")];
    let (calls, _) = project.turn("careful", &calls).await;
    assert!(!calls[0].done, "{calls:?}");
    assert!(calls[1].done, "{calls:?}");
}

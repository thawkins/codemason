//! What a person is told when a scheduled job that runs a Team step is made: the
//! blueprint, where it was found, its teammates and the tools it calls.

#![allow(unsafe_code)]
// The lock of the environment is held across the async test bodies on purpose.
#![allow(clippy::await_holding_lock)]
// The fixture owns the lock guard, so its futures stay on the test thread.
#![allow(clippy::future_not_send)]

#[path = "workflow_support/mod.rs"]
mod workflow_support;

use serde_json::{Value, json};
use workflow_support::Fixture;

/// A workflow with one Team step that runs the blueprint `pair`.
fn team_flow() -> Value {
    json!({
        "version": 2,
        "name": "team-flow",
        "steps": { "team": {
            "type": "team", "blueprint": "pair", "context": "Look at the parser.",
        }},
        "links": [],
    })
}

/// Writes the blueprint `pair` into the project, with `tool` as the second entry.
fn blueprint(fixture: &Fixture, tool: &str) {
    let dir = fixture.temp.path().join(".codemason/blueprints/teams/pair");
    std::fs::create_dir_all(&dir).expect("blueprint folder");
    let spawns = json!([
        { "tool": "team_spawn", "args": {
            "teammate_name": "al", "agent_type": "general", "prompt": "Look.",
        }},
        { "tool": tool, "args": { "command": "ls" } },
    ]);
    std::fs::write(dir.join("task-seed.json"), "[]").expect("tasks");
    std::fs::write(dir.join("spawn-prompts.json"), spawns.to_string()).expect("spawns");
}

/// The answer to making a job that runs `team-flow` every day.
async fn answer(fixture: &mut Fixture) -> String {
    fixture
        .run("/scheduled add --workflow team-flow nightly every 1d")
        .await
}

#[tokio::test]
async fn the_job_says_what_the_team_step_runs() {
    let mut fixture = Fixture::new();
    fixture.save(&team_flow());
    blueprint(&fixture, "team_task_create");
    let told = answer(&mut fixture).await;
    assert!(told.contains("team of blueprint `pair`"), "{told}");
    assert!(told.contains("found in"), "{told}");
    assert!(told.contains("teammate `al`, agent `general`"), "{told}");
    assert!(!told.contains("allow rule"), "{told}");
}

#[tokio::test]
async fn the_job_says_that_another_tool_needs_an_allow_rule() {
    let mut fixture = Fixture::new();
    fixture.save(&team_flow());
    blueprint(&fixture, "Bash");
    let told = answer(&mut fixture).await;
    assert!(told.contains("`Bash`"), "{told}");
    assert!(told.contains("allow rule"), "{told}");
}

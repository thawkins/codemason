//! Loading a workflow with a Team step, which reads the blueprint.

use std::path::Path;

use codemason_agent::Config;
use codemason_agent::scheduled::load_job_workflow;
use codemason_agent::storage::Storage;
use codemason_agent::team::blueprint::Blueprint;
use codemason_agent::workflow::steps::PromptMode;
use codemason_agent::workflow::{LoadedWorkflow, WorkflowError, load_workflow};
use serde_json::{Value, json};

#[path = "support/workflow_world.rs"]
mod workflow_world;
use workflow_world::*;

/// Writes the blueprint `review` below `folder`.
fn write_blueprint(folder: &Path, spawns: &Value, tasks: &Value) {
    let dir = folder.join(".codemason/blueprints/teams/review");
    std::fs::create_dir_all(&dir).unwrap();
    std::fs::write(dir.join("spawn-prompts.json"), spawns.to_string()).unwrap();
    std::fs::write(dir.join("task-seed.json"), tasks.to_string()).unwrap();
}

fn mate(name: &str, agent: &str) -> Value {
    json!({"tool": "team_spawn", "args": {
        "teammate_name": name, "agent_type": agent, "prompt": "Look"}})
}

/// The workflow `flow` with the step `team` of the blueprint `review`.
fn team_flow() -> Value {
    let step = json!({"type": "team", "blueprint": "review", "context": "This change"});
    let mut workflow = flow(json!({ "team": step }), json!([]));
    workflow["version"] = json!(2);
    workflow
}

fn load_in(folder: &Path, workflow: &Value) -> Result<LoadedWorkflow, WorkflowError> {
    let dir = folder.join(".codemason/workflows");
    std::fs::create_dir_all(&dir).unwrap();
    std::fs::write(dir.join("flow.json"), workflow.to_string()).unwrap();
    load_workflow("flow", folder, &Config::default())
}

/// The one error of loading a workflow with this blueprint. It names the step.
fn error_with(spawns: &Value, tasks: &Value) -> String {
    let dir = folder();
    write_blueprint(dir.path(), spawns, tasks);
    error_of(load_in(dir.path(), &team_flow()))
}

fn error_of(loaded: Result<LoadedWorkflow, WorkflowError>) -> String {
    let Err(WorkflowError::Invalid(issues)) = loaded else {
        panic!("{loaded:?}");
    };
    assert_eq!(issues.len(), 1, "{issues:?}");
    assert_eq!(issues[0].step.as_deref(), Some("team"));
    issues[0].message.clone()
}

/// The warnings of loading a workflow with this blueprint.
fn warnings_with(spawns: &Value, tasks: &Value) -> Vec<String> {
    let dir = folder();
    write_blueprint(dir.path(), spawns, tasks);
    let loaded = load_in(dir.path(), &team_flow()).unwrap();
    let warnings = loaded.warnings.into_iter();
    warnings.map(|issue| issue.message).collect()
}

#[test]
fn an_unknown_blueprint_names_where_it_looked() {
    let dir = folder();
    let error = error_of(load_in(dir.path(), &team_flow()));
    assert!(error.contains("`review` was not found"), "{error}");
    let looked = dir.path().join(".codemason/blueprints/teams");
    assert!(error.contains(&looked.display().to_string()), "{error}");
}

#[test]
fn a_broken_blueprint_is_an_error_of_the_step() {
    let error = error_with(&json!({}), &json!([]));
    assert!(error.contains("spawn-prompts.json"), "{error}");
}

#[test]
fn an_unknown_agent_of_a_teammate_is_an_error() {
    let spawns = json!([mate("one", "general"), mate("two", "nobody")]);
    let error = error_with(&spawns, &json!([]));
    assert!(
        error.contains("`two`") && error.contains("`nobody`"),
        "{error}"
    );
}

#[test]
fn a_blueprint_without_teammates_gives_a_warning() {
    let warnings = warnings_with(&json!([]), &json!([{"title": "T"}]));
    assert_eq!(warnings.len(), 1, "{warnings:?}");
    assert!(warnings[0].contains("lists no teammates"), "{warnings:?}");
}

#[test]
fn another_tool_in_a_blueprint_gives_a_warning_that_names_it() {
    let tasks = json!([{"tool": "Bash", "args": {"command": "ls"}}]);
    let warnings = warnings_with(&json!([mate("one", "general")]), &tasks);
    assert_eq!(warnings.len(), 1, "{warnings:?}");
    assert!(warnings[0].contains("`Bash`"), "{warnings:?}");
    assert!(warnings[0].contains("allow rule"), "{warnings:?}");
}

#[test]
fn a_usual_blueprint_gives_no_warning() {
    let warnings = warnings_with(&json!([mate("one", "general")]), &json!([]));
    assert_eq!(warnings, Vec::<String>::new());
}

/// The leader takes a start as well.
#[test]
fn more_teammates_than_agent_starts_is_an_error() {
    let dir = folder();
    let two = json!([mate("one", "general"), mate("two", "general")]);
    write_blueprint(dir.path(), &two, &json!([]));
    let mut workflow = team_flow();
    workflow["limits"] = json!({"agent_starts": 3});
    assert!(load_in(dir.path(), &workflow).is_ok());
    workflow["limits"] = json!({"agent_starts": 2});
    let error = error_of(load_in(dir.path(), &workflow));
    assert!(error.contains("starts 3 agents"), "{error}");
}

#[tokio::test]
async fn the_run_gets_the_blueprint_that_was_loaded() {
    let w = world(Vec::new());
    write_blueprint(w.dir.path(), &json!([mate("first", "general")]), &json!([]));
    w.save(&team_flow());
    let loaded = w.service.load("flow").unwrap();
    let names = |blueprint: &Blueprint| -> Vec<String> {
        let teammates = blueprint.teammates().into_iter();
        teammates.map(|mate| mate.name).collect()
    };
    assert_eq!(names(&loaded.blueprints["review"]), ["first"]);

    write_blueprint(
        w.dir.path(),
        &json!([mate("second", "general")]),
        &json!([]),
    );
    let handle = w
        .service
        .start(&loaded, Default::default(), None, PromptMode::Never)
        .await
        .unwrap();
    let stored = w.run(&handle.run_id).blueprints_json.expect("stored");
    let stored: std::collections::BTreeMap<String, Blueprint> =
        serde_json::from_str(&stored).unwrap();
    assert_eq!(stored, loaded.blueprints);
    handle.wait().await;
}

#[test]
fn a_job_reads_the_blueprints_and_agents_of_its_own_folder() {
    let dir = folder();
    write_blueprint(dir.path(), &json!([mate("one", "here")]), &json!([]));
    let error = error_of(load_in(dir.path(), &team_flow()));
    assert!(error.contains("`here`"), "{error}");

    let config = json!({"agent": {"here": {}}});
    std::fs::write(
        dir.path().join(".codemason/codemason.json"),
        config.to_string(),
    )
    .unwrap();
    let loaded = load_job_workflow("flow", dir.path()).unwrap();
    assert_eq!(loaded.blueprints["review"].teammates()[0].agent, "here");
}

#[tokio::test]
async fn models_of_teammates_without_a_price_are_named() {
    let w = world(Vec::new());
    let mut own = mate("own", "general");
    own["args"]["model"] = json!("some/new-own");
    let spawns = json!([own, mate("other", "general")]);
    write_blueprint(w.dir.path(), &spawns, &json!([]));
    let mut workflow = team_flow();
    workflow["steps"]["team"]["model"] = json!("some/new-step");
    w.save(&workflow);
    let loaded = w.service.load("flow").unwrap();
    assert_eq!(w.service.unpriced_in(&loaded), ["new-own", "new-step"]);
    // Without its teammates it is the leader's.
    write_blueprint(w.dir.path(), &json!([]), &json!([]));
    let loaded = w.service.load("flow").unwrap();
    assert_eq!(w.service.unpriced_in(&loaded), ["new-step"]);
}

#[tokio::test]
async fn without_a_team_no_blueprint_is_read() {
    let storage = std::sync::Arc::new(Storage::open_in_memory().unwrap());
    let w = open(folder(), scripted(Vec::new()), storage, 4);
    // One that could not be used.
    write_blueprint(w.dir.path(), &json!({}), &json!({}));
    let handle = w
        .start(&flow(json!({ "make": command("true") }), json!([])))
        .await;
    assert_eq!(w.run(&handle.run_id).blueprints_json, None);
    handle.wait().await;
}

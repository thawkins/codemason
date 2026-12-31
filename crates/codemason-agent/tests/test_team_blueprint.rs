//! Finding and reading team blueprints.

use std::fs;
use std::path::{Path, PathBuf};

use codemason_agent::team::blueprint::{self, Blueprint, BlueprintPlace};
use serde_json::{Value, json};
use tempfile::TempDir;

/// Writes a blueprint below `folder` and returns its own folder.
fn write(folder: &Path, name: &str, spawns: &Value, tasks: &Value) -> PathBuf {
    let dir = folder.join(".codemason/blueprints/teams").join(name);
    fs::create_dir_all(&dir).expect("blueprint folder");
    fs::write(dir.join("spawn-prompts.json"), spawns.to_string()).expect("spawns");
    fs::write(dir.join("task-seed.json"), tasks.to_string()).expect("tasks");
    fs::write(dir.join("README.md"), "# Read me").expect("readme");
    dir
}

fn place(folder: &Path, name: &str) -> BlueprintPlace {
    blueprint::find(folder, name).expect("found")
}

fn spawn(name: &str) -> Value {
    json!({"tool": "team_spawn", "args": {"teammate_name": name, "prompt": "Look"}})
}

/// A blueprint `b` with these entries, as read.
fn read(spawns: &Value, tasks: &Value) -> Result<Blueprint, String> {
    let dir = TempDir::new().expect("temp dir");
    write(dir.path(), "b", spawns, tasks);
    blueprint::read(&place(dir.path(), "b")).map_err(|e| e.to_string())
}

#[test]
fn a_blueprint_of_a_folder_above_is_listed_and_found() {
    let dir = TempDir::new().expect("temp dir");
    let inner = dir.path().join("a/b");
    fs::create_dir_all(&inner).expect("folders");
    write(dir.path(), "far", &json!([]), &json!([]));
    let near = write(&inner, "near", &json!([]), &json!([]));
    let listed = blueprint::list(&inner);
    let names: Vec<&str> = listed.iter().map(|place| place.name.as_str()).collect();
    assert!(
        names.contains(&"far") && names.contains(&"near"),
        "{names:?}"
    );
    assert_eq!(place(&inner, "near").path, near);
    assert_eq!(place(&inner, "far").scope, "project");
    assert!(blueprint::find(&inner, "none").is_none());
    let searched = blueprint::searched(&inner);
    assert_eq!(searched[0], inner.join(".codemason/blueprints/teams"));
}

#[test]
fn the_nearest_of_two_wins_in_both() {
    let dir = TempDir::new().expect("temp dir");
    let inner = dir.path().join("a");
    write(dir.path(), "b", &json!([]), &json!([]));
    let near = write(&inner, "b", &json!([]), &json!([]));
    let listed = blueprint::list(&inner);
    let listed: Vec<_> = listed.iter().filter(|place| place.name == "b").collect();
    assert_eq!(listed.len(), 1);
    assert_eq!(listed[0].path, near);
    assert_eq!(place(&inner, "b").path, near);
}

#[test]
fn a_path_is_no_name() {
    let dir = TempDir::new().expect("temp dir");
    let path = write(dir.path(), "b", &json!([]), &json!([]));
    let absolute = path.display().to_string();
    for name in ["../teams/b", "./b", "..", "", absolute.as_str()] {
        assert!(blueprint::find(dir.path(), name).is_none(), "{name}");
    }
}

#[test]
fn teammates_are_read_from_args_and_from_flat_keys() {
    let spawns = json!([
        {"tool": "team_spawn", "args": {
            "teammate_name": "security", "agent_type": "explore", "model": "p/m", "prompt": "Look"}},
        {"tool_name": "team_spawn", "teammate_name": "tests", "profile": "plan", "prompt": "Test"},
        {"tool": "team_spawn", "prompt": "Any"},
    ]);
    let blueprint = read(&spawns, &json!([{"title": "T"}])).expect("read");
    let found: Vec<_> = blueprint
        .teammates()
        .into_iter()
        .map(|it| (it.name, it.agent, it.model, it.prompt))
        .collect();
    let row = |name: &str, agent: &str, model: Option<&str>, prompt: &str| {
        let model = model.map(str::to_string);
        (
            name.to_string(),
            agent.to_string(),
            model,
            prompt.to_string(),
        )
    };
    assert_eq!(
        found,
        [
            row("security", "explore", Some("p/m"), "Look"),
            row("tests", "plan", None, "Test"),
            // The name that `team_create` gives it.
            row("auto-3", "general", None, "Any"),
        ]
    );
    assert_eq!(blueprint.readme.as_deref(), Some("# Read me"));
    assert_eq!(blueprint.tasks, [json!({"title": "T"})]);
    assert_eq!(blueprint.other_tools(), Vec::<String>::new());
}

#[test]
fn other_tools_are_named() {
    let spawns = json!([spawn("a"), {"tool": "Bash", "args": {"command": "x"}}]);
    let tasks = json!([
        {"tool": "team_task_create", "args": {"title": "T"}},
        {"tool": "Write", "input": {}},
        {"tool": "Bash"},
    ]);
    let blueprint = read(&spawns, &tasks).expect("read");
    assert_eq!(blueprint.other_tools(), ["Bash", "Write"]);
}

#[test]
fn a_broken_file_is_an_error_that_names_it() {
    let dir = TempDir::new().expect("temp dir");
    let path = write(dir.path(), "b", &json!([]), &json!([]));
    for (file, text) in [
        ("spawn-prompts.json", "[{"),
        ("task-seed.json", "{}"),
        ("task-seed.json", "[1]"),
    ] {
        let before = fs::read(path.join(file)).expect("file");
        fs::write(path.join(file), text).expect("broken");
        let error = blueprint::read(&place(dir.path(), "b")).expect_err("refused");
        assert!(error.to_string().contains(file), "{error}");
        fs::write(path.join(file), before).expect("repaired");
    }
    assert!(blueprint::read(&place(dir.path(), "b")).is_ok());
}

#[test]
fn an_entry_that_would_do_nothing_is_an_error() {
    let error = read(&json!([{"prompt": "x"}]), &json!([])).expect_err("refused");
    assert!(error.contains("entry 1 names no tool"), "{error}");
    let error = read(&json!([]), &json!([{"title": "a"}, {}])).expect_err("refused");
    assert!(
        error.contains("entry 2 has neither a title nor a tool"),
        "{error}"
    );
    // Its teammate would be in no list.
    let error = read(&json!([]), &json!([spawn("a")])).expect_err("refused");
    assert!(error.contains("spawn-prompts.json"), "{error}");
}

#[test]
fn two_teammates_with_one_name_are_an_error() {
    let error = read(&json!([spawn("a"), spawn("a")]), &json!([])).expect_err("refused");
    assert!(error.contains("two teammates are named `a`"), "{error}");
}

#[test]
fn more_than_8_teammates_are_an_error() {
    let of = |count: usize| {
        let all: Vec<Value> = (0..count).map(|i| spawn(&format!("t{i}"))).collect();
        read(&json!(all), &json!([]))
    };
    assert!(of(8).is_ok());
    let error = of(9).expect_err("refused");
    assert!(error.contains("9 teammates, a team can have 8"), "{error}");
}

#[test]
fn more_than_1_mib_is_an_error() {
    let long = json!([{"title": "x".repeat(1024 * 1024)}]);
    let error = read(&json!([]), &long).expect_err("refused");
    assert!(error.contains("larger than 1 MiB"), "{error}");
}

#[test]
fn a_missing_file_is_an_empty_list() {
    let dir = TempDir::new().expect("temp dir");
    let path = write(dir.path(), "b", &json!([]), &json!([]));
    for file in ["spawn-prompts.json", "task-seed.json", "README.md"] {
        fs::remove_file(path.join(file)).expect("removed");
    }
    let blueprint = blueprint::read(&place(dir.path(), "b")).expect("read");
    assert!(blueprint.tasks.is_empty() && blueprint.spawns.is_empty());
    assert_eq!(blueprint.readme, None);
}

#[test]
fn a_blueprint_survives_json() {
    let blueprint = read(&json!([spawn("a")]), &json!([{"title": "T"}])).expect("read");
    assert!(blueprint.found_in.ends_with("b"));
    let text = serde_json::to_string(&blueprint).expect("written");
    let again: Blueprint = serde_json::from_str(&text).expect("read again");
    assert_eq!(again, blueprint);
}

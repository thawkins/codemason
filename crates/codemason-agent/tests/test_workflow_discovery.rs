//! Finding and checking workflow files: project/user precedence, name checks,
//! agent checks and tolerance of broken files.
//!
//! Tests that touch the user config folder point `XDG_CONFIG_HOME` at a
//! scratch directory under `target/temp/` and hold the binary-wide env lock.

#![allow(unsafe_code)]

use std::path::Path;

use codemason_agent::Config;
use codemason_agent::workflow::{Scope, WorkflowError, list_workflows, load_workflow};
use codemason_workflow::Severity;

/// Points `XDG_CONFIG_HOME` somewhere for one test, restoring it on drop.
struct XdgGuard(Option<std::ffi::OsString>);

impl XdgGuard {
    fn set(path: &Path) -> Self {
        let previous = std::env::var_os("XDG_CONFIG_HOME");
        // SAFETY: process-global mutation; the caller holds the binary-wide env lock.
        unsafe { std::env::set_var("XDG_CONFIG_HOME", path) };
        Self(previous)
    }
}

impl Drop for XdgGuard {
    fn drop(&mut self) {
        // SAFETY: restores the value saved in set.
        unsafe {
            match &self.0 {
                Some(v) => std::env::set_var("XDG_CONFIG_HOME", v),
                None => std::env::remove_var("XDG_CONFIG_HOME"),
            }
        }
    }
}

/// A workflow with one agent step run by `agent`.
fn workflow_json(name: &str, description: &str, agent: &str) -> String {
    format!(
        r#"{{"version":1,"name":"{name}","description":"{description}",
        "roles":{{"builder":{{"agent":"{agent}"}}}},
        "steps":{{"build":{{"type":"agent","role":"builder","prompt":"go"}}}}}}"#
    )
}

fn write(dir: &Path, file: &str, text: &str) {
    std::fs::create_dir_all(dir).expect("create dir");
    std::fs::write(dir.join(file), text).expect("write file");
}

/// Scratch project with `.codemason/workflows`, plus an empty user config folder.
fn setup() -> (tempfile::TempDir, tempfile::TempDir, XdgGuard) {
    let project = crate::test_temp_dir().expect("project dir");
    let xdg = crate::test_temp_dir().expect("xdg dir");
    let guard = XdgGuard::set(xdg.path());
    (project, xdg, guard)
}

fn user_dir(xdg: &Path) -> std::path::PathBuf {
    xdg.join("codemason").join("workflows")
}

#[test]
fn project_file_wins_over_user_file() {
    let _lock = crate::global_env_lock();
    let (project, xdg, _g) = setup();
    let proj_dir = project.path().join(".codemason").join("workflows");
    write(
        &proj_dir,
        "demo.json",
        &workflow_json("demo", "from project", "general"),
    );
    write(
        &user_dir(xdg.path()),
        "demo.json",
        &workflow_json("demo", "from user", "general"),
    );

    let (found, unreadable) = list_workflows(project.path());
    assert_eq!(unreadable, Vec::<String>::new());
    assert_eq!(found.len(), 1);
    assert_eq!(found[0].scope, Scope::Project);
    assert_eq!(found[0].description, "from project");

    let loaded = load_workflow("demo", project.path(), &Config::default()).expect("loads");
    assert_eq!(loaded.workflow.description, "from project");

    // A broken project file is reported, never replaced by the user file.
    write(&proj_dir, "demo.json", "{ not json");
    let err = load_workflow("demo", project.path(), &Config::default()).unwrap_err();
    assert!(matches!(err, WorkflowError::Parse { .. }), "got {err}");
}

#[test]
fn found_from_a_subfolder() {
    let _lock = crate::global_env_lock();
    let (project, _xdg, _g) = setup();
    let proj_dir = project.path().join(".codemason").join("workflows");
    write(
        &proj_dir,
        "demo.json",
        &workflow_json("demo", "d", "general"),
    );
    let sub = project.path().join("a").join("b");
    std::fs::create_dir_all(&sub).expect("subfolder");

    let (found, _) = list_workflows(&sub);
    assert_eq!(
        found.iter().map(|w| w.name.as_str()).collect::<Vec<_>>(),
        ["demo"]
    );
    assert!(load_workflow("demo", &sub, &Config::default()).is_ok());
}

#[test]
fn user_file_is_used_when_project_has_none() {
    let _lock = crate::global_env_lock();
    let (project, xdg, _g) = setup();
    // An empty project folder ends the upward search, which would otherwise
    // reach the checkout's own `.codemason` above `target/temp`.
    std::fs::create_dir_all(project.path().join(".codemason").join("workflows"))
        .expect("create dir");
    write(
        &user_dir(xdg.path()),
        "solo.json",
        &workflow_json("solo", "u", "general"),
    );

    let (found, _) = list_workflows(project.path());
    assert_eq!(found[0].scope, Scope::User);
    assert!(load_workflow("solo", project.path(), &Config::default()).is_ok());
    let missing = load_workflow("nope", project.path(), &Config::default()).unwrap_err();
    assert!(matches!(missing, WorkflowError::NotFound(ref n) if n == "nope"));
}

#[test]
fn stem_must_equal_name() {
    let _lock = crate::global_env_lock();
    let (project, _xdg, _g) = setup();
    let proj_dir = project.path().join(".codemason").join("workflows");
    write(
        &proj_dir,
        "file-name.json",
        &workflow_json("other-name", "d", "general"),
    );

    let err = load_workflow("file-name", project.path(), &Config::default()).unwrap_err();
    assert!(matches!(err, WorkflowError::Invalid(_)), "got {err}");
    let text = err.to_string();
    assert!(
        text.contains("file-name") && text.contains("other-name"),
        "got {text}"
    );
}

#[test]
fn unknown_agent_is_reported() {
    let _lock = crate::global_env_lock();
    let (project, _xdg, _g) = setup();
    let proj_dir = project.path().join(".codemason").join("workflows");
    write(&proj_dir, "demo.json", &workflow_json("demo", "d", "coder"));

    let err = load_workflow("demo", project.path(), &Config::default()).unwrap_err();
    let WorkflowError::Invalid(issues) = &err else {
        panic!("expected Invalid, got {err}");
    };
    let issue = issues
        .iter()
        .find(|i| i.message.contains("coder"))
        .expect("issue naming the agent");
    assert_eq!(issue.severity, Severity::Error);
    assert!(
        issue.message.contains("builder"),
        "names the role: {}",
        issue.message
    );
    assert!(err.to_string().contains("coder"));
}

#[test]
fn path_in_name_is_rejected() {
    let _lock = crate::global_env_lock();
    let (project, _xdg, _g) = setup();
    for name in ["../x", "a/b", "C:x", "", "UPPER"] {
        let err = load_workflow(name, project.path(), &Config::default()).unwrap_err();
        assert!(
            matches!(err, WorkflowError::InvalidName(_)),
            "{name:?}: {err}"
        );
    }
}

#[test]
fn one_broken_file_does_not_hide_others() {
    let _lock = crate::global_env_lock();
    let (project, _xdg, _g) = setup();
    let proj_dir = project.path().join(".codemason").join("workflows");
    write(
        &proj_dir,
        "good.json",
        &workflow_json("good", "fine", "general"),
    );
    write(&proj_dir, "bad.json", "{ not json");
    write(&proj_dir, "notes.txt", "ignored");

    let (found, unreadable) = list_workflows(project.path());
    let names: Vec<_> = found.iter().map(|w| w.name.as_str()).collect();
    assert_eq!(names, ["good"]);
    assert_eq!(unreadable.len(), 1);
    assert!(unreadable[0].contains("bad.json"), "got {:?}", unreadable);
}

#[test]
fn broken_project_file_is_not_replaced_by_user_file_in_listing() {
    let _lock = crate::global_env_lock();
    let (project, xdg, _g) = setup();
    let proj_dir = project.path().join(".codemason").join("workflows");
    write(&proj_dir, "demo.json", "{ not json");
    write(
        &user_dir(xdg.path()),
        "demo.json",
        &workflow_json("demo", "u", "general"),
    );

    let (found, unreadable) = list_workflows(project.path());
    assert!(found.is_empty(), "got {found:?}");
    assert_eq!(unreadable.len(), 1);
    assert!(unreadable[0].contains(".codemason"), "got {:?}", unreadable);
}

#[test]
fn file_with_invalid_name_is_reported_not_listed() {
    let _lock = crate::global_env_lock();
    let (project, _xdg, _g) = setup();
    let proj_dir = project.path().join(".codemason").join("workflows");
    write(
        &proj_dir,
        "My Flow.json",
        &workflow_json("my-flow", "d", "general"),
    );

    let (found, unreadable) = list_workflows(project.path());
    assert!(found.is_empty(), "got {found:?}");
    assert_eq!(unreadable.len(), 1);
    assert!(
        unreadable[0].contains("My Flow.json"),
        "got {:?}",
        unreadable
    );
}

#[test]
fn folder_named_like_a_workflow_is_an_error_not_a_fallback() {
    let _lock = crate::global_env_lock();
    let (project, xdg, _g) = setup();
    let proj_dir = project.path().join(".codemason").join("workflows");
    std::fs::create_dir_all(proj_dir.join("demo.json")).expect("folder");
    write(
        &user_dir(xdg.path()),
        "demo.json",
        &workflow_json("demo", "u", "general"),
    );

    let err = load_workflow("demo", project.path(), &Config::default()).unwrap_err();
    assert!(matches!(err, WorkflowError::Io { .. }), "got {err}");
    let (found, unreadable) = list_workflows(project.path());
    assert!(found.is_empty(), "got {found:?}");
    assert_eq!(unreadable.len(), 1);
}

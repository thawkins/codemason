//! Tests for checkable trigger conditions (FR-002): parsing the three
//! accepted forms, path resolution, and evaluating `exists`, `changes` and
//! `command ... succeeds` without any model call.

use std::path::Path;

use codemason_agent::permission::{
    Permission, PermissionAction, PermissionChecker, PermissionRule,
};
use codemason_agent::trigger::condition::{
    ConditionState, TriggerCondition, command_allowed_by, evaluate_condition, parse_condition,
    resolve_path,
};

/// A checker that allows exactly the bash command `command`.
fn allowing(command: &str) -> PermissionChecker {
    PermissionChecker::new(vec![PermissionRule {
        permission: Permission::Bash,
        pattern: Some(command.to_string()),
        action: PermissionAction::Allow,
    }])
}

#[test]
fn test_parse_condition_accepts_three_forms() {
    assert_eq!(
        parse_condition("build.done exists").expect("exists"),
        TriggerCondition::Exists("build.done".to_string())
    );
    assert_eq!(
        parse_condition("  ~/my build/out CHANGES ").expect("changes"),
        TriggerCondition::Changes("~/my build/out".to_string())
    );
    assert_eq!(
        parse_condition("command cargo check succeeds").expect("command"),
        TriggerCondition::CommandSucceeds("cargo check".to_string())
    );
}

#[test]
fn test_parse_condition_rejects_free_text() {
    let err = parse_condition("the build looks finished")
        .expect_err("free text is not a checkable condition");
    assert!(
        err.to_string().contains("<path> exists"),
        "the error lists the accepted forms: {err}"
    );
}

#[test]
fn test_resolve_path_expands_home_and_relative() {
    let working_dir = Path::new("/work/proj");
    let home = dirs::home_dir().expect("home dir");
    assert_eq!(resolve_path("~/x", working_dir), home.join("x"));
    assert_eq!(resolve_path("$HOME/x", working_dir), home.join("x"));
    assert_eq!(resolve_path("a/b", working_dir), working_dir.join("a/b"));
    assert_eq!(resolve_path("/abs/c", working_dir), Path::new("/abs/c"));
}

#[tokio::test]
async fn test_evaluate_exists_and_changes() {
    let dir = crate::test_temp_dir().expect("temp dir");
    let checker = PermissionChecker::new(vec![]);
    let exists = TriggerCondition::Exists("flag.done".to_string());
    let changes = TriggerCondition::Changes("flag.done".to_string());
    let mut exists_state = ConditionState::default();
    let mut changes_state = ConditionState::default();

    assert!(
        !evaluate_condition(&exists, dir.path(), &mut exists_state, &|c| {
            command_allowed_by(&checker, c)
        })
        .await
    );
    std::fs::write(dir.path().join("flag.done"), "1").expect("write");
    assert!(
        evaluate_condition(&exists, dir.path(), &mut exists_state, &|c| {
            command_allowed_by(&checker, c)
        })
        .await
    );

    assert!(
        !evaluate_condition(&changes, dir.path(), &mut changes_state, &|c| {
            command_allowed_by(&checker, c)
        })
        .await,
        "the first check only records the baseline"
    );
    assert!(
        !evaluate_condition(&changes, dir.path(), &mut changes_state, &|c| {
            command_allowed_by(&checker, c)
        })
        .await
    );
    std::fs::write(dir.path().join("flag.done"), "12").expect("rewrite");
    assert!(
        evaluate_condition(&changes, dir.path(), &mut changes_state, &|c| {
            command_allowed_by(&checker, c)
        })
        .await
    );
    assert!(
        !evaluate_condition(&changes, dir.path(), &mut changes_state, &|c| {
            command_allowed_by(&checker, c)
        })
        .await,
        "the new fingerprint is the baseline for the next check"
    );
}

#[cfg(unix)]
#[tokio::test]
async fn test_evaluate_command_requires_allow() {
    let dir = crate::test_temp_dir().expect("temp dir");
    let mut state = ConditionState::default();
    let ok = TriggerCondition::CommandSucceeds("true".to_string());
    let fails = TriggerCondition::CommandSucceeds("false".to_string());

    assert!(
        !evaluate_condition(&ok, dir.path(), &mut state, &|c| command_allowed_by(
            &PermissionChecker::new(vec![]),
            c
        ))
        .await,
        "a command that would need approval counts as false"
    );
    assert!(
        evaluate_condition(&ok, dir.path(), &mut state, &|c| command_allowed_by(
            &allowing("true"),
            c
        ))
        .await
    );
    assert!(
        !evaluate_condition(&fails, dir.path(), &mut state, &|c| command_allowed_by(
            &allowing("false"),
            c
        ))
        .await
    );
}

#[cfg(unix)]
#[tokio::test]
async fn test_evaluate_command_times_out() {
    let dir = crate::test_temp_dir().expect("temp dir");
    let mut state = ConditionState::default();
    let hang = TriggerCondition::CommandSucceeds("sleep 30".to_string());
    let started = std::time::Instant::now();

    assert!(
        !evaluate_condition(&hang, dir.path(), &mut state, &|c| command_allowed_by(
            &allowing("sleep 30"),
            c
        ))
        .await
    );
    assert!(
        started.elapsed() < std::time::Duration::from_secs(15),
        "the command is killed at the 10 s limit"
    );
}

/// A command condition is allowed exactly when the bash tool would run it
/// without asking: every sub-command is either on the safe list or allowed
/// by name, so a narrow allow rule cannot carry a second command with it.
#[test]
fn test_command_allowed_matches_the_bash_tool_per_sub_command() {
    let git = allowing("git");
    assert!(command_allowed_by(&git, "git status"), "allowed by name");
    assert!(
        !command_allowed_by(&git, "git status; rm -rf build"),
        "a second sub-command is checked on its own"
    );
    assert!(
        command_allowed_by(&git, "git status && ls"),
        "a safe sub-command needs no rule"
    );
    assert!(
        command_allowed_by(&PermissionChecker::new(vec![]), "ls target"),
        "a safe command is allowed with no rules, as the bash tool runs it"
    );
    assert!(
        command_allowed_by(&allowing("cargo"), "cargo test --workspace"),
        "a name rule allows the command with its arguments"
    );
}

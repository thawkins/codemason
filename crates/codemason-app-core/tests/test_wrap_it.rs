//! Tests for the Agent ribbon's **Wrap it** entry
//! (`codemason_app_core::app::UiCommand::WrapIt`): it asks the focused session
//! to commit, push, open its request and turn Auto-fix on, and it refuses to
//! ask anything at all on a shared branch.

#[path = "support/mod.rs"]
mod support;

use std::path::{Path, PathBuf};
use std::process::Command;

use codemason_app_core::app::UiCommand;
use codemason_app_core::app::wrap_it::{WRAP_IT_PROMPT, branch_is_protected};

/// Run `git args` in `dir`, failing the test when it does.
fn git(dir: &Path, args: &[&str]) {
    let output = Command::new("git")
        .args(args)
        .current_dir(dir)
        .env("GIT_CONFIG_GLOBAL", "/dev/null")
        .env("GIT_CONFIG_SYSTEM", "/dev/null")
        .output()
        .expect("run git");
    assert!(
        output.status.success(),
        "git {args:?} failed: {}",
        String::from_utf8_lossy(&output.stderr)
    );
}

/// A fresh git repository under `target/temp/wrap_it`, on `branch`. No commit
/// is made: an unborn branch already answers `symbolic-ref -q HEAD`.
fn repo_on(name: &str, branch: &str) -> PathBuf {
    let dir = Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("../../target/temp/wrap_it")
        .join(name);
    let _ = std::fs::remove_dir_all(&dir); // INTENTIONAL: the fixture may not exist yet
    std::fs::create_dir_all(&dir).expect("fixture dir");
    git(
        &dir,
        &["init", "--quiet", &format!("--initial-branch={branch}")],
    );
    dir.canonicalize().expect("canonical")
}

/// An app whose focused session works in a repository on `branch`.
fn app_on(name: &str, branch: &str) -> (codemason_app_core::app::App, PathBuf) {
    let dir = repo_on(name, branch);
    let mut app = support::make_app();
    let session = app
        .session_processor
        .session_manager
        .create_session(dir.clone())
        .expect("session");
    app.session.session_id = Some(session.id);
    app.session.directory = dir.clone();
    app.cwd_path = dir.clone();
    (app, dir)
}

#[test]
fn test_wrap_it_protected_branch_rule() {
    for branch in ["main", "master", "devel"] {
        assert!(
            branch_is_protected(branch, None),
            "{branch} is a shared branch"
        );
    }
    // The remote's own default branch is protected whatever it is called.
    assert!(branch_is_protected("trunk", Some("trunk")));
    assert!(!branch_is_protected("feature/wrap", None));
    assert!(!branch_is_protected("feature/wrap", Some("main")));
}

#[tokio::test]
async fn test_wrap_it_refuses_on_a_protected_branch() {
    for branch in ["main", "master", "devel"] {
        let (mut app, _dir) = app_on(&format!("refused_{branch}"), branch);
        let before = app.session.messages.len();

        app.run_ui_command(UiCommand::WrapIt).await;

        assert_eq!(
            app.session.messages.len(),
            before,
            "{branch}: nothing is injected on a protected branch"
        );
        assert_eq!(app.input_queue_len(), 0, "{branch}: nothing is queued");
        assert!(
            app.status.contains("protected branch"),
            "{branch}: the refusal says the branch is protected, got {:?}",
            app.status
        );
        assert!(
            app.status.contains(branch),
            "{branch}: the refusal names the branch, got {:?}",
            app.status
        );
    }
}

#[tokio::test]
async fn test_wrap_it_injects_the_instruction_on_a_feature_branch() {
    let (mut app, _dir) = app_on("feature_branch", "feature/wrap-it");
    // INTENTIONAL: the prompt is what the session records; the turn it opens
    // has no provider in this fixture and reports that on its own.
    app.session.selected_model = Some("unregistered-test-model".to_string());
    let before = app.session.messages.len();

    app.run_ui_command(UiCommand::WrapIt).await;

    let last = app.session.messages.last().expect("the injected message");
    assert_eq!(app.session.messages.len(), before + 1);
    assert_eq!(last.text_content(), WRAP_IT_PROMPT);
    assert!(
        !app.status.contains("protected branch"),
        "a feature branch is not refused, got {:?}",
        app.status
    );
    // The instruction is the app's, not the user's: it never joins the
    // input history, which is what Up/Down recall walks.
    assert!(
        !app.input_history.iter().any(|h| h == WRAP_IT_PROMPT),
        "the injected instruction is not a recalled prompt"
    );
}

#[tokio::test]
async fn test_wrap_it_queues_behind_a_running_turn() {
    let (mut app, _dir) = app_on("queued", "feature/queued");
    app.session.is_processing = true;
    let before = app.session.messages.len();

    app.run_ui_command(UiCommand::WrapIt).await;

    assert_eq!(app.input_queue_len(), 1, "the instruction is queued");
    assert_eq!(app.session.messages.len(), before, "no turn was started");
    let queued = app.session.input_queue.front().expect("queued entry");
    assert_eq!(queued.text, WRAP_IT_PROMPT);
}

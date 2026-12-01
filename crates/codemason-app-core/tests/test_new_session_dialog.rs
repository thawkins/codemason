//! The `New session` dialog (`codemason_app_core::new_session_dialog`).
//!
//! The project heading's `n`/`b`, the project menu's `New session` /
//! `New session on branch` and the ribbon's `New session` all ask for the
//! session's name here, then start it through
//! `App::open_new_session_in_project` rather than typing `/session new ...`
//! into the prompt.
//!
//! Git fixtures live under the git-ignored `target/temp/` tree, one directory
//! per test; sessions live in the in-memory storage `make_app` builds.

use std::path::{Path, PathBuf};
use std::process::Command;

use codemason_agent::project::Project;
use codemason_app_core::app::App;
use codemason_app_core::input_event::{Key, KeyInput, Modifiers};
use codemason_app_core::new_session_dialog;

#[path = "support/mod.rs"]
mod support;

fn fixture_dir(name: &str) -> PathBuf {
    let dir = Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("../../target/temp/new_session_dialog")
        .join(name);
    let _ = std::fs::remove_dir_all(&dir); // INTENTIONAL: may not exist yet
    std::fs::create_dir_all(&dir).expect("fixture dir");
    dir.canonicalize().expect("canonical")
}

fn git(dir: &Path, args: &[&str]) -> String {
    let output = Command::new("git")
        .args(args)
        .current_dir(dir)
        .env("GIT_CONFIG_GLOBAL", "/dev/null")
        .env("GIT_CONFIG_SYSTEM", "/dev/null")
        .env("GIT_AUTHOR_NAME", "Test")
        .env("GIT_AUTHOR_EMAIL", "test@example.invalid")
        .env("GIT_COMMITTER_NAME", "Test")
        .env("GIT_COMMITTER_EMAIL", "test@example.invalid")
        .output()
        .expect("run git");
    assert!(
        output.status.success(),
        "git {args:?} failed: {}",
        String::from_utf8_lossy(&output.stderr)
    );
    String::from_utf8_lossy(&output.stdout).trim().to_string()
}

/// An app, a git repository registered as project `name`, and a worktree
/// root, all under one fixture directory.
fn app_with_project(name: &str) -> (App, Project, PathBuf) {
    let base = fixture_dir(name);
    let repo = base.join(name);
    std::fs::create_dir_all(&repo).expect("repo dir");
    git(&repo, &["init", "--quiet", "--initial-branch=main"]);
    std::fs::write(repo.join("README.md"), "fixture\n").expect("write");
    git(&repo, &["add", "README.md"]);
    git(&repo, &["commit", "--quiet", "-m", "initial"]);
    let mut app = support::make_app();
    // The fixture is outside the launch directory; permit it as a
    // `dirs.allowed_roots` entry would.
    support::allow_session_root(&app, &base);
    app.worktree_root = Some(base.join("trees"));
    let project = app
        .project_manager_for_test()
        .resolve_for_dir(&repo)
        .expect("project");
    app.sidebar.dirty = true;
    (app, project, base)
}

/// Waits for a branch session's worktree, which is created on a background
/// task, until `done` holds (the session is focused, or the failure is in the
/// dialog).
async fn settle(app: &mut App, done: impl Fn(&App) -> bool) {
    for _ in 0..1000 {
        app.poll_pending_project_sessions();
        if done(app) {
            return;
        }
        tokio::time::sleep(std::time::Duration::from_millis(10)).await;
    }
    panic!(
        "the background session did not finish; status: {}",
        app.status
    );
}

/// A key press of `key` with no modifiers.
fn key(key: Key) -> KeyInput {
    KeyInput {
        key,
        mods: Modifiers::NONE,
    }
}

#[tokio::test]
#[allow(clippy::await_holding_lock)] // current-thread runtime; the lock pins the roots
async fn test_new_session_dialog_starts_a_session_named_as_typed() {
    // The permitted roots depend on process-global state (see
    // `support::allow_session_root`).
    let _env = crate::global_env_lock();
    let (mut app, project, _base) = app_with_project("named");
    let before = app.session.session_id.clone();

    new_session_dialog::open(&mut app, &project.id, false).expect("open");
    assert_eq!(app.session.input, "", "the prompt is untouched");
    assert!(
        app.sidebar
            .new_session
            .as_ref()
            .is_some_and(|d| d.session_name().is_some_and(|name| !name.is_empty())),
        "the field starts with a proposed name"
    );

    // Replace the proposal with the name the user wants.
    let typed = "Release prep";
    if let Some(dialog) = app.sidebar.new_session.as_mut() {
        dialog.name = codemason_app_core::input_field::InputField::with_text(typed);
    }
    app.handle_key(key(Key::Enter)).await;

    assert!(app.sidebar.new_session.is_none(), "the dialog closed");
    let id = app.session.session_id.clone().expect("focused session");
    assert_ne!(
        Some(id.as_str()),
        before.as_deref(),
        "a fresh session is focused"
    );
    let row = app.storage.get_session(&id).expect("get").expect("row");
    assert_eq!(row.title, typed, "the typed name is the session's title");
    assert_eq!(row.project_id, project.id);
    assert_eq!(PathBuf::from(row.directory), project.worktree);
}

#[tokio::test]
async fn test_new_session_dialog_cancel_creates_nothing() {
    let (mut app, project, _base) = app_with_project("cancelled");
    let before = app.session.session_id.clone();

    new_session_dialog::open(&mut app, &project.id, false).expect("open");
    app.handle_key(key(Key::Esc)).await;

    assert!(app.sidebar.new_session.is_none(), "the dialog closed");
    assert_eq!(app.session.session_id, before, "no session was created");
    assert!(
        app.storage
            .list_project_sessions(&project.id, false)
            .expect("list")
            .is_empty(),
        "no session was recorded"
    );
}

#[tokio::test]
async fn test_new_session_dialog_typing_edits_the_name_not_the_prompt() {
    let (mut app, project, _base) = app_with_project("typing");
    app.session.input = "a draft prompt".to_string();

    new_session_dialog::open(&mut app, &project.id, false).expect("open");
    for c in "xyz".chars() {
        app.handle_key(key(Key::Char(c))).await;
    }

    let dialog = app.sidebar.new_session.as_ref().expect("still open");
    assert!(
        dialog.name.text().ends_with("xyz"),
        "typing reached the name field: {}",
        dialog.name.text()
    );
    assert_eq!(
        app.session.input, "a draft prompt",
        "the prompt is untouched"
    );
}

#[tokio::test]
async fn test_new_session_dialog_paste_fills_the_name() {
    let (mut app, project, _base) = app_with_project("paste");
    app.session.input = "a draft prompt".to_string();

    new_session_dialog::open(&mut app, &project.id, false).expect("open");
    app.handle_paste_text("pasted name");

    let dialog = app.sidebar.new_session.as_ref().expect("still open");
    assert!(dialog.name.text().contains("pasted name"));
    assert_eq!(
        app.session.input, "a draft prompt",
        "the prompt is untouched"
    );
}

#[tokio::test]
#[allow(clippy::await_holding_lock)] // current-thread runtime; the lock pins the roots
async fn test_new_session_dialog_on_a_branch_creates_its_worktree() {
    // The permitted roots depend on process-global state (see
    // `support::allow_session_root`).
    let _env = crate::global_env_lock();
    let (mut app, project, base) = app_with_project("branch");
    let before = app.session.session_id.clone();

    new_session_dialog::open(&mut app, &project.id, true).expect("open");
    let dialog = app.sidebar.new_session.clone().expect("open");
    let branch = dialog.branch_name().expect("a branch");
    assert!(
        dialog.title().contains(&branch),
        "the title names the branch: {}",
        dialog.title()
    );
    assert_eq!(
        dialog.session_name().as_deref(),
        Some(branch.as_str()),
        "the proposal is the branch's own name"
    );

    app.handle_key(key(Key::Enter)).await;
    settle(&mut app, |app| app.session.session_id != before).await;
    assert!(
        app.sidebar.new_session.is_none(),
        "the dialog closed once the worktree was made"
    );

    let id = app.session.session_id.clone().expect("focused session");
    let checkout = app
        .storage
        .session_checkout(&id)
        .expect("get")
        .expect("checkout");
    assert_eq!(checkout.branch.as_deref(), Some(branch.as_str()));
    let worktree = PathBuf::from(checkout.worktree.expect("the session owns a worktree"));
    assert!(
        worktree.starts_with(base.join("trees")),
        "{}",
        worktree.display()
    );
    assert_eq!(
        app.storage
            .get_session(&id)
            .expect("get")
            .expect("row")
            .title,
        branch,
        "the session is named after the branch"
    );
    assert_eq!(
        git(&worktree, &["rev-parse", "--abbrev-ref", "HEAD"]),
        branch
    );
}

#[tokio::test]
async fn test_new_session_dialog_stays_open_when_the_checkout_is_outside_the_roots() {
    let (mut app, project, _base) = app_with_project("outside");
    // The permitted roots are pinned elsewhere, so the project's own checkout
    // is refused.
    let elsewhere = fixture_dir("outside_allowed");
    support::allow_session_root(&app, &elsewhere);
    let before = app.session.session_id.clone();

    new_session_dialog::open(&mut app, &project.id, false).expect("open");
    app.handle_key(key(Key::Enter)).await;

    let dialog = app
        .sidebar
        .new_session
        .as_ref()
        .expect("the dialog stays open");
    assert!(
        dialog
            .error
            .as_deref()
            .is_some_and(|e| e.contains("outside")),
        "error: {:?}",
        dialog.error
    );
    assert_eq!(app.session.session_id, before, "nothing was created");
}

#[tokio::test]
#[allow(clippy::await_holding_lock)] // current-thread runtime; the lock pins the roots
async fn test_new_session_dialog_name_and_branch_are_edited_independently() {
    // The permitted roots depend on process-global state (see
    // `support::allow_session_root`).
    let _env = crate::global_env_lock();
    let (mut app, project, _base) = app_with_project("independent");
    let before = app.session.session_id.clone();

    new_session_dialog::open(&mut app, &project.id, true).expect("open");
    let dialog = app.sidebar.new_session.clone().expect("open");
    let proposed = dialog.branch_name().expect("a branch");
    assert_eq!(
        dialog.session_name().as_deref(),
        Some(proposed.as_str()),
        "both fields start on the same name"
    );
    assert_eq!(dialog.focus, new_session_dialog::Field::Name);

    // Typing edits the name only; the branch keeps its own text.
    app.handle_key(key(Key::Char('!'))).await;
    let dialog = app.sidebar.new_session.clone().expect("still open");
    assert_eq!(
        dialog.session_name().as_deref(),
        Some(format!("{proposed}!").as_str()),
        "the name takes the typing"
    );
    assert_eq!(
        dialog.branch_name().as_deref(),
        Some(proposed.as_str()),
        "the branch is untouched"
    );

    // Tab moves the keyboard to the branch field, which now takes the typing.
    app.handle_key(key(Key::Tab)).await;
    let dialog = app.sidebar.new_session.clone().expect("still open");
    assert_eq!(dialog.focus, new_session_dialog::Field::Branch);
    app.handle_key(key(Key::Char('x'))).await;
    let dialog = app.sidebar.new_session.clone().expect("still open");
    assert_eq!(
        dialog.branch_name().as_deref(),
        Some(format!("{proposed}x").as_str()),
        "the branch takes the typing"
    );
    assert_eq!(
        dialog.session_name().as_deref(),
        Some(format!("{proposed}!").as_str()),
        "the name no longer changes"
    );
    assert!(
        dialog.title().contains(&format!("{proposed}x")),
        "the title follows the branch field: {}",
        dialog.title()
    );

    // Enter starts the session under one name and on the other branch.
    app.handle_key(key(Key::Enter)).await;
    settle(&mut app, |app| app.session.session_id != before).await;
    let id = app.session.session_id.clone().expect("focused session");
    let checkout = app
        .storage
        .session_checkout(&id)
        .expect("get")
        .expect("checkout");
    assert_eq!(
        checkout.branch.as_deref(),
        Some(format!("{proposed}x").as_str()),
        "the branch field names the branch"
    );
    assert_eq!(
        app.storage
            .get_session(&id)
            .expect("get")
            .expect("row")
            .title,
        format!("{proposed}!"),
        "the name field names the session"
    );
}

#[tokio::test]
async fn test_new_session_dialog_blank_branch_is_refused() {
    let (mut app, project, base) = app_with_project("blank_branch");
    support::allow_session_root(&app, &base);
    let before = app.session.session_id.clone();

    new_session_dialog::open(&mut app, &project.id, true).expect("open");
    if let Some(dialog) = app.sidebar.new_session.as_mut() {
        dialog.branch = Some(codemason_app_core::input_field::InputField::new());
    }
    app.handle_key(key(Key::Enter)).await;

    let dialog = app
        .sidebar
        .new_session
        .as_ref()
        .expect("the dialog stays open");
    assert!(
        dialog
            .error
            .as_deref()
            .is_some_and(|e| e.contains("branch")),
        "error: {:?}",
        dialog.error
    );
    assert_eq!(app.session.session_id, before, "nothing was created");
}

#[tokio::test]
async fn test_new_session_dialog_blank_name_leaves_the_session_untitled() {
    let (mut app, project, base) = app_with_project("untitled");
    support::allow_session_root(&app, &base);

    new_session_dialog::open(&mut app, &project.id, false).expect("open");
    if let Some(dialog) = app.sidebar.new_session.as_mut() {
        dialog.name = codemason_app_core::input_field::InputField::new();
    }
    app.handle_key(key(Key::Enter)).await;

    let id = app.session.session_id.clone().expect("focused session");
    assert_eq!(
        app.storage
            .get_session(&id)
            .expect("get")
            .expect("row")
            .title,
        "",
        "a blank name leaves the session titled from its first prompt"
    );
}

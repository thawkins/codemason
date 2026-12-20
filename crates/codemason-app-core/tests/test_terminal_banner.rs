//! The `Terminal` session-row action opens the terminal with a startup bash
//! comment naming the branch (and the project root for an isolated session
//! worktree).
//!
//! Exercises the whole wiring: the session's recorded checkout, the project
//! root lookup, a session working in a subdirectory of its worktree, and the
//! banner reaching the launch spec.

use std::path::{Path, PathBuf};
use std::process::Command;

use codemason_app_core::app::App;

#[path = "support/mod.rs"]
mod support;

fn fixture_dir(name: &str) -> PathBuf {
    let dir = Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("../../target/temp/terminal-banner")
        .join(name);
    let _ = std::fs::remove_dir_all(&dir); // INTENTIONAL: may not exist yet
    std::fs::create_dir_all(&dir).expect("fixture dir");
    codemason_agent::project::worktree::comparable_path(&dir)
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

/// An app with a git repository registered as project `name`.
fn app_with_project(name: &str) -> (App, PathBuf) {
    let base = fixture_dir(name);
    let repo = base.join(name);
    std::fs::create_dir_all(&repo).expect("repo dir");
    git(&repo, &["init", "--quiet", "--initial-branch=main"]);
    std::fs::write(repo.join("README.md"), "fixture\n").expect("write");
    git(&repo, &["add", "README.md"]);
    git(&repo, &["commit", "--quiet", "-m", "initial"]);
    let mut app = support::make_app();
    let launch = base.join("launch");
    std::fs::create_dir_all(launch.join(".codemason")).expect("launch dir");
    git(&launch, &["init", "--quiet"]);
    app.cwd_path = launch;
    app.session.directory = base.join("launch");
    support::allow_session_root(&app, &base);
    app.worktree_root = Some(base.join("trees"));
    app.project_manager_for_test()
        .resolve_for_dir(&repo)
        .expect("project");
    (app, repo)
}

/// The specs captured by the last `open_session_terminal` call.
fn last_terminal_args(app: &App) -> Vec<String> {
    let log = app.sidebar.launch_log.as_ref().expect("launch log");
    let spec = log.last().expect("a terminal was launched");
    spec.args.clone()
}

/// Whether two path spellings name the same directory, ignoring the Windows
/// verbatim prefix, separator direction and case.
fn same_path(a: &str, b: &Path) -> bool {
    let norm = |text: &str| {
        let stripped = text.strip_prefix("\\\\?\\").unwrap_or(text);
        let replaced = stripped.replace('\\', "/");
        if cfg!(windows) {
            replaced.to_ascii_lowercase()
        } else {
            replaced
        }
    };
    norm(a) == norm(&b.display().to_string())
}

/// Assert `joined` carries the isolated-worktree banner naming `repo` and
/// `branch`.
fn assert_worktree_banner(joined: &str, repo: &Path, branch: &str) {
    let (root, named_branch) = joined
        .split_once("This is an isolated worktree for the project ")
        .and_then(|(_, rest)| rest.split_once(" on the branch: "))
        .unwrap_or_else(|| panic!("no worktree banner: {joined}"));
    assert!(
        same_path(root, repo),
        "the banner names the project root {root} (expected {}): {joined}",
        repo.display()
    );
    assert!(
        named_branch.starts_with(branch),
        "the banner names the branch {named_branch}: {joined}"
    );
}

#[tokio::test]
#[allow(clippy::await_holding_lock, unsafe_code)] // no await is held; the env lock pins the roots and the fixed terminal
async fn test_terminal_banner_names_the_project_root_for_a_worktree_and_its_subdirectory() {
    let _env = crate::global_env_lock();
    // SAFETY: the crate-wide env lock is held; no other test runs concurrently.
    // A fixed terminal/shell makes the launch spec independent of the host.
    unsafe {
        std::env::set_var("TERMINAL", "sh");
        std::env::set_var("SHELL", "/bin/bash");
    }
    let (mut app, repo) = app_with_project("worktree-banner");
    app.execute_slash_command("/session list").await;
    let before = app.session.session_id.clone();
    app.execute_slash_command("/session new --project worktree-banner --branch feature/term")
        .await;
    settle(&mut app, |app| app.session.session_id != before).await;
    let id = app.session.session_id.clone().expect("new session");
    let worktree = app.session.directory.clone();

    app.sidebar.launch_log = Some(Vec::new());
    app.open_session_terminal_for_test(&id)
        .expect("terminal opens");
    let joined = last_terminal_args(&app).join(" ");
    assert_worktree_banner(&joined, &repo, "feature/term");

    // A session working in a subdirectory of its worktree is still in that
    // worktree.
    let subdir = worktree.join("src");
    std::fs::create_dir_all(&subdir).expect("subdir");
    app.session.directory = subdir;
    app.sidebar.launch_log = Some(Vec::new());
    app.open_session_terminal_for_test(&id)
        .expect("terminal opens");
    let joined = last_terminal_args(&app).join(" ");
    assert_worktree_banner(&joined, &repo, "feature/term");

    // A session in the project root names just the branch.
    app.session.directory = repo.clone();
    app.sidebar.launch_log = Some(Vec::new());
    let root_id = app.storage.session_project_id(&id).expect("project id");
    assert!(root_id.is_some());
    // Replace the stored checkout so this session is not a worktree session.
    app.storage
        .set_session_checkout(&id, Some("main"), None)
        .expect("clear worktree");
    app.open_session_terminal_for_test(&id)
        .expect("terminal opens");
    let joined = last_terminal_args(&app).join(" ");
    assert!(
        joined.contains("# On branch: main"),
        "a project-root session names only the branch: {joined}"
    );
    assert!(
        !joined.contains("isolated worktree"),
        "a project-root session is not labelled a worktree: {joined}"
    );
}

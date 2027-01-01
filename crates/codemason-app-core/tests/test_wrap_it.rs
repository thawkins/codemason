//! Tests for the Agent ribbon's **Wrap it** entry
//! (`codemason_app_core::app::UiCommand::WrapIt`): it asks the focused session
//! to commit, push, open its request and turn Auto-fix on, and it refuses to
//! ask anything at all on a shared branch.
//!
//! The branch check spawns git, so the press only starts it; these tests wait
//! for the verdict the way the window does, through
//! [`codemason_app_core::app::App::poll_wrap_it_result`].

#[path = "support/mod.rs"]
mod support;

use std::path::{Path, PathBuf};
use std::process::Command;

use codemason_app_core::app::UiCommand;
use codemason_app_core::app::wrap_it::{
    WRAP_IT_PROMPT, branch_is_protected, default_branch_of, default_branch_prompt, wrap_prompt,
    wrap_targets,
};
use codemason_app_core::status_text;

/// Run `git args` in `dir`, failing the test when it does. Returns stdout.
///
/// The identity is passed on the command line and the machine's own config is
/// dropped: a commit must not depend on whether the host (a CI runner does not)
/// has a `user.name`/`user.email` to fall back on.
fn git(dir: &Path, args: &[&str]) -> String {
    let output = Command::new("git")
        .args([
            "-c",
            "user.name=Wrap It Test",
            "-c",
            "user.email=wrap-it@example.invalid",
        ])
        .args(["-c", "commit.gpgsign=false"])
        .args(args)
        .current_dir(dir)
        .env("GIT_CONFIG_GLOBAL", "/dev/null")
        .env("GIT_CONFIG_SYSTEM", "/dev/null")
        // A harness may export command-line-scope config; drop it so the fixture
        // sees the same config on every machine.
        .env_remove("GIT_CONFIG_PARAMETERS")
        .env_remove("GIT_CONFIG_COUNT")
        // Git's own identity variables out-rank `-c`, so drop them too: the
        // flags above are then the only identity this fixture offers, exactly as
        // on a runner that has no `user.name` at all.
        .env_remove("GIT_AUTHOR_NAME")
        .env_remove("GIT_AUTHOR_EMAIL")
        .env_remove("GIT_COMMITTER_NAME")
        .env_remove("GIT_COMMITTER_EMAIL")
        .env_remove("EMAIL")
        .output()
        .expect("run git");
    assert!(
        output.status.success(),
        "git {args:?} failed: {}",
        String::from_utf8_lossy(&output.stderr)
    );
    String::from_utf8_lossy(&output.stdout).trim().to_string()
}

/// Assert the commits made in `dir` carry the fixture's own identity.
///
/// Without this a commit silently borrows whatever the host supplies and the
/// fixture only fails on a runner that supplies nothing (observed as `fatal:
/// empty ident name` in CI), so the dependency has to be checked, not assumed.
fn assert_fixture_identity(dir: &Path) {
    let ident = git(dir, &["var", "GIT_AUTHOR_IDENT"]);
    assert!(
        ident.starts_with("Wrap It Test <wrap-it@example.invalid>"),
        "the fixture commit identity is not its own: {ident}"
    );
}

/// The scratch root the fixtures live under (`target/temp`, never the repo).
fn scratch(name: &str) -> PathBuf {
    let dir = Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("../../target/temp/wrap_it")
        .join(name);
    let _ = std::fs::remove_dir_all(&dir); // INTENTIONAL: the fixture may not exist yet
    std::fs::create_dir_all(&dir).expect("fixture dir");
    dir
}

/// A fresh git repository under `target/temp/wrap_it`, on `branch`. No commit
/// is made: an unborn branch already answers `symbolic-ref -q HEAD`.
fn repo_on(name: &str, branch: &str) -> PathBuf {
    let dir = scratch(name);
    git(
        &dir,
        &["init", "--quiet", &format!("--initial-branch={branch}")],
    );
    dir.canonicalize().expect("canonical")
}

/// A clone of a repository whose remote calls `trunk` its default branch, so
/// `refs/remotes/origin/HEAD` names it. Returns the clone.
fn clone_on_remote_default(name: &str) -> PathBuf {
    let root = scratch(name);
    let origin = root.join("origin.git");
    git(
        &root,
        &[
            "init",
            "--quiet",
            "--bare",
            "--initial-branch=trunk",
            origin.to_str().expect("utf-8 path"),
        ],
    );
    let seed = root.join("seed");
    git(
        &root,
        &["clone", "--quiet", origin.to_str().expect("utf-8"), "seed"],
    );
    assert_fixture_identity(&seed);
    git(&seed, &["commit", "--quiet", "--allow-empty", "-m", "init"]);
    git(&seed, &["push", "--quiet", "origin", "trunk"]);
    let work = root.join("work");
    git(
        &root,
        &["clone", "--quiet", origin.to_str().expect("utf-8"), "work"],
    );
    work.canonicalize().expect("canonical")
}

/// An app whose focused session works in a repository on `branch`.
fn app_in(dir: PathBuf) -> codemason_app_core::app::App {
    let mut app = support::make_app();
    let session = app
        .session_processor
        .session_manager
        .create_session(dir.clone())
        .expect("session");
    app.session.session_id = Some(session.id);
    app.session.directory = dir.clone();
    app.cwd_path = dir;
    app
}

/// An app whose focused session works in a repository on `branch`.
fn app_on(name: &str, branch: &str) -> (codemason_app_core::app::App, PathBuf) {
    let dir = repo_on(name, branch);
    (app_in(dir.clone()), dir)
}

/// Wait for the branch check the press spawned to land and be applied, holding
/// the frame that would apply it (the window does this in housekeeping).
async fn settle(app: &mut codemason_app_core::app::App) {
    for _ in 0..600 {
        if app.poll_wrap_it_result() {
            return;
        }
        tokio::time::sleep(std::time::Duration::from_millis(5)).await;
    }
    panic!(
        "the wrap it branch check did not land within 3s; status {:?}",
        app.status
    );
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

#[test]
fn test_wrap_it_reads_the_remote_default_branch_from_the_checkout() {
    // The clone's own `refs/remotes/origin/HEAD` is the answer, not a stored
    // project row: the read is fresh every time it is asked.
    let dir = clone_on_remote_default("default_branch_read");
    assert_eq!(
        default_branch_of(&dir),
        Ok(Some("trunk".to_string())),
        "the checkout names its remote's default branch"
    );
    // A checkout with no remote has no shared branch to guard.
    let local = repo_on("default_branch_none", "feature/local");
    assert_eq!(default_branch_of(&local), Ok(None));
}

#[tokio::test]
async fn test_wrap_it_refuses_on_a_protected_branch() {
    for branch in ["main", "master", "devel"] {
        let (mut app, _dir) = app_on(&format!("refused_{branch}"), branch);
        let before = app.session.messages.len();

        app.run_ui_command(UiCommand::WrapIt).await;
        settle(&mut app).await;

        assert_eq!(
            app.session.messages.len(),
            before,
            "{branch}: nothing is injected on a protected branch"
        );
        assert_eq!(app.input_queue_len(), 0, "{branch}: nothing is queued");
        assert_eq!(
            app.status,
            status_text::wrap_it_protected(branch),
            "{branch}: the refusal says the branch is protected, got {:?}",
            app.status
        );
    }
}

#[tokio::test]
async fn test_wrap_it_refuses_the_remotes_own_default_branch() {
    let dir = clone_on_remote_default("refused_trunk");
    let mut app = app_in(dir);
    let before = app.session.messages.len();

    app.run_ui_command(UiCommand::WrapIt).await;
    settle(&mut app).await;

    assert_eq!(app.session.messages.len(), before, "nothing is injected");
    assert_eq!(app.input_queue_len(), 0, "nothing is queued");
    assert_eq!(
        app.status,
        status_text::wrap_it_protected("trunk"),
        "the default branch is refused by name, got {:?}",
        app.status
    );
}

#[tokio::test]
async fn test_wrap_it_refuses_when_the_default_branch_cannot_be_established() {
    // A checkout with a remote and no `refs/remotes/origin/HEAD`, whose remote
    // cannot be asked either: the guard refuses rather than assuming the branch
    // is not shared.
    let dir = repo_on("unknown_default", "feature/unknown");
    git(
        &dir,
        &["remote", "add", "origin", "file:///nonexistent/wrap.git"],
    );
    let mut app = app_in(dir);
    let before = app.session.messages.len();

    app.run_ui_command(UiCommand::WrapIt).await;
    settle(&mut app).await;

    assert_eq!(app.session.messages.len(), before, "nothing is injected");
    assert_eq!(app.input_queue_len(), 0, "nothing is queued");
    assert!(
        app.status
            .contains(&status_text::record_default_branch("origin")),
        "the refusal says how to record the default branch, got {:?}",
        app.status
    );
}

#[tokio::test]
async fn test_wrap_it_injects_the_instruction_on_a_feature_branch() {
    let (mut app, _dir) = app_on("feature_branch", "feature/wrap-it");
    // INTENTIONAL: the prompt is what the session records; the turn it opens
    // has no provider in this fixture and reports that on its own.
    app.session.selected_model = Some("unregistered-test-model".to_string());
    let before = app.session.messages.len();

    app.run_ui_command(UiCommand::WrapIt).await;
    settle(&mut app).await;

    let last = app.session.messages.last().expect("the injected message");
    assert_eq!(app.session.messages.len(), before + 1);
    assert_eq!(last.text_content(), WRAP_IT_PROMPT);
    assert!(
        !app.status.contains(status_text::PROTECTED_BRANCH),
        "a feature branch is not refused, got {:?}",
        app.status
    );
    // The instruction is the app's, not the user's: it never joins the
    // input history, which is what Up/Down recall walks.
    assert!(
        !app.input_history.iter().any(|h| h == WRAP_IT_PROMPT),
        "the injected instruction is not a recalled prompt"
    );
    // The instruction says what to leave alone, so a shared checkout's
    // unrelated edits are not swept into the commit and published.
    assert!(
        WRAP_IT_PROMPT.contains("did not touch in this session"),
        "the instruction scopes the commit to this session's own changes"
    );
}

#[tokio::test]
async fn test_wrap_it_queues_behind_a_running_turn() {
    let (mut app, _dir) = app_on("queued", "feature/queued");
    app.session.is_processing = true;
    let before = app.session.messages.len();

    app.run_ui_command(UiCommand::WrapIt).await;
    settle(&mut app).await;

    assert_eq!(app.input_queue_len(), 1, "the instruction is queued");
    assert_eq!(app.session.messages.len(), before, "no turn was started");
    let queued = app.session.input_queue.front().expect("queued entry");
    assert_eq!(queued.text, WRAP_IT_PROMPT);
}

#[tokio::test]
async fn test_wrap_it_drops_a_queued_instruction_when_the_branch_changes() {
    // The running turn switches the checkout onto a shared branch after the
    // press passed its own check: the queued instruction is dropped instead of
    // asking for a commit and push from a branch this action refuses.
    let (mut app, dir) = app_on("queued_branch_change", "feature/queued-then-main");
    app.session.is_processing = true;
    app.run_ui_command(UiCommand::WrapIt).await;
    settle(&mut app).await;
    assert_eq!(app.input_queue_len(), 1, "the instruction is queued");

    // What the running turn does: check out `main`.
    git(&dir, &["symbolic-ref", "HEAD", "refs/heads/main"]);
    app.session.is_processing = false;
    let before = app.session.messages.len();

    app.advance_input_queue().await;

    assert_eq!(
        app.input_queue_len(),
        0,
        "the dropped entry is not requeued"
    );
    assert_eq!(app.session.messages.len(), before, "no turn was started");
    assert_eq!(
        app.status,
        status_text::wrap_it_dropped("main"),
        "the drop says the branch is protected, got {:?}",
        app.status
    );
}

#[tokio::test]
async fn test_wrap_it_drops_a_check_that_lands_after_a_session_switch() {
    // The verdict belongs to the session that was focused when it was pressed.
    let (mut app, _dir) = app_on("session_switch", "feature/session-switch");
    let before = app.session.messages.len();

    app.run_ui_command(UiCommand::WrapIt).await;
    app.session.session_id = Some("another-session".to_string());
    settle(&mut app).await;

    assert_eq!(
        app.session.messages.len(),
        before,
        "the instruction does not land in the session the reader moved to"
    );
    assert_eq!(app.input_queue_len(), 0);
}

#[tokio::test]
async fn test_wrap_it_queued_behind_compaction_runs_when_compaction_ends() {
    // `/compact` leaves the boundary busy and emits no `MessageEnd`, so the
    // entry queued behind it has to be released by the compaction poll.
    let (mut app, _dir) = app_on("behind_compaction", "feature/behind-compaction");
    app.session.selected_model = Some("unregistered-test-model".to_string());
    app.session.is_processing = true;
    app.run_ui_command(UiCommand::WrapIt).await;
    settle(&mut app).await;
    assert_eq!(app.input_queue_len(), 1, "the instruction is queued");

    // The queued `/compact` ran: the boundary is owned by compaction.
    app.session.is_processing = false;
    app.session.compact_in_progress = true;
    {
        let mut guard = app.session.compact_result.lock().expect("compact slot");
        *guard = Some(Ok(Vec::new()));
    }

    app.poll_compaction_result();
    assert!(
        app.session.queue_awaits_drain,
        "the compaction poll asks for the queue to be drained"
    );
    // The compaction replaced the in-memory history, so the count the dispatch
    // is measured against is taken after it.
    let before = app.session.messages.len();

    app.resume_queue_after_compaction().await;

    assert!(
        !app.session.queue_awaits_drain,
        "the marker is consumed by the drain"
    );
    assert_eq!(app.input_queue_len(), 0, "the queued entry ran");
    assert_eq!(app.session.messages.len(), before + 1);
}

#[test]
fn test_wrap_it_counts_the_running_check_as_outstanding_work() {
    // The slot is `None` while the blocking git check runs, so a second press
    // must be recognised by the worker's own handle on the slot; otherwise two
    // presses run competing checks and the window, seeing nothing outstanding,
    // may stop waking before either verdict is applied.
    let (app, _dir) = app_on("wrap_it_outstanding", "feature/outstanding");
    assert!(
        !app.has_pending_work(),
        "an idle app has nothing to wait for"
    );

    // Stand in for the spawned press: the worker's clone is the only thing that
    // keeps the slot alive while it runs.
    let worker = std::sync::Arc::clone(&app.wrap_it_check);
    assert!(
        app.has_pending_work(),
        "a press holding the slot is work the pass is waiting on"
    );
    drop(worker);
    assert!(
        !app.has_pending_work(),
        "with the worker gone and nothing deposited, the app may sleep"
    );
}

/// A clone on `feature/child`, cut from `feature/parent`, whose remote also has
/// `trunk` (its default) and `other`. The child has no commit of its own.
fn clone_on_child_branch(name: &str) -> PathBuf {
    let dir = clone_on_remote_default(name);
    git(&dir, &["push", "--quiet", "origin", "trunk:other"]);
    git(&dir, &["switch", "--quiet", "-c", "feature/parent"]);
    git(
        &dir,
        &["commit", "--quiet", "--allow-empty", "-m", "parent"],
    );
    git(&dir, &["push", "--quiet", "origin", "feature/parent"]);
    git(&dir, &["switch", "--quiet", "-c", "feature/child"]);
    dir
}

#[tokio::test]
async fn test_wrap_it_targets_start_with_the_parent_branch() {
    let dir = clone_on_child_branch("targets_parent");
    let expected = ["feature/parent", "trunk", "other"];

    // Work that is not committed yet: the child is still part of its parent.
    std::fs::write(dir.join("work.txt"), "work").expect("write");
    assert_eq!(
        wrap_targets(dir.clone()).await.branches,
        expected,
        "uncommitted"
    );

    // The same choice once it is committed, and once the child is pushed: the
    // branch itself is never a target.
    git(&dir, &["add", "work.txt"]);
    git(&dir, &["commit", "--quiet", "-m", "work"]);
    assert_eq!(
        wrap_targets(dir.clone()).await.branches,
        expected,
        "committed"
    );
    git(&dir, &["push", "--quiet", "origin", "feature/child"]);
    assert_eq!(wrap_targets(dir).await.branches, expected, "pushed");
}

#[tokio::test]
async fn test_wrap_it_reports_a_shared_branch_instead_of_withholding_it() {
    // No remote: no branch to merge into, and nothing shared to guard.
    let local = repo_on("targets_no_remote", "feature/local");
    let targets = wrap_targets(local).await;
    assert_eq!(targets.branch.as_deref(), Some("feature/local"));
    assert!(targets.branches.is_empty(), "no remote");
    assert!(!targets.protected, "a feature branch is not shared");

    // The remote's own default branch comes back as shared rather than as no
    // answer at all, so a frontend can name it before it pushes it.
    let shared = clone_on_remote_default("targets_on_default");
    let targets = wrap_targets(shared).await;
    assert_eq!(targets.branch.as_deref(), Some("trunk"));
    assert!(targets.protected, "the remote's default branch is shared");
}

#[tokio::test]
async fn test_wrap_it_confirmed_wraps_a_shared_branch() {
    // The dialog asked, and the person said yes: the shared branch is wrapped,
    // which is the one path that lets it through (`wrap_it_into_confirmed`).
    let (mut app, _dir) = app_on("confirmed_main", "main");
    app.session.selected_model = Some("unregistered-test-model".to_string());
    let before = app.session.messages.len();

    app.wrap_it_into_confirmed("main".to_string(), None);
    settle(&mut app).await;

    let last = app.session.messages.last().expect("the injected message");
    assert_eq!(app.session.messages.len(), before + 1);
    assert_eq!(last.text_content(), WRAP_IT_PROMPT);
    assert_eq!(app.input_queue_len(), 0, "the turn started, not queued");
    assert!(
        !app.status.contains(status_text::PROTECTED_BRANCH),
        "the confirmed branch is not refused, got {:?}",
        app.status
    );
}

#[tokio::test]
async fn test_wrap_it_confirmed_for_another_branch_is_refused() {
    // The dialog named `main`; by the time the check lands the checkout is on
    // `devel`. The consent was for a branch the person read about, so it is not
    // spent on this one.
    let (mut app, dir) = app_on("confirmed_other_branch", "main");
    app.session.selected_model = Some("unregistered-test-model".to_string());
    app.wrap_it_into_confirmed("main".to_string(), None);
    git(&dir, &["symbolic-ref", "HEAD", "refs/heads/devel"]);
    settle(&mut app).await;

    assert_eq!(app.session.messages.len(), 0, "nothing is injected");
    assert_eq!(app.input_queue_len(), 0, "nothing is queued");
    assert_eq!(
        app.status,
        status_text::wrap_it_protected("devel"),
        "the branch nobody was asked about is refused, got {:?}",
        app.status
    );
}

#[tokio::test]
async fn test_wrap_it_confirmed_waits_for_a_free_boundary_instead_of_queueing() {
    // A confirmation belongs to the branch the person read about, and a queued entry
    // is checked again later against a checkout that can have moved. So a confirmed
    // wrap is never queued - one entry's consent cannot be spent by another's.
    let (mut app, _dir) = app_on("confirmed_busy", "main");
    app.session.is_processing = true;
    app.wrap_it_into_confirmed("main".to_string(), None);
    settle(&mut app).await;

    assert_eq!(app.input_queue_len(), 0, "nothing is queued");
    assert!(
        app.status.contains("a turn is running"),
        "the status says to wrap again when the turn ends, got {:?}",
        app.status
    );
}

#[tokio::test]
async fn test_wrap_it_confirmed_on_the_remote_default_asks_for_the_push_alone() {
    // `autofix_add` refuses a request whose branch is the remote's default, so the
    // instruction must not promise one: it asks for the commit and the push only.
    let dir = clone_on_remote_default("confirmed_trunk");
    let mut app = app_in(dir);
    app.session.selected_model = Some("unregistered-test-model".to_string());
    app.wrap_it_into_confirmed("trunk".to_string(), None);
    settle(&mut app).await;

    let last = app.session.messages.last().expect("the injected message");
    assert_eq!(last.text_content(), default_branch_prompt());
    assert!(
        last.text_content().contains("Do not call `autofix_add`"),
        "{}",
        last.text_content()
    );
    assert_ne!(
        last.text_content(),
        WRAP_IT_PROMPT,
        "a request cannot be opened from the remote's default branch"
    );
}

#[tokio::test]
async fn test_wrap_it_unconfirmed_queued_press_still_drops_a_shared_branch() {
    // Without the answer, a press on a shared branch is refused where it always was
    // and nothing reaches the queue, so no entry can inherit a confirmation.
    let (mut app, _dir) = app_on("unconfirmed_queued", "main");
    app.session.is_processing = true;
    app.wrap_it_into(None);
    settle(&mut app).await;
    assert_eq!(app.input_queue_len(), 0, "the press is refused");
    assert_eq!(
        app.status,
        status_text::wrap_it_protected("main"),
        "the refusal names the branch, got {:?}",
        app.status
    );

    app.session.is_processing = false;
    let before = app.session.messages.len();
    app.advance_input_queue().await;

    assert_eq!(app.session.messages.len(), before, "no turn was started");
}

#[tokio::test]
async fn test_wrap_it_into_names_the_chosen_target() {
    let (mut app, _dir) = app_on("chosen_target", "feature/chosen");
    app.session.is_processing = true;

    app.wrap_it_into(Some("release/2".to_string()));
    settle(&mut app).await;

    // Queued behind the running turn, the instruction keeps the choice.
    let queued = app.session.input_queue.front().expect("queued entry");
    assert_eq!(queued.text, wrap_prompt(Some("release/2")));
    assert!(queued.text.starts_with(WRAP_IT_PROMPT));
    assert!(
        queued
            .text
            .contains("Pass `release/2` to `autofix_add` as `base`"),
        "{}",
        queued.text
    );
    assert_eq!(wrap_prompt(None), WRAP_IT_PROMPT);
}

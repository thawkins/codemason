//! Background `git status` calls never take the user's `index.lock`.
//!
//! `git status` rewrites the index through `index.lock` when a file's cached
//! stat data is stale. These calls run under a timeout that kills git, and a
//! kill during the rewrite left the lock behind, so the user's next `git add`
//! or `git commit` failed with "Unable to create ... index.lock: File exists".
//!
//! Racing a kill against git is not repeatable, so the tests check the cause:
//! an index that is byte-identical after the call was not rewritten.

use std::path::{Path, PathBuf};
use std::process::Command;
use std::time::{Duration, SystemTime};

use codemason_agent::agent::{AgentInfo, build_system_prompt, collect_prompt_context};
use codemason_agent::project::worktree::worktree_is_dirty;
use codemason_agent::tool::autofix_add::has_uncommitted_changes;

/// Runs git in `dir` with no user or system config, asserting success.
fn git(dir: &Path, args: &[&str]) {
    let output = Command::new("git")
        .args(args)
        .current_dir(dir)
        .env("GIT_CONFIG_GLOBAL", "/dev/null")
        .env("GIT_CONFIG_SYSTEM", "/dev/null")
        .env("GIT_AUTHOR_NAME", "Index Author")
        .env("GIT_AUTHOR_EMAIL", "author@example.invalid")
        .env("GIT_COMMITTER_NAME", "Index Author")
        .env("GIT_COMMITTER_EMAIL", "author@example.invalid")
        .env_remove("GIT_OPTIONAL_LOCKS")
        .output()
        .expect("run git");
    assert!(output.status.success(), "git {args:?} failed: {output:?}");
}

/// A repository with one untracked file, and one committed file whose stat
/// data in the index is stale, so a plain `git status` rewrites the index.
struct StaleIndexRepo {
    dir: tempfile::TempDir,
}

impl StaleIndexRepo {
    fn new() -> Self {
        let scratch = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../target/temp");
        std::fs::create_dir_all(&scratch).expect("scratch root");
        let dir = tempfile::Builder::new()
            .prefix("git_status_index_lock")
            .tempdir_in(&scratch)
            .expect("repo dir");
        let repo = Self { dir };
        let tracked = repo.path().join("tracked.txt");
        git(repo.path(), &["init", "--quiet", "--initial-branch=trunk"]);
        std::fs::write(&tracked, "fixture\n").expect("write tracked");
        git(repo.path(), &["add", "tracked.txt"]);
        git(repo.path(), &["commit", "--quiet", "-m", "first commit"]);
        std::fs::write(repo.path().join("untracked.txt"), "new\n").expect("write untracked");
        std::fs::File::options()
            .write(true)
            .open(&tracked)
            .and_then(|file| file.set_modified(SystemTime::now() - Duration::from_hours(1)))
            .expect("age the tracked file");
        repo
    }

    fn path(&self) -> &Path {
        self.dir.path()
    }

    fn index(&self) -> Vec<u8> {
        let index: PathBuf = self.path().join(".git/index");
        std::fs::read(index).expect("read index")
    }

    /// Asserts that `read` leaves the index alone, and that a plain
    /// `git status` would not have (so the check cannot pass on a fresh index).
    fn assert_not_rewritten_by(&self, read: impl FnOnce(&Path)) {
        let before = self.index();
        read(self.path());
        assert!(
            self.index() == before,
            "git status took index.lock and rewrote the index"
        );
        git(self.path(), &["status", "--short"]);
        assert!(self.index() != before, "the fixture's index was not stale");
    }
}

fn block_on<F: Future>(future: F) -> F::Output {
    tokio::runtime::Runtime::new()
        .expect("runtime")
        .block_on(future)
}

#[test]
fn test_git_status_index_lock_agent_loop_context() {
    // Git context is a process-wide switch other tests turn off under this lock.
    let _lock = crate::global_env_lock();
    StaleIndexRepo::new().assert_not_rewritten_by(|dir| {
        let (git, ..) = block_on(collect_prompt_context(dir));
        assert!(
            git.contains("?? untracked.txt"),
            "status did not run: {git}"
        );
    });
}

#[test]
fn test_git_status_index_lock_sync_context() {
    let _lock = crate::global_env_lock();
    StaleIndexRepo::new().assert_not_rewritten_by(|dir| {
        let prompt = build_system_prompt(&AgentInfo::new("general", "General"), dir, "", None);
        assert!(
            prompt.contains("?? untracked.txt"),
            "status did not run: {prompt}"
        );
    });
}

#[test]
fn test_git_status_index_lock_worktree_is_dirty() {
    StaleIndexRepo::new().assert_not_rewritten_by(|dir| {
        assert_eq!(worktree_is_dirty(dir), Ok(true));
    });
}

#[test]
fn test_git_status_index_lock_autofix_uncommitted_changes() {
    StaleIndexRepo::new().assert_not_rewritten_by(|dir| {
        assert_eq!(block_on(has_uncommitted_changes(dir)), Some(true));
    });
}

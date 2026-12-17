//! Review worktrees (spec `prreview`, T-007: FR-013, FR-025, FR-034).
//!
//! A review runs in a temporary worktree detached at the pull request's head
//! commit, so it works while the head branch is checked out in the project and
//! leaves the project's own branch and status alone. Removing it discards
//! whatever the review left behind.

#[path = "support/project_fixture.rs"]
mod project_fixture;

use std::path::Path;

use codemason_agent::project::Project;
use codemason_agent::project::worktree::{
    comparable_path, create_review_worktree, list_worktrees, remove_review_worktree,
    review_worktree_path,
};
use project_fixture::{Managers, fixture_dir, git, init_repo, managers};

/// A repository with one commit on `main`, registered as a project.
fn project_in(m: &Managers, base: &Path) -> Project {
    let repo = base.join("repo");
    init_repo(&repo);
    m.projects.resolve_for_dir(&repo).expect("project")
}

/// Runs `git` in `dir` without panicking on failure, returning success and
/// trimmed stdout.
fn head_branch(dir: &Path) -> String {
    git(dir, &["rev-parse", "--abbrev-ref", "HEAD"])
}

fn head_sha(dir: &Path) -> String {
    git(dir, &["rev-parse", "HEAD"])
}

fn worktree_paths(project: &Project) -> Vec<std::path::PathBuf> {
    list_worktrees(project)
        .expect("worktree list")
        .into_iter()
        .map(|entry| comparable_path(&entry.path))
        .collect()
}

/// `text` with CRLF line endings folded to LF.
///
/// The fixture commits LF bytes, but a Windows checkout writes a checked-out
/// blob with the platform's line endings (`core.autocrlf` turns LF into CRLF
/// on checkout), so a test comparing the content of a file git wrote to disk
/// compares it through this and not its raw bytes.
fn lf(text: &str) -> String {
    text.replace("\r\n", "\n")
}

#[test]
fn test_review_worktree_is_detached_at_the_commit_while_head_branch_is_checked_out() {
    let base = fixture_dir("review_worktree_detached");
    let m = managers();
    let project = project_in(&m, &base);
    // A second commit on `main`, which stays checked out in the project.
    std::fs::write(project.worktree.join("second.txt"), "second\n").expect("write");
    git(&project.worktree, &["add", "second.txt"]);
    git(&project.worktree, &["commit", "--quiet", "-m", "second"]);
    let head = head_sha(&project.worktree);
    let root = base.join("trees");

    let path = create_review_worktree(&project, 42, &head, &root).expect("review worktree");

    assert_eq!(
        path.file_name().and_then(|n| n.to_str()),
        Some(format!("pr-42-{}", &head[..8]).as_str())
    );
    assert_eq!(
        path,
        review_worktree_path(&root, &project, 42, &head)
            .canonicalize()
            .expect("canonical review worktree path")
    );
    assert!(
        path.join("second.txt").is_file(),
        "the worktree holds the head commit's tree"
    );
    assert_eq!(
        head_branch(&path),
        "HEAD",
        "the worktree is detached, not on a branch"
    );
    assert_eq!(head_sha(&path), head);

    assert_eq!(
        head_branch(&project.worktree),
        "main",
        "the project's branch is unchanged"
    );
    assert_eq!(head_sha(&project.worktree), head);
    assert_eq!(
        git(&project.worktree, &["status", "--porcelain"]),
        "",
        "the project's status is unchanged"
    );
    assert_eq!(
        worktree_paths(&project),
        vec![comparable_path(&path)],
        "git lists just the review worktree (the project checkout is excluded)"
    );
}

#[test]
fn test_review_worktree_removal_discards_changes_and_leaves_project_untouched() {
    let base = fixture_dir("review_worktree_remove");
    let m = managers();
    let project = project_in(&m, &base);
    let head = head_sha(&project.worktree);
    let path = create_review_worktree(&project, 7, &head, &base.join("trees")).expect("review");

    // Leave every kind of change a reviewing agent might make in the worktree.
    std::fs::write(path.join("README.md"), "modified in the review\n").expect("write");
    std::fs::write(path.join("untracked.txt"), "agent output\n").expect("write");
    git(&path, &["add", "README.md"]);
    git(&path, &["commit", "--quiet", "-m", "agent commit"]);

    remove_review_worktree(&project, &path).expect("forced removal");

    assert!(!path.exists(), "the review worktree directory is gone");
    assert!(
        worktree_paths(&project).is_empty(),
        "no review worktree is left in git's list"
    );
    assert_eq!(head_branch(&project.worktree), "main");
    assert_eq!(git(&project.worktree, &["status", "--porcelain"]), "");
    assert_eq!(
        lf(&std::fs::read_to_string(project.worktree.join("README.md")).expect("read")),
        "fixture\n",
        "the project's own checkout is untouched"
    );

    // Removing an already-removed worktree is a no-op.
    remove_review_worktree(&project, &path).expect("second removal");
}

#[test]
fn test_review_worktree_replaces_a_leftover_at_its_path() {
    let base = fixture_dir("review_worktree_leftover");
    let m = managers();
    let project = project_in(&m, &base);
    let head = head_sha(&project.worktree);
    let root = base.join("trees");

    let path = create_review_worktree(&project, 12, &head, &root).expect("first");
    std::fs::write(path.join("README.md"), "dirty\n").expect("write");
    std::fs::write(path.join("left-behind.txt"), "x").expect("write");

    // A leftover at the same path - even a dirty one - is replaced.
    let again = create_review_worktree(&project, 12, &head, &root).expect("replace leftover");
    assert_eq!(again, path);
    assert_eq!(
        lf(&std::fs::read_to_string(path.join("README.md")).expect("read")),
        "fixture\n",
        "the replacement is a fresh checkout"
    );
    assert!(!path.join("left-behind.txt").exists());

    // The directory was deleted by hand, leaving a stale git record: creating
    // again succeeds and the record is pruned.
    std::fs::remove_dir_all(&path).expect("simulate a directory deleted by hand");
    let after_deleted_dir =
        create_review_worktree(&project, 12, &head, &root).expect("recreate after deleted dir");
    assert_eq!(after_deleted_dir, path);
    assert!(path.join("README.md").is_file());

    // A plain directory git knows nothing about at the path is cleared too.
    remove_review_worktree(&project, &path).expect("remove first");
    std::fs::create_dir_all(&path).expect("plain leftover");
    std::fs::write(path.join("stray.txt"), "x").expect("write");
    let after_plain_dir =
        create_review_worktree(&project, 12, &head, &root).expect("replace plain leftover");
    assert_eq!(after_plain_dir, path);
    assert!(!path.join("stray.txt").exists());
    assert!(path.join("README.md").is_file());
}

#[test]
fn test_review_worktree_rejects_unusable_requests() {
    let base = fixture_dir("review_worktree_rejects");
    let m = managers();
    let project = project_in(&m, &base);
    let root = base.join("trees");

    let empty = create_review_worktree(&project, 1, "", &root).expect_err("empty commit");
    assert!(empty.to_string().contains("must not be empty"), "{empty}");
    for bad in ["-f", "--detach"] {
        let err = create_review_worktree(&project, 1, bad, &root).expect_err("rejected commit");
        assert!(
            err.to_string()
                .contains("parsed by the downstream command as an option"),
            "{err}"
        );
    }
    let missing = create_review_worktree(
        &project,
        1,
        "deadbeefdeadbeefdeadbeefdeadbeefdeadbeef",
        &root,
    )
    .expect_err("unknown commit");
    assert!(
        missing
            .to_string()
            .contains("not in the project repository"),
        "{missing}"
    );
    assert!(!root.exists(), "nothing was created for a rejected commit");

    let plain = m
        .projects
        .resolve_for_dir(&base.join("not-a-repo"))
        .expect("plain project");
    let err = create_review_worktree(&plain, 1, "HEAD", &root).expect_err("not a git checkout");
    assert!(err.to_string().contains("not a git checkout"), "{err}");
}

#[test]
fn test_review_worktree_checks_out_a_fetched_pull_request_commit() {
    let base = fixture_dir("review_worktree_fetched");
    // A bare origin with the commit a pull request points at.
    let seed = base.join("seed");
    init_repo(&seed);
    git(&base, &["clone", "--quiet", "--bare", "seed", "origin.git"]);
    let repo = base.join("repo");
    git(&base, &["clone", "--quiet", "origin.git", "repo"]);
    // The pull request's head commit: made in another clone and published as
    // refs/pull/9/head, as GitHub exposes a pull request from a fork.
    let fork = base.join("fork");
    git(&base, &["clone", "--quiet", "origin.git", "fork"]);
    std::fs::write(fork.join("fork.txt"), "from the fork\n").expect("write");
    git(&fork, &["add", "fork.txt"]);
    git(&fork, &["commit", "--quiet", "-m", "fork change"]);
    let fork_head = head_sha(&fork);
    git(
        &fork,
        &["push", "--quiet", "origin", "HEAD:refs/pull/9/head"],
    );

    git(&repo, &["fetch", "--quiet", "origin", "pull/9/head"]);
    let fetched = git(&repo, &["rev-parse", "FETCH_HEAD"]);
    assert_eq!(
        fetched, fork_head,
        "the fetched commit is the pull request head"
    );

    let m = managers();
    let project = m.projects.resolve_for_dir(&repo).expect("project");
    assert_eq!(head_branch(&project.worktree), "main");

    let path = create_review_worktree(&project, 9, &fetched, &base.join("trees"))
        .expect("worktree at fetched commit");

    assert_eq!(head_sha(&path), fork_head);
    assert!(
        path.join("fork.txt").is_file(),
        "the worktree holds the fetched pull request commit"
    );
    assert_eq!(head_branch(&path), "HEAD");
    assert_eq!(head_branch(&project.worktree), "main");
    assert_eq!(git(&project.worktree, &["status", "--porcelain"]), "");
}

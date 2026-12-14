//! Git branch creation for the branch-per-spec workflow (FR-009).
//!
//! When `sdd.branch_per_spec` is enabled in `codemason.json`, the `/spec specify`
//! command calls [`create_spec_branch`] to isolate spec work on a dedicated
//! git branch named `spec/<specname>`.
//!
//! The function is deliberately tolerant: if the working directory is not a
//! git repository or the branch already exists, spec creation proceeds
//! without branching.

use std::path::Path;
use std::process::Command;

/// Outcome of a branch-creation attempt.
///
/// Returned by [`create_spec_branch`] so callers can surface an appropriate
/// user-facing message without inspecting stderr.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum BranchResult {
    /// Branch was created and checked out successfully.
    Created {
        /// The full branch name (e.g. `spec/my-feature`).
        branch_name: String,
    },
    /// The working directory is not inside a git repository.
    NotARepo,
    /// A branch with this name already exists.
    AlreadyExists {
        /// The full branch name.
        branch_name: String,
    },
    /// A git command failed for an unexpected reason.
    Failed {
        /// Human-readable error detail.
        msg: String,
    },
}

/// Build the conventional branch name for a spec: `spec/<specname>`.
///
/// # Example
/// ```
/// # use codemason_specs::git::spec_branch_name;
/// assert_eq!(spec_branch_name("my-feature"), "spec/my-feature");
/// ```
#[must_use]
pub fn spec_branch_name(specname: &str) -> String {
    format!("spec/{specname}")
}

/// Attempt to create and check out a git branch named `spec/<specname>` in
/// the given working directory.
///
/// This is a best-effort operation:
/// - If the directory is not inside a git work tree, returns
///   [`BranchResult::NotARepo`] and spec creation proceeds without branching.
/// - If the branch already exists, returns [`BranchResult::AlreadyExists`].
/// - If `git checkout -b` fails for any other reason, returns
///   [`BranchResult::Failed`] with the stderr output.
///
/// # Arguments
/// * `specname` - The spec identifier (used to derive the branch name).
/// * `working_dir` - The directory in which to run git commands (typically
///   the project root).
///
/// # Returns
/// A [`BranchResult`] indicating the outcome.
pub fn create_spec_branch(specname: &str, working_dir: &Path) -> BranchResult {
    let branch_name = spec_branch_name(specname);

    // Check whether we are inside a git work tree.
    let is_repo = Command::new("git")
        .args(["rev-parse", "--is-inside-work-tree"])
        .current_dir(working_dir)
        .output();

    let is_repo = matches!(is_repo, Ok(o) if o.status.success());

    if !is_repo {
        return BranchResult::NotARepo;
    }

    // Check whether the branch already exists.
    let branch_exists = Command::new("git")
        .args(["rev-parse", "--verify", &branch_name])
        .current_dir(working_dir)
        .output();

    let branch_exists = matches!(branch_exists, Ok(o) if o.status.success());

    if branch_exists {
        return BranchResult::AlreadyExists { branch_name };
    }

    // Create and check out the new branch.
    let output = Command::new("git")
        .args(["checkout", "-b", &branch_name])
        .current_dir(working_dir)
        .output();

    match output {
        Ok(o) if o.status.success() => BranchResult::Created { branch_name },
        Ok(o) => {
            let stderr = String::from_utf8_lossy(&o.stderr).trim().to_string();
            BranchResult::Failed {
                msg: if stderr.is_empty() {
                    format!("git checkout -b {branch_name} failed")
                } else {
                    stderr
                },
            }
        }
        Err(e) => BranchResult::Failed {
            msg: format!("failed to execute git: {e}"),
        },
    }
}

/// Most lines of `git diff --stat` output [`changes_since`] keeps, so a large
/// refactor cannot crowd the spec out of the converge prompt.
const MAX_CHANGE_LINES: usize = 200;

/// Describe the files changed in `working_dir` since `since` (Unix seconds,
/// when implementation started), for the `/spec converge` prompt.
///
/// The base is the last commit made before `since`; the result is
/// `git diff --stat <base>` (committed and uncommitted changes) followed by
/// untracked files marked `(new, untracked)`. Best effort: when there is no
/// start time, no repository or no earlier commit, it returns a sentence
/// saying so, and the agent searches the repository instead.
///
/// # Arguments
/// * `working_dir` - The project root.
/// * `since` - When implementation started, from
///   [`crate::converge::implementation_start`].
pub fn changes_since(working_dir: &Path, since: Option<u64>) -> String {
    let Some(since) = since else {
        return "(the spec has never been in_progress, so there is no start point; \
                search the repository for each requirement)"
            .to_string();
    };
    let run = |args: &[&str]| -> Option<String> {
        let out = Command::new("git")
            .args(args)
            .current_dir(working_dir)
            .output()
            .ok()?; // no-error-ok: git missing is reported as "not a git repository"
        out.status
            .success()
            .then(|| String::from_utf8_lossy(&out.stdout).into_owned())
    };
    if run(&["rev-parse", "--is-inside-work-tree"]).is_none() {
        return "(not a git repository; search the repository for each requirement)".to_string();
    }
    let before = format!("--before=@{since}");
    let base = run(&["rev-list", "-1", &before, "HEAD"]).unwrap_or_default();
    let base = base.trim();
    if base.is_empty() {
        return "(no commit before implementation started; search the repository \
                for each requirement)"
            .to_string();
    }
    let mut lines: Vec<String> = run(&["diff", "--stat=100", base])
        .unwrap_or_default()
        .lines()
        .map(str::to_string)
        .collect();
    lines.extend(
        run(&["ls-files", "--others", "--exclude-standard"])
            .unwrap_or_default()
            .lines()
            .map(|f| format!(" {f} (new, untracked)")),
    );
    if lines.is_empty() {
        return format!("(no changes since commit {base})");
    }
    let total = lines.len();
    if total > MAX_CHANGE_LINES {
        lines.truncate(MAX_CHANGE_LINES);
        lines.push(format!("... {} more line(s)", total - MAX_CHANGE_LINES));
    }
    format!("Changes since commit {base}:\n{}", lines.join("\n"))
}

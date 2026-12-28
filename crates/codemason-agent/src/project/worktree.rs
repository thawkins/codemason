//! Session-owned git worktrees (spec `projects`, T-006).
//!
//! A session may work in its own checkout of the project's repository at a
//! chosen branch, created with `git worktree add` under a root directory
//! outside the project. The worktree is never removed implicitly: archiving
//! a session leaves it on disk, and [`prune_worktrees`] removes only clean
//! worktrees of archived sessions, never with `--force`. A forced removal
//! ([`remove_worktree`] with `force`) drops both of those guards and is
//! reachable only from the Cleanup dialog's Force checkbox, where a person
//! ticked it for the row.
//!
//! Every git call goes through the timeout-bounded runner in
//! `codemason-tools-vcs`.

use std::path::{Path, PathBuf};

use anyhow::{Context, Result, bail};
use codemason_storage::Storage;
use codemason_tools_vcs::git::{reject_option_like, run_git_output};

use super::Project;

/// Why a worktree with changes a commit would pick up is kept.
pub const UNCOMMITTED_CHANGES: &str = "has uncommitted changes";

/// Why no worktree is made for `branch`: git takes no such branch name.
#[must_use]
pub fn invalid_branch_name(branch: &str) -> String {
    format!("'{branch}' is not a valid branch name")
}

/// Why no second worktree is made for `branch`: it has the one at `path`.
#[must_use]
pub fn worktree_exists(branch: &str, path: &Path) -> String {
    format!(
        "a worktree for branch '{branch}' already exists at {}",
        path.display()
    )
}

/// Runs git in `dir`, returning trimmed stdout on success and the trimmed
/// stderr as the error otherwise.
fn git(args: &[&str], dir: &Path) -> Result<String> {
    let output = run_git_output(args, dir)?;
    if output.success {
        Ok(String::from_utf8_lossy(&output.stdout).trim().to_string())
    } else {
        bail!(
            "git {} failed: {}",
            args.first().copied().unwrap_or_default(),
            String::from_utf8_lossy(&output.stderr).trim()
        )
    }
}

/// Whether a git query succeeds in `dir`.
fn git_ok(args: &[&str], dir: &Path) -> bool {
    run_git_output(args, dir).is_ok_and(|o| o.success)
}

/// Turns arbitrary text into one safe path component: ASCII letters, digits,
/// `.`, `_` and `-` are kept, every other run of characters becomes one `-`.
///
/// # Examples
///
/// ```
/// use codemason_agent::project::worktree::path_slug;
///
/// assert_eq!(path_slug("feature/add login"), "feature-add-login");
/// assert_eq!(path_slug("../.."), "worktree");
/// ```
#[must_use]
pub fn path_slug(text: &str) -> String {
    let mut slug = String::with_capacity(text.len());
    for c in text.chars() {
        if c.is_ascii_alphanumeric() || c == '_' || c == '-' || c == '.' {
            slug.push(c);
        } else if !slug.ends_with('-') {
            slug.push('-');
        }
    }
    let slug = slug.trim_matches(|c| c == '-' || c == '.').to_string();
    if slug.is_empty() {
        "worktree".to_string()
    } else {
        slug
    }
}

/// The directory a session worktree for `branch` of `project` lives in,
/// under `root`. The project's id keeps two projects with the same name
/// apart.
#[must_use]
pub fn session_worktree_path(root: &Path, project: &Project, branch: &str) -> PathBuf {
    let short_id: String = project.id.chars().take(8).collect();
    root.join(format!("{}-{short_id}", path_slug(&project.name)))
        .join(path_slug(branch))
}

/// The default root for session worktrees: `worktrees/` in the codemason data
/// directory, or `None` when the platform has no data directory.
#[must_use]
pub fn default_worktree_root() -> Option<PathBuf> {
    dirs::data_dir().map(|d| d.join("codemason").join("worktrees"))
}

/// Creates a git worktree of the project's repository at `branch`.
///
/// The branch is taken, in order, from: an existing local branch; the
/// project remote's branch of that name (fetched first, tracking it); or a
/// new branch started from the remote's default branch, or from `HEAD` when
/// the project has no remote.
///
/// # Arguments
///
/// * `project` - the owning project; its worktree must be a git checkout.
/// * `branch` - the branch to check out or create.
/// * `root` - directory session worktrees are created under.
///
/// # Returns
///
/// The canonical path of the new worktree.
///
/// # Errors
///
/// Returns an error when `branch` is not a valid branch name, the project is
/// not a git checkout, the destination already exists, or git refuses (for
/// example because the branch is already checked out in another worktree).
pub fn create_session_worktree(project: &Project, branch: &str, root: &Path) -> Result<PathBuf> {
    let repo = project.worktree.as_path();
    reject_option_like(branch, "branch")?;
    if !git_ok(&["check-ref-format", "--branch", branch], repo) {
        bail!(invalid_branch_name(branch));
    }
    if !git_ok(&["rev-parse", "--git-dir"], repo) {
        bail!(
            "project '{}' is not a git checkout; a session worktree needs one",
            project.name
        );
    }
    let dest = session_worktree_path(root, project, branch);
    if dest.exists() {
        bail!(worktree_exists(branch, &dest));
    }
    if let Some(parent) = dest.parent() {
        std::fs::create_dir_all(parent)
            .with_context(|| format!("cannot create {}", parent.display()))?;
    }
    // `git` rejects the Windows verbatim form (`\\?\C:\...`) that a
    // canonicalized root carries, so hand it the plain path.
    let dest_text = dunce::simplified(&dest).display().to_string();

    let remote = project.remote.as_ref();
    if let Some(remote) = remote {
        // Best effort: the branch may not exist on the remote yet, and the
        // machine may be offline. Either way the local refs decide below.
        if !git_ok(&["fetch", &remote.remote_name, branch], repo) {
            tracing::debug!(branch, "branch not fetched from the remote");
        }
    }
    let local_ref = format!("refs/heads/{branch}");
    if git_ok(&["show-ref", "--verify", "--quiet", &local_ref], repo) {
        git(&["worktree", "add", &dest_text, branch], repo)?;
    } else {
        let remote_branch = remote.map(|r| format!("{}/{branch}", r.remote_name));
        let tracked = remote_branch.filter(|rb| {
            git_ok(
                &[
                    "show-ref",
                    "--verify",
                    "--quiet",
                    &format!("refs/remotes/{rb}"),
                ],
                repo,
            )
        });
        match tracked {
            Some(remote_branch) => {
                git(
                    &[
                        "worktree",
                        "add",
                        "--track",
                        "-b",
                        branch,
                        &dest_text,
                        &remote_branch,
                    ],
                    repo,
                )?;
            }
            None => {
                let base = remote
                    .and_then(|r| {
                        r.default_branch
                            .as_ref()
                            .map(|b| format!("{}/{b}", r.remote_name))
                    })
                    .filter(|b| {
                        git_ok(
                            &[
                                "show-ref",
                                "--verify",
                                "--quiet",
                                &format!("refs/remotes/{b}"),
                            ],
                            repo,
                        )
                    })
                    .unwrap_or_else(|| "HEAD".to_string());
                git(
                    &[
                        "worktree",
                        "add",
                        "--no-track",
                        "-b",
                        branch,
                        &dest_text,
                        &base,
                    ],
                    repo,
                )?;
            }
        }
    }
    Ok(dest.canonicalize().unwrap_or(dest))
}

/// Removes the session worktree at `path` from the project's repository,
/// discarding any changes in it. Used to undo [`create_session_worktree`]
/// when the session that was to own the worktree could not be recorded.
///
/// # Errors
///
/// Returns an error when git refuses to remove the worktree.
pub fn remove_session_worktree(project: &Project, path: &Path) -> Result<()> {
    let path_text = dunce::simplified(path).display().to_string();
    git(
        &["worktree", "remove", "--force", &path_text],
        &project.worktree,
    )?;
    Ok(())
}

/// The directory review worktrees are created under, inside the worktree root
/// `root`.
///
/// Reviews live in their own subtree so they never share a directory with a
/// session worktree - a branch of that name included - and so the Cleanup
/// dialog can tell a review worktree from a session's and leave the one a live
/// review holds alone (spec `prreview` FR-013, FR-034).
#[must_use]
pub fn review_worktrees_dir(root: &Path) -> PathBuf {
    root.join("reviews")
}

/// The directory a review worktree for pull request `number` at `commit` lives
/// in, under `root`.
///
/// The project's id keeps two projects with the same name apart, and the
/// pull request number and short commit both appear in the name so a review of
/// a new head commit never reuses a directory a previous review left behind.
///
/// # Arguments
///
/// * `root` - directory review worktrees are created under.
/// * `project` - the owning project.
/// * `number` - the pull request number.
/// * `commit` - the commit the worktree is checked out at.
#[must_use]
pub fn review_worktree_path(root: &Path, project: &Project, number: u64, commit: &str) -> PathBuf {
    let short_id: String = project.id.chars().take(8).collect();
    let short_commit = path_slug(&codemason_types::strutil::short_prefix(commit, 8));
    review_worktrees_dir(root)
        .join(format!("{}-{short_id}", path_slug(&project.name)))
        .join(format!("pr-{number}-{short_commit}"))
}

/// Creates a detached git worktree of the project's repository at `commit`,
/// for reviewing pull request `number` under `root`.
///
/// The worktree is detached (no branch is checked out), so it works while the
/// pull request's head branch is checked out in the project, and it leaves the
/// project's own branch and working tree untouched. A leftover at the
/// destination path - a directory or git record a previous review left behind -
/// is removed first, discarding any changes in it.
///
/// # Arguments
///
/// * `project` - the owning project; its worktree must be a git checkout.
/// * `number` - the pull request number, part of the worktree path.
/// * `commit` - the commit to check out; any revision git can resolve to a
///   commit in the project's repository, normally a fetched head sha.
/// * `root` - directory review worktrees are created under.
///
/// # Returns
///
/// The worktree directory.
///
/// # Errors
///
/// Returns an error when `commit` is not a valid revision in the project's
/// repository, the project is not a git checkout, or git refuses to create the
/// worktree.
pub fn create_review_worktree(
    project: &Project,
    number: u64,
    commit: &str,
    root: &Path,
) -> Result<PathBuf> {
    let repo = project.worktree.as_path();
    reject_option_like(commit, "commit")?;
    if !git_ok(&["rev-parse", "--git-dir"], repo) {
        bail!(
            "project '{}' is not a git checkout; a review worktree needs one",
            project.name
        );
    }
    let resolved = git(
        &[
            "rev-parse",
            "--verify",
            "--quiet",
            &format!("{commit}^{{commit}}"),
        ],
        repo,
    )
    .map_err(|_| anyhow::anyhow!("commit '{commit}' is not in the project repository"))?;
    let dest = review_worktree_path(root, project, number, &resolved);
    // A previous review may have left a directory here (a crash, or a review
    // killed before its guard ran); clear it and drop any stale registration.
    remove_review_worktree(project, &dest)?;
    if let Some(parent) = dest.parent() {
        std::fs::create_dir_all(parent)
            .with_context(|| format!("cannot create {}", parent.display()))?;
    }
    // `git` rejects the Windows verbatim form (`\\?\C:\...`) that a
    // canonicalized root carries, so hand it the plain path.
    let dest_text = dunce::simplified(&dest).display().to_string();
    git(
        &["worktree", "add", "--detach", &dest_text, &resolved],
        repo,
    )
    .map_err(|e| {
        anyhow::anyhow!(
            "cannot check out pull request #{number} at {}: {e}",
            codemason_types::strutil::short_prefix(&resolved, 8)
        )
    })?;
    Ok(dest.canonicalize().unwrap_or(dest))
}

/// Removes the review worktree at `path` from `project`'s repository,
/// discarding any change left in it.
///
/// Used when a review ends for any reason and before a review reuses a path an
/// earlier run left behind. A path that is already gone only drops git's stale
/// record; a directory git no longer knows as a worktree is deleted outright.
///
/// # Arguments
///
/// * `project` - the owning project; `git worktree remove` runs against it.
/// * `path` - the review worktree directory.
///
/// # Errors
///
/// Returns an error when the directory cannot be removed.
pub fn remove_review_worktree(project: &Project, path: &Path) -> Result<()> {
    if path.exists() {
        let path_text = dunce::simplified(path).display().to_string();
        if let Err(e) = git(
            &["worktree", "remove", "--force", &path_text],
            &project.worktree,
        ) {
            tracing::debug!(
                error = %e,
                path = %path.display(),
                "git worktree remove failed; deleting the directory"
            );
            let removal = if path.is_dir() {
                std::fs::remove_dir_all(path)
            } else {
                std::fs::remove_file(path)
            };
            removal.with_context(|| format!("cannot remove review worktree {}", path.display()))?;
        }
    }
    if let Err(e) = git(&["worktree", "prune"], &project.worktree) {
        tracing::debug!(error = %e, "git worktree prune failed");
    }
    Ok(())
}

/// One worktree git reports for a project's repository.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct WorktreeListing {
    /// The checkout's directory, as git prints it.
    pub path: PathBuf,
    /// The branch it has checked out; `None` when it is detached.
    pub branch: Option<String>,
}

/// `path` in the one form two names of the same directory share: resolved
/// through `..` and links, without Windows' `\\?\` verbatim prefix.
///
/// Git prints a worktree as `D:/a/b` on Windows while a path this program
/// canonicalized reads `\\?\D:\a\b`, and a path built from
/// `CARGO_MANIFEST_DIR` keeps its `..`; a plain `==` between them never
/// matches. Compare the results of this instead.
///
/// A path that does not exist (a view's directory inside a worktree, say) is
/// resolved through its nearest existing ancestor, with the missing tail put
/// back, so it still compares in the same form as the worktree it is inside.
#[must_use]
pub fn comparable_path(path: &Path) -> PathBuf {
    let mut tail: Vec<&std::ffi::OsStr> = Vec::new();
    let mut current = path;
    loop {
        if let Ok(resolved) = dunce::canonicalize(current) {
            return tail.iter().rev().fold(resolved, |dir, part| dir.join(part));
        }
        // A missing `..` or root cannot be re-appended by name: give up.
        match (current.parent(), current.file_name()) {
            (Some(parent), Some(name)) => {
                tail.push(name);
                current = parent;
            }
            _ => return dunce::simplified(path).to_path_buf(),
        }
    }
}

/// Every worktree git lists for `project`'s repository, the project's own
/// checkout excluded.
///
/// This is the "on disk" side of the Cleanup dialog's inventory: compared with
/// [`Storage::session_worktrees_all`], a checkout git reports that no session on
/// record owns is a worktree left behind, and one that a session does own is
/// attached to that session.
///
/// # Arguments
///
/// * `project` - the owning project; git runs in its checkout.
///
/// # Returns
///
/// The worktrees in git's own order, each with the branch it has checked out.
/// A bare or main entry is left out, and so is a worktree whose directory is
/// already gone (git calls those prunable).
///
/// # Errors
///
/// Returns git's error text when it cannot be asked at all - a project whose
/// checkout is no longer a repository, for instance.
pub fn list_worktrees(project: &Project) -> Result<Vec<WorktreeListing>> {
    let listing = git(&["worktree", "list", "--porcelain"], &project.worktree)?;
    let mut listings: Vec<WorktreeListing> = Vec::new();
    let mut path: Option<PathBuf> = None;
    let mut branch: Option<String> = None;
    let mut bare = false;
    let own_checkout = comparable_path(&project.worktree);
    // `--porcelain` writes one attribute per line and a blank line after each
    // worktree; the trailing blank line is what flushes the last one.
    for line in listing.lines().chain(std::iter::once("")) {
        if line.is_empty() {
            if let Some(dir) = path.take()
                && !bare
                && dir.is_dir()
                && comparable_path(&dir) != own_checkout
            {
                listings.push(WorktreeListing {
                    path: dir,
                    branch: branch.take(),
                });
            }
            branch = None;
            bare = false;
            continue;
        }
        if let Some(rest) = line.strip_prefix("worktree ") {
            path = Some(PathBuf::from(rest));
        } else if let Some(rest) = line.strip_prefix("branch ") {
            branch = Some(rest.strip_prefix("refs/heads/").unwrap_or(rest).to_string());
        } else if line == "bare" {
            bare = true;
        }
    }
    Ok(listings)
}

/// Deletes branch `branch` of `project`'s repository, after its worktree has
/// been removed.
///
/// This is the branch half of deleting a session's checkout: git refuses to
/// delete a branch that is checked out anywhere, so the worktree must be gone
/// first, and the project's own checkout must not be on that branch.
///
/// # Arguments
///
/// * `project` - the owning project; `git branch -D` runs in its checkout.
/// * `branch` - the branch to delete.
///
/// # Errors
///
/// Returns an error when the branch is not a plain branch name (an option-like
/// value is refused before git sees it), or when git refuses.
pub fn delete_branch(project: &Project, branch: &str) -> Result<(), String> {
    reject_option_like(branch, "branch").map_err(|e| e.to_string())?;
    git(&["branch", "-D", branch], &project.worktree)
        .map(|_| ())
        .map_err(|e| e.to_string())
}

/// Why a worktree was left in place by [`prune_worktrees`].
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SkippedWorktree {
    /// The worktree that was kept.
    pub path: PathBuf,
    /// Why it was kept.
    pub reason: String,
}

/// What [`prune_worktrees`] did.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct PruneReport {
    /// Worktrees that were removed.
    pub removed: Vec<PathBuf>,
    /// Worktrees that were kept, with the reason.
    pub skipped: Vec<SkippedWorktree>,
}

/// Removes the worktrees of a project's archived sessions when they are
/// clean and no live session uses them.
///
/// A worktree with uncommitted or untracked changes is kept and reported. A
/// worktree whose directory is already gone is forgotten. Removal uses
/// `git worktree remove` without `--force`. The sessions that worked in a
/// removed worktree are moved to the project worktree and keep their branch,
/// so an unarchived session still has a directory that exists.
///
/// # Errors
///
/// Returns an error if storage fails; a git failure on one worktree is
/// reported in [`PruneReport::skipped`] and does not stop the others.
pub fn prune_worktrees(storage: &Storage, project: &Project) -> Result<PruneReport> {
    let mut report = PruneReport::default();
    // Several archived sessions can share one worktree; handle it once.
    let mut seen = std::collections::HashSet::new();
    for (_session_id, worktree) in storage.prunable_session_worktrees(&project.id)? {
        if !seen.insert(worktree.clone()) {
            continue;
        }
        let path = PathBuf::from(&worktree);
        match remove_unused_worktree(storage, project, &path) {
            Ok(true) => report.removed.push(path),
            Ok(false) => {}
            Err(reason) => report.skipped.push(SkippedWorktree { path, reason }),
        }
    }
    Ok(report)
}

/// Removes one unused session worktree of `project`, as [`prune_worktrees`]
/// does for every one of them.
///
/// The worktree must already be unused ([`Storage::prunable_session_worktrees`]):
/// this function checks only that it is clean, so a caller that offers the
/// candidates to a person re-reads that list first. It is
/// [`remove_worktree`] without `force`.
///
/// # Arguments
///
/// * `storage` - the store that forgets the removed worktree.
/// * `project` - the owning project; `git worktree remove` runs against it.
/// * `path` - the worktree directory.
///
/// # Returns
///
/// `Ok(true)` when a directory was removed, `Ok(false)` when it was already gone
/// (only git's stale record was dropped) - so a caller counting removals never
/// has to test the path itself, ahead of the call, to tell the two apart. In
/// both cases the sessions that used it point somewhere that exists.
///
/// # Errors
///
/// Returns the reason it was kept - uncommitted changes, or a git failure -
/// so a caller can report every skip rather than only the first.
pub fn remove_unused_worktree(
    storage: &Storage,
    project: &Project,
    path: &Path,
) -> Result<bool, String> {
    remove_worktree(storage, project, path, false)
}

/// Removes one session worktree of `project`, discarding uncommitted changes
/// when `force` is set.
///
/// Without `force` a worktree with staged, unstaged or untracked changes is
/// refused, which is what [`remove_unused_worktree`] and [`prune_worktrees`]
/// rely on. With `force` that refusal is dropped and `git worktree remove
/// --force` runs, so the work in the directory is lost: only a person who has
/// ticked a Force checkbox reaches this, never an automatic prune. Neither form
/// asks who owns the worktree - that question belongs to the caller, which
/// re-reads [`Storage::prunable_session_worktrees`] or
/// [`Storage::session_worktrees`].
///
/// # Arguments
///
/// * `storage` - the store that forgets the removed worktree.
/// * `project` - the owning project; `git worktree remove` runs against it.
/// * `path` - the worktree directory.
/// * `force` - discard uncommitted changes and pass `--force` to git.
///
/// # Returns
///
/// `Ok(true)` when a directory was removed, `Ok(false)` when it was already gone
/// (only git's stale record was dropped). Either way every session whose
/// directory was the worktree or inside it is relocated to the project
/// worktree, so an open session left in a forced-away checkout still has a
/// working directory that exists.
///
/// # Errors
///
/// Returns the reason it was kept - uncommitted changes (without `force`), or a
/// git failure - so a caller can report every skip rather than only the first.
pub fn remove_worktree(
    storage: &Storage,
    project: &Project,
    path: &Path,
    force: bool,
) -> Result<bool, String> {
    let worktree = path.display().to_string();
    let fallback = project.worktree.display().to_string();
    let removed = if path.exists() {
        if !force && worktree_is_dirty(path)? {
            return Err(UNCOMMITTED_CHANGES.to_string());
        }
        let args: &[&str] = if force {
            &["worktree", "remove", "--force", &worktree]
        } else {
            &["worktree", "remove", &worktree]
        };
        if let Err(e) = git(args, &project.worktree) {
            return Err(e.to_string());
        }
        true
    } else {
        if project.worktree.exists() {
            // The directory was deleted by hand; drop git's stale record.
            if let Err(e) = git(&["worktree", "prune"], &project.worktree) {
                tracing::debug!(error = %e, "git worktree prune failed");
            }
        }
        false
    };
    storage
        .forget_removed_worktree(&worktree, &fallback)
        .map_err(|e| e.to_string())?;
    Ok(removed)
}

/// Whether `path` has changes that a commit would pick up (staged, unstaged or
/// untracked).
///
/// `--untracked-files=normal` is passed explicitly because it is a command-line
/// flag and so beats `status.showUntrackedFiles=no`: with that setting in the
/// user's config, a bare `--porcelain` lists only tracked modifications, and a
/// worktree whose only uncommitted work is new files would read as clean - the
/// clean check would not fire, and the caller would report git's raw refusal
/// instead of the uniform reason every other skip carries.
///
/// The Cleanup dialog asks this of every worktree it lists, so a row can say
/// which ones a forced removal would discard work from.
///
/// # Errors
///
/// Returns git's error text when it cannot be asked at all, so a caller reports
/// that as the skip reason rather than treating the worktree as clean.
pub fn worktree_is_dirty(path: &Path) -> Result<bool, String> {
    match git(&["status", "--porcelain", "--untracked-files=normal"], path) {
        Ok(status) => Ok(!status.is_empty()),
        Err(e) => Err(e.to_string()),
    }
}

//! Pre-loop workspace capture and post-loop change summary (spec
//! `agentloop`, FR-018 / FR-019).
//!
//! Before a goal-driven loop performs its first write action the processor
//! captures a file snapshot of the workspace
//! ([`capture_pre_loop_snapshot`], backed by the existing
//! `codemason-storage` snapshot machinery) so the loop's changes can later be
//! summarised and rolled back. When the workspace is inside a git
//! repository, [`git_state`] additionally records the current branch and
//! HEAD; when it is not, the caller warns the user that rollback will be
//! snapshot-only.
//!
//! On termination [`compute_change_summary`] compares the live workspace
//! against the capture and produces the modified/created/deleted counts plus
//! an aggregate diffstat that the processor publishes as
//! [`Event::LoopChangeSummary`](codemason_types::event::Event::LoopChangeSummary).
//!
//! The files from before a loop are also on disk, one file per session, so that
//! a loop that is resumed after a restart can still be rolled back
//! ([`save_capture`]).
//!
//! Dependencies: `codemason-storage` (snapshot capture/restore), `walkdir`
//! (workspace walk), `similar` (diffstat), `tokio` (async git probe).
//! **Rollback flow** - after termination `Event::LoopChangeSummary` renders
//! the diffstat and the TUI offers a one-key rollback (`Enter` restores the
//! pre-loop snapshot, `Esc` declines and keeps changes, FR-020). See
//! [`rollback_to_capture`].

use anyhow::{Context, Result};
use base64::Engine as _;
use base64::engine::general_purpose::STANDARD as BASE64;
use codemason_storage::snapshot::{Snapshot, restore_snapshot, take_snapshot};
use serde::{Deserialize, Serialize};
use std::collections::HashSet;
use std::hash::BuildHasher;
use std::io::{BufReader, BufWriter, ErrorKind, Write as _};
use std::path::{Path, PathBuf};
use std::time::{Duration, SystemTime};
use walkdir::WalkDir;

/// Maximum number of workspace files captured or re-walked for the summary.
const MAX_WORKSPACE_FILES: usize = 4096;
/// Files larger than this are skipped by the capture (they cannot be
/// restored meaningfully and would inflate the snapshot).
const MAX_CAPTURED_FILE_BYTES: u64 = 2 * 1024 * 1024;
/// Git probe timeout: a wedged git hook must not stall loop start.
const GIT_PROBE_TIMEOUT_SECS: u64 = 10;
/// What the name of a stored capture ends with, after the id of its session.
const CAPTURE_SUFFIX: &str = ".json.gz";
/// How long a stored capture without a loop is left alone: the offer to roll
/// back can still be open, also in another process.
const CAPTURE_KEPT: Duration = Duration::from_hours(24);

/// Directories never captured or diffed (build outputs, VCS internals,
/// session artefacts, dependency caches).
const SKIP_DIRS: &[&str] = &[
    ".git",
    "target",
    "node_modules",
    "log",
    ".codemason",
    ".cargo",
    "vendor",
    "dist",
    "research",
];

/// The recorded git state of a workspace captured at loop start (FR-018).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct GitState {
    /// Current branch name (e.g. `main`).
    pub branch: String,
    /// Current HEAD commit hash.
    pub head: String,
}

impl GitState {
    /// Render the state for event payloads and logs.
    #[must_use]
    pub fn describe(&self) -> String {
        format!("branch {} @ {}", self.branch, self.head)
    }
}

/// The pre-loop capture of one goal-driven loop run.
///
/// Held in [`crate::session::processor::SessionProcessor::
/// active_loop_captures`]: armed lazily by
/// [`SessionProcessor::ensure_pre_loop_capture`] right before the loop's
/// first write action, consulted on termination for the change summary, and
/// consumed by the rollback flow (T-013).
///
/// [`SessionProcessor::ensure_pre_loop_capture`]:
/// crate::session::processor::SessionProcessor::ensure_pre_loop_capture
#[derive(Debug, Clone)]
pub struct LoopCapture {
    /// The captured pre-loop file snapshot (`None` when the workspace walk
    /// produced no files, in which case the change summary is empty).
    pub snapshot: Option<Snapshot>,
    /// Git branch + HEAD when the workspace is inside a git repository.
    pub git: Option<GitState>,
}

/// Collect the workspace files under `dir` for capture or diffing.
///
/// The walk is bounded (`MAX_WORKSPACE_FILES` files, 5 levels deep) and
/// skips `SKIP_DIRS` so build outputs, dependency caches, and session
/// logs never enter a snapshot.
#[must_use]
pub fn workspace_files(dir: &Path) -> Vec<PathBuf> {
    let mut files = Vec::new();
    let walker = WalkDir::new(dir)
        .max_depth(5)
        .follow_links(false)
        .into_iter()
        .filter_entry(|entry| {
            entry
                .file_name()
                .to_str()
                .is_none_or(|name| !SKIP_DIRS.contains(&name))
        });
    for entry in walker {
        let Ok(entry) = entry else { continue };
        if !entry.file_type().is_file() {
            continue;
        }
        if files.len() >= MAX_WORKSPACE_FILES {
            break;
        }
        files.push(entry.into_path());
    }
    files
}

/// Read a file for capture, skipping oversized or unreadable entries.
pub(super) fn read_for_capture(path: &Path) -> Option<Vec<u8>> {
    let metadata = std::fs::metadata(path).ok()?;
    if !metadata.is_file() || metadata.len() > MAX_CAPTURED_FILE_BYTES {
        return None;
    }
    std::fs::read(path).ok()
}

/// Probe the workspace's git state (FR-018): the current branch and HEAD.
///
/// Returns `None` when the workspace is not inside a git repository, git is
/// not installed, or the probe exceeds `GIT_PROBE_TIMEOUT_SECS`. The
/// caller warns the user in that case that rollback will be snapshot-only.
#[must_use]
pub async fn git_state(dir: &Path) -> Option<GitState> {
    async fn run_git(dir: &Path, args: &[&str]) -> Option<String> {
        // kill_on_drop: if the caller's timeout drops this future, the child
        // is terminated rather than left running past the probe budget.
        let output = tokio::process::Command::new("git")
            .args(["-C"])
            .arg(dir)
            .args(args)
            .kill_on_drop(true)
            .output()
            .await
            .ok()?;
        if !output.status.success() {
            return None;
        }
        let text = String::from_utf8_lossy(&output.stdout).trim().to_string();
        if text.is_empty() { None } else { Some(text) }
    }
    let probe = async {
        let branch = run_git(dir, &["rev-parse", "--abbrev-ref", "HEAD"]).await?;
        let head = run_git(dir, &["rev-parse", "HEAD"]).await?;
        Some(GitState { branch, head })
    };
    tokio::time::timeout(
        std::time::Duration::from_secs(GIT_PROBE_TIMEOUT_SECS),
        probe,
    )
    .await
    .ok()
    .flatten()
}

/// Capture the pre-loop workspace snapshot (FR-018).
///
/// Snapshots every workspace file into a `codemason-storage`
/// [`Snapshot`] via the session's storage connection. Returns `None` when
/// the workspace contains no captureable files (the summary then reports no
/// changes).
///
/// # Errors
///
/// Returns an error when the storage write fails.
pub async fn capture_pre_loop_snapshot(
    session_id: &str,
    message_id: &str,
    dir: &Path,
) -> Result<Option<Snapshot>> {
    let session_id = session_id.to_string();
    let message_id = message_id.to_string();
    let dir = dir.to_path_buf();
    // All file I/O (walk, guard-checked reads) happens on the blocking
    // thread. Files are guard-filtered by metadata BEFORE reading so each
    // file's bytes are read at most once: the previous shape read every file
    // via `take_snapshot` and then re-read it inside the retain closure to
    // re-apply the guard.
    let snapshot = tokio::task::spawn_blocking(move || -> Result<Snapshot> {
        let candidates: Vec<PathBuf> = workspace_files(&dir);
        let files: Vec<PathBuf> = candidates
            .into_iter()
            .filter(|path| {
                // Mirror `read_for_capture`'s guard with a metadata-only
                // probe: skip oversized or non-file entries up front.
                std::fs::metadata(path)
                    .is_ok_and(|m| m.is_file() && m.len() <= MAX_CAPTURED_FILE_BYTES)
            })
            .collect();
        let mut snapshot = take_snapshot(&session_id, &message_id, &files)?;
        // Rare TOCTOU only: a file that passed the metadata filter but was
        // deleted (or grew past the cap) between the probe and the read.
        // `read_for_capture` returning `None` removes the entry.
        snapshot
            .files
            .retain(|path, stored| match read_for_capture(path) {
                Some(checked) => {
                    *stored = checked;
                    true
                }
                None => false,
            });
        Ok(snapshot)
    })
    .await
    .context("pre-loop snapshot task panicked")??;
    if snapshot.files.is_empty() {
        return Ok(None);
    }
    Ok(Some(snapshot))
}

/// The post-loop change summary for a terminated loop run (FR-019).
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct ChangeSummary {
    /// Workspace files whose contents changed since the capture.
    pub modified: u64,
    /// Workspace files created since the capture.
    pub created: u64,
    /// Workspace files deleted since the capture.
    pub deleted: u64,
    /// Aggregate added/removed line counts across the changed text files.
    pub added_lines: u64,
    /// Aggregate removed-line count across the changed text files.
    pub deleted_lines: u64,
    /// Affected workspace paths (sorted, relative to the workspace root).
    pub files: Vec<String>,
}

impl ChangeSummary {
    /// Render the aggregate diffstat line for
    /// [`Event::LoopChangeSummary`](codemason_types::event::Event::LoopChangeSummary).
    #[must_use]
    pub fn diffstat(&self) -> String {
        format!(
            "+{} -{} lines across {} file{}",
            self.added_lines,
            self.deleted_lines,
            self.files.len(),
            if self.files.len() == 1 { "" } else { "s" }
        )
    }
}

/// Compute the change summary by comparing the live workspace against the
/// pre-loop capture (FR-019).
///
/// `added_lines` / `deleted_lines` come from unified text diffs of the
/// changed files (binary files count as one changed file without line
/// counts). The summary is always computable: a missing capture yields the
/// empty summary.
#[must_use]
pub fn compute_change_summary(capture: &LoopCapture, dir: &Path) -> ChangeSummary {
    let Some(snapshot) = &capture.snapshot else {
        return ChangeSummary::default();
    };
    let mut summary = ChangeSummary::default();
    let current: HashSet<PathBuf> = workspace_files(dir).into_iter().collect();

    // Modified and deleted: every file recorded in the capture.
    for (path, stored) in &snapshot.files {
        if !current.contains(path) && !path.is_file() {
            summary.deleted += 1;
            summary.files.push(relative_path(dir, path));
            // A deleted text file's removed lines count toward the diffstat.
            if let Ok(stored_str) = std::str::from_utf8(stored) {
                summary.deleted_lines += u64::try_from(stored_str.lines().count()).unwrap_or(0);
            }
            continue;
        }
        match read_for_capture(path) {
            Some(live) if live == *stored => {}
            // A read failure (or a file grown past the capture size cap after
            // an unknown-size change) cannot prove the content unchanged, so
            // count it as modified - the conservative choice for a change
            // summary.
            None => {
                summary.modified += 1;
                summary.files.push(relative_path(dir, path));
            }
            // Contents changed: full diff.
            Some(live) => {
                summary.modified += 1;
                summary.files.push(relative_path(dir, path));
                let (added, removed) = count_diff_lines(stored, &live);
                summary.added_lines += added;
                summary.deleted_lines += removed;
            }
        }
    }

    // Created: live files the capture never saw. Files over the capture cap
    // are out of the capture's scope (it skips them, and rollback cannot
    // restore them), so absence from the snapshot says nothing about whether
    // the loop created them; counting them would list every pre-existing
    // large asset as "created" on every run.
    for path in current {
        let in_capture_scope = std::fs::metadata(&path)
            .is_ok_and(|m| m.is_file() && m.len() <= MAX_CAPTURED_FILE_BYTES);
        if in_capture_scope && !snapshot.files.contains_key(&path) {
            summary.created += 1;
            summary.files.push(relative_path(dir, &path));
            if let Some(content) = read_for_capture(&path) {
                // A new text file's line count is its added-line
                // contribution (diffing against an empty base would emit a
                // spurious extra change).
                if let Ok(content_str) = std::str::from_utf8(&content) {
                    summary.added_lines += u64::try_from(content_str.lines().count()).unwrap_or(0);
                }
            }
        }
    }

    summary.files.sort();
    summary
}

/// Render `path` relative to `dir` when possible, else its lossy display.
pub(super) fn relative_path(dir: &Path, path: &Path) -> String {
    match path.strip_prefix(dir) {
        // Join with `/` so the file list reads the same on every platform;
        // `display()` would give `src\sub\deep.rs` on Windows.
        Ok(relative) => relative
            .components()
            .map(|part| part.as_os_str().to_string_lossy())
            .collect::<Vec<_>>()
            .join("/"),
        Err(_) => path.display().to_string(),
    }
}

/// Count added/removed lines between two file snapshots.
fn count_diff_lines(old: &[u8], new: &[u8]) -> (u64, u64) {
    let (Ok(old_str), Ok(new_str)) = (std::str::from_utf8(old), std::str::from_utf8(new)) else {
        // Binary change: count the file as one added line in the aggregate.
        return (1, 0);
    };
    let diff = similar::TextDiff::from_lines(old_str, new_str);
    let mut added = 0u64;
    let mut removed = 0u64;
    for change in diff.iter_all_changes() {
        match change.tag() {
            similar::ChangeTag::Insert => added += 1,
            similar::ChangeTag::Delete => removed += 1,
            similar::ChangeTag::Equal => {}
        }
    }
    (added, removed)
}

/// Restore the workspace from a pre-loop capture (FR-020, T-013).
///
/// Writes every captured file back to disk; created files stay unless the
/// caller also removes them (the snapshot-based restore covers modified and
/// deleted files).
///
/// # Errors
///
/// Returns an error when a captured file cannot be written back.
pub async fn rollback_to_capture(capture: LoopCapture) -> Result<()> {
    // Consume the capture instead of cloning: rollback is terminal (the
    // caller removes the capture from the map when invoking this), so
    // deep-copying every captured file's bytes purely to move them into the
    // blocking task wasted memory exactly when the workspace was large.
    if let Some(snapshot) = capture.snapshot {
        tokio::task::spawn_blocking(move || {
            restore_snapshot(&snapshot).context("restoring the pre-loop workspace snapshot failed")
        })
        .await
        .context("pre-loop restore task panicked")??;
    }
    Ok(())
}

/// A [`LoopCapture`] as it is stored.
#[derive(Serialize, Deserialize)]
struct StoredCapture {
    git: Option<GitState>,
    snapshot: Option<StoredSnapshot>,
}

/// A [`Snapshot`] as it is stored; the contents of the files are in base64.
#[derive(Serialize, Deserialize)]
struct StoredSnapshot {
    id: String,
    message_id: String,
    created_at: chrono::DateTime<chrono::Utc>,
    files: Vec<(PathBuf, String)>,
}

/// The file in `dir` for the capture of `session_id`.
///
/// # Errors
///
/// Returns an error for an id that is no plain file name.
fn capture_file(dir: &Path, session_id: &str) -> Result<PathBuf> {
    let is_plain = |c: char| c.is_ascii_alphanumeric() || c == '-' || c == '_';
    anyhow::ensure!(
        !session_id.is_empty() && session_id.chars().all(is_plain),
        "not a session id: {session_id:?}"
    );
    Ok(dir.join(format!("{session_id}{CAPTURE_SUFFIX}")))
}

/// Store `capture` for `session_id` in `dir`, in place of an earlier one. Only
/// the user can read the file: it holds the files of the project.
///
/// # Arguments
///
/// * `dir` - the directory of the captures, created when it is missing.
/// * `session_id` - the session of the loop.
/// * `capture` - what to store.
///
/// # Errors
///
/// Returns an error when it cannot be written; an earlier one is then still
/// there.
pub fn save_capture(dir: &Path, session_id: &str, capture: &LoopCapture) -> Result<()> {
    let path = capture_file(dir, session_id)?;
    let stored = StoredCapture {
        git: capture.git.clone(),
        snapshot: capture.snapshot.as_ref().map(|snapshot| StoredSnapshot {
            id: snapshot.id.clone(),
            message_id: snapshot.message_id.clone(),
            created_at: snapshot.created_at,
            files: snapshot
                .files
                .iter()
                .map(|(path, bytes)| (path.clone(), BASE64.encode(bytes)))
                .collect(),
        }),
    };
    std::fs::create_dir_all(dir).with_context(|| format!("creating {}", dir.display()))?;
    // A temporary file has owner-only rights from the start.
    let mut file = tempfile::NamedTempFile::new_in(dir)
        .with_context(|| format!("creating a file in {}", dir.display()))?;
    let level = flate2::Compression::fast();
    let mut writer = flate2::write::GzEncoder::new(BufWriter::new(&mut file), level);
    serde_json::to_writer(&mut writer, &stored)?;
    writer.finish()?.flush()?;
    file.as_file().sync_all()?;
    file.persist(&path)
        .with_context(|| format!("writing {}", path.display()))?;
    Ok(())
}

/// Read the capture that [`save_capture`] stored for `session_id` in `dir`.
///
/// # Returns
///
/// `None` when there is none.
///
/// # Errors
///
/// Returns an error when it cannot be read or is damaged.
pub fn load_capture(dir: &Path, session_id: &str) -> Result<Option<LoopCapture>> {
    let path = capture_file(dir, session_id)?;
    let file = match std::fs::File::open(&path) {
        Ok(file) => file,
        Err(e) if e.kind() == ErrorKind::NotFound => return Ok(None),
        Err(e) => return Err(e).with_context(|| format!("opening {}", path.display())),
    };
    let reader = BufReader::new(flate2::read::GzDecoder::new(BufReader::new(file)));
    let stored: StoredCapture = serde_json::from_reader(reader)
        .with_context(|| format!("{} is damaged", path.display()))?;
    let snapshot = stored.snapshot.map(|stored| -> Result<Snapshot> {
        let decode = |(path, text): (PathBuf, String)| Ok((path, BASE64.decode(text)?));
        let files = stored.files.into_iter().map(decode);
        Ok(Snapshot {
            id: stored.id,
            session_id: session_id.to_string(),
            message_id: stored.message_id,
            files: files.collect::<Result<_>>()?,
            created_at: stored.created_at,
        })
    });
    Ok(Some(LoopCapture {
        snapshot: snapshot.transpose()?,
        git: stored.git,
    }))
}

/// Remove the stored capture of `session_id` from `dir`, if there is one.
///
/// # Errors
///
/// Returns an error when it is there and cannot be removed.
pub fn remove_capture(dir: &Path, session_id: &str) -> Result<()> {
    let path = capture_file(dir, session_id)?;
    match std::fs::remove_file(&path) {
        Err(e) if e.kind() != ErrorKind::NotFound => {
            Err(e).with_context(|| format!("removing {}", path.display()))
        }
        _ => Ok(()),
    }
}

/// Remove the stored captures that no loop needs, and what a write that was cut
/// off has left.
///
/// # Arguments
///
/// * `dir` - the directory of the captures.
/// * `keep` - the sessions with a loop that is not over.
/// * `now` - the time; younger files than a day stay.
///
/// # Returns
///
/// How many files were removed.
///
/// # Errors
///
/// Returns an error when `dir` cannot be read. A file that cannot be removed is
/// logged and stays.
pub fn sweep_captures<S: BuildHasher>(
    dir: &Path,
    keep: &HashSet<String, S>,
    now: SystemTime,
) -> Result<usize> {
    let entries = match std::fs::read_dir(dir) {
        Ok(entries) => entries,
        Err(e) if e.kind() == ErrorKind::NotFound => return Ok(0),
        Err(e) => return Err(e).with_context(|| format!("reading {}", dir.display())),
    };
    let mut removed = 0;
    for entry in entries.flatten() {
        let name = entry.file_name().to_string_lossy().into_owned();
        let is_unneeded = name.strip_suffix(CAPTURE_SUFFIX).map_or_else(
            || name.starts_with(".tmp"),
            |session_id| !keep.contains(session_id),
        );
        let written = entry.metadata().and_then(|file| file.modified());
        let is_old = written.is_ok_and(|written| {
            now.duration_since(written)
                .is_ok_and(|age| age > CAPTURE_KEPT)
        });
        if !(is_unneeded && is_old) {
            continue;
        }
        match std::fs::remove_file(entry.path()) {
            Ok(()) => removed += 1,
            Err(e) => tracing::warn!(file = %name, error = %e, "old loop files not removed"),
        }
    }
    Ok(removed)
}

#[cfg(test)]
#[path = "../../tests/inline/loop_capture_tests.rs"]
mod tests;

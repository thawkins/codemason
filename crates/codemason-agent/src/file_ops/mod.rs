//! Concurrent and batched file operations (M1 prototype API)
//!
//! This module contains the API surface and lightweight prototypes prepared as
//! the Milestone M1 deliverable for FASTFILE F17. The implementations are
//! intentionally small, focusing on design and wiring; the full feature set will
//! be implemented in M2.

use anyhow::{Context, Result};
use sha2::{Digest, Sha256};
use std::path::{Path, PathBuf};
use std::sync::Arc;
use tokio::sync::Semaphore;
use uuid::Uuid;

mod api;
pub use api::apply_batch_edits;

/// Write `contents` to a fresh backup file next to `path` for
/// [`EditStaging::commit_all`] rollback, returning the backup's path.
///
/// The name carries a UUID and the file is created with `create_new`, so a
/// backup can never overwrite an existing file: not a user's own
/// `a.txt.codemason_backup`, and not another target staged in the same batch
/// (which would corrupt it before its checksum check). Appending to the full
/// file name keeps `foo.rs` and `foo.toml` backups distinct and readable.
///
/// The backup takes `path`'s own permissions before any content is written to
/// it: rollback renames the backup over the target, so a default-mode backup
/// would restore the content but not a 0600 or 0755 mode, and a private file's
/// contents would sit world-readable in the directory meanwhile.
async fn write_backup(path: &Path, contents: &[u8]) -> std::io::Result<PathBuf> {
    use tokio::io::AsyncWriteExt as _;

    let permissions = tokio::fs::metadata(path)
        .await
        .ok()
        .map(|m| m.permissions());
    let mut name = path.file_name().unwrap_or_default().to_os_string();
    name.push(format!(".{}.codemason_backup", Uuid::new_v4()));
    let backup = path.with_file_name(name);
    let mut file = tokio::fs::OpenOptions::new()
        .write(true)
        .create_new(true)
        .open(&backup)
        .await?;
    let written = async {
        if let Some(permissions) = permissions {
            tokio::fs::set_permissions(&backup, permissions).await?;
        }
        file.write_all(contents).await?;
        file.flush().await
    }
    .await;
    if let Err(e) = written {
        remove_backup(Some(&backup)).await;
        return Err(e);
    }
    Ok(backup)
}

/// `path` resolved through a symlink, so a staged edit rewrites the link's
/// target rather than replacing the link itself with a regular file. A path
/// that does not exist (deleted after staging) is returned unchanged.
async fn resolve_target(path: &Path) -> std::io::Result<PathBuf> {
    match tokio::fs::symlink_metadata(path).await {
        Ok(meta) if meta.file_type().is_symlink() => tokio::fs::canonicalize(path).await,
        Ok(_) => Ok(path.to_path_buf()),
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(path.to_path_buf()),
        Err(e) => Err(e),
    }
}

/// What re-reading a staged target found.
enum Staged {
    /// Still what was staged; the lock is held on the open handle and the
    /// content is carried for the backup.
    Unchanged {
        /// Exclusive advisory lock, released when dropped.
        lock: std::fs::File,
        /// The content on disk, equal to what was staged.
        content: String,
    },
    /// Nothing was staged for this path and it is absent: a new file, written
    /// with no backup.
    New,
    /// The file was removed after staging or no longer matches the checksum.
    Conflict(String),
    /// The target could not be read or locked.
    Unreadable(std::io::Error),
}

/// Whether `error` is the platform's "lock already held" error from a try-lock
/// call.
///
/// On Unix the OS returns `EWOULDBLOCK`, which std maps to
/// [`std::io::ErrorKind::WouldBlock`]. Windows returns `ERROR_LOCK_VIOLATION`
/// (33), which std does not map to any [`std::io::ErrorKind`] (it decodes as
/// `Uncategorized`), so compare the raw OS code against fs2's own contention
/// error as well. Without this a locked target on Windows was reported as an
/// unreadable error instead of a conflict.
fn is_lock_contended(error: &std::io::Error) -> bool {
    error.kind() == std::io::ErrorKind::WouldBlock
        || error.raw_os_error() == fs2::lock_contended_error().raw_os_error()
}

/// Re-reads `path` and compares its checksum to `original_checksum`, holding an
/// exclusive advisory lock on the file when it is still the staged one.
///
/// The lock is held from this check through the rename that replaces the file
/// (`commit_one`), so another batch cannot slip a write into the window
/// between the checksum read and the swap; without it the conflict detection
/// was advisory only and a write landing inside the window was discarded.
///
/// A file that no longer exists is a conflict when a checksum was recorded -
/// a deletion is the largest possible divergence from it - rather than a new
/// file to recreate.
fn staged_state(path: &Path, original_checksum: &str) -> Staged {
    let mut file = match std::fs::File::open(path) {
        Ok(file) => file,
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => {
            return if original_checksum.is_empty() {
                Staged::New
            } else {
                Staged::Conflict("file removed since staging".to_string())
            };
        }
        Err(e) => return Staged::Unreadable(e),
    };
    if let Err(e) = fs2::FileExt::try_lock_exclusive(&file) {
        return if is_lock_contended(&e) {
            Staged::Conflict("file is locked by another writer".to_string())
        } else {
            Staged::Unreadable(e)
        };
    }
    let mut content = String::new();
    if let Err(e) = std::io::Read::read_to_string(&mut file, &mut content) {
        return Staged::Unreadable(e);
    }
    let cur_sum = format!("sha256:{}", hex::encode(Sha256::digest(content.as_bytes())));
    if cur_sum != original_checksum {
        return Staged::Conflict("checksum mismatch: file changed since staging".to_string());
    }
    Staged::Unchanged {
        lock: file,
        content,
    }
}

/// Remove a backup this commit wrote, if any. Failure is only logged: the edit
/// itself is already settled, and a leftover backup is never trusted later.
async fn remove_backup(backup: Option<&Path>) {
    if let Some(backup) = backup
        && let Err(e) = tokio::fs::remove_file(backup).await
    {
        tracing::warn!(backup = %backup.display(), error = %e, "failed to remove backup");
    }
}

/// Result of reading a single file.
pub struct FileReadResult {
    /// Path to the file that was read.
    pub path: PathBuf,
    /// File contents if successful, None if read failed.
    pub content: Option<String>,
    /// Error if the read failed, None if successful.
    pub err: Option<anyhow::Error>,
    /// Number of lines in the file if successful, None if read failed.
    pub lines: Option<usize>,
}

/// Concurrent file reader configuration and entry points.
#[derive(Clone)]
pub struct ConcurrentFileReader {
    concurrency: usize,
}

impl ConcurrentFileReader {
    /// Create a new reader with default concurrency (number of CPU threads).
    #[must_use]
    pub fn new() -> Self {
        let n = num_cpus::get();
        Self { concurrency: n }
    }

    /// Set concurrency limit.
    #[must_use]
    pub fn with_concurrency(mut self, n: usize) -> Self {
        self.concurrency = n.max(1);
        self
    }

    /// Read multiple paths concurrently and return a vector of results in the
    /// same iteration order as the input.
    ///
    /// # Errors
    ///
    /// Returns an error if:
    /// - Task spawn/join errors occur from tokio
    /// - Any read task fails with context "task failed" or "join error"
    pub async fn read_paths<I>(&self, paths: I) -> Result<Vec<FileReadResult>>
    where
        I: IntoIterator<Item = PathBuf>,
    {
        let sem = Arc::new(Semaphore::new(self.concurrency));
        let mut handles: Vec<tokio::task::JoinHandle<anyhow::Result<FileReadResult>>> = Vec::new();

        for p in paths {
            let sem = sem.clone();
            // acquire_owned only errors if the semaphore is closed; this one is
            // never closed, but propagate instead of unwrap (no unwrap rule).
            let permit = sem
                .acquire_owned()
                .await
                .map_err(|e| anyhow::anyhow!("semaphore acquire failed: {e}"))?;
            let path = p.clone();
            let h = tokio::spawn(async move {
                // permit dropped at the end of scope
                let _permit = permit;
                match tokio::fs::read_to_string(&path).await {
                    Ok(s) => {
                        let lines = s.lines().count();
                        Ok(FileReadResult {
                            path: path.clone(),
                            content: Some(s),
                            err: None,
                            lines: Some(lines),
                        })
                    }
                    Err(e) => Ok(FileReadResult {
                        path: path.clone(),
                        content: None,
                        err: Some(anyhow::Error::new(e)),
                        lines: None,
                    }),
                }
            });
            handles.push(h);
        }

        let mut results = Vec::new();
        for h in handles {
            match h.await {
                Ok(Ok(r)) => results.push(r),
                Ok(Err(e)) => return Err(e).context("task failed"),
                Err(e) => return Err(anyhow::Error::new(e)).context("join error"),
            }
        }

        Ok(results)
    }
}

/// A single staged edit record (prototype).
pub struct StagedEdit {
    /// Path to the file being edited.
    pub path: PathBuf,
    /// SHA-256 checksum of the original file content.
    pub original_checksum: String,
    /// The new content to be written.
    pub proposed_content: String,
}

/// Result of committing staged edits.
pub struct CommitResult {
    /// Paths of files successfully applied.
    pub applied: Vec<PathBuf>,
    /// Conflicts detected (path, error message).
    pub conflicts: Vec<(PathBuf, String)>,
    /// Errors encountered during commit (path, error).
    pub errors: Vec<(PathBuf, anyhow::Error)>,
}

/// Alias for the result produced by each commit task: the staged path, the
/// target it was written to (the same path unless it was a symlink), a
/// conflict, an error, and the backup this task wrote, if any (rollback and
/// cleanup must only touch a backup written by this commit, never a file found
/// on disk). A fatal task error carries its staged path so the batch can report
/// it and still roll back everything already written.
type CommitTaskResult = std::result::Result<
    (
        PathBuf,
        PathBuf,
        Option<(PathBuf, String)>,
        Option<(PathBuf, anyhow::Error)>,
        Option<PathBuf>,
    ),
    (PathBuf, anyhow::Error),
>;

/// In-memory staging area for edits.
pub struct EditStaging {
    edits: Vec<StagedEdit>,
    dry_run: bool,
}

impl EditStaging {
    /// Create a new staging area.
    #[must_use]
    pub const fn new(dry_run: bool) -> Self {
        Self {
            edits: Vec::new(),
            dry_run,
        }
    }

    /// Stage an edit for the given path. This reads the current content and
    /// stores a checksum and proposed content.
    ///
    /// # Errors
    ///
    /// Returns an error if:
    /// - File I/O errors occur when reading the original file
    /// - The path is already staged in this batch: two edits for one path would
    ///   race in [`EditStaging::commit_all`], with one edit silently winning
    ///   and both reported applied
    pub async fn stage_edit<P: AsRef<Path>>(&mut self, path: P, new_content: String) -> Result<()> {
        let path = path.as_ref().to_path_buf();
        if self.edits.iter().any(|e| e.path == path) {
            anyhow::bail!("{} is already staged in this batch", path.display());
        }
        let orig = tokio::fs::read_to_string(&path)
            .await
            .context("reading original file")?;
        let checksum = format!("sha256:{}", hex::encode(Sha256::digest(orig.as_bytes())));
        self.edits.push(StagedEdit {
            path,
            original_checksum: checksum,
            proposed_content: new_content,
        });
        Ok(())
    }

    /// Basic validation (no-op prototype).
    ///
    /// # Errors
    ///
    /// Currently returns `Ok(())` in all cases. Reserved for future validation logic.
    #[must_use]
    pub const fn validate(&self) -> Result<()> {
        Ok(())
    }

    /// Commit all staged edits concurrently (prototype: simple write per file).
    ///
    /// # Errors
    ///
    /// Returns an error if:
    /// - File write failures occur
    /// - Conflict detection fails (checksum mismatch)
    /// - Task join errors occur
    pub async fn commit_all(&self, concurrency_limit: usize) -> Result<CommitResult> {
        if self.dry_run {
            tracing::info!("dry_run: not writing files");
            // The dry run runs the same checksum check the real commit does, so
            // a preview never reports an edit as applicable that the commit
            // would refuse.
            let mut applied = Vec::new();
            let mut conflicts = Vec::new();
            let mut errors = Vec::new();
            for e in &self.edits {
                match staged_state(&e.path, &e.original_checksum) {
                    Staged::Conflict(msg) => conflicts.push((e.path.clone(), msg)),
                    Staged::Unchanged { .. } | Staged::New => applied.push(e.path.clone()),
                    Staged::Unreadable(err) => {
                        errors.push((e.path.clone(), anyhow::Error::new(err)));
                    }
                }
            }
            return Ok(CommitResult {
                applied,
                conflicts,
                errors,
            });
        }

        // A zero-permit semaphore would make acquire_owned wait forever.
        let sem = Arc::new(Semaphore::new(concurrency_limit.max(1)));
        let mut handles: Vec<tokio::task::JoinHandle<CommitTaskResult>> = Vec::new();

        for e in &self.edits {
            let sem = sem.clone();
            // acquire_owned only errors if the semaphore is closed; this one is
            // never closed, but propagate instead of unwrap (no unwrap rule).
            let permit = sem
                .acquire_owned()
                .await
                .map_err(|e| anyhow::anyhow!("semaphore acquire failed: {e}"))?;
            let path = e.path.clone();
            let content = e.proposed_content.clone();
            let original_checksum = e.original_checksum.clone();
            let h = tokio::spawn(async move {
                let _permit = permit;
                commit_one(path, content, original_checksum).await
            });
            handles.push(h);
        }

        let mut applied = Vec::new();
        let mut conflicts = Vec::new();
        let mut errors = Vec::new();
        for h in handles {
            match h.await {
                Ok(Ok((p, target, conflict, err, backup))) => {
                    if let Some(c) = conflict {
                        conflicts.push(c);
                    } else if let Some(e) = err {
                        errors.push(e);
                    } else {
                        applied.push((p, target, backup));
                    }
                }
                Ok(Err((path, e))) => errors.push((path, e.context("commit task failed"))),
                Err(e) => errors.push((
                    PathBuf::from("<commit task>"),
                    anyhow::Error::new(e).context("join error"),
                )),
            }
        }

        // If there were conflicts or errors, attempt rollback for files that were applied.
        if !conflicts.is_empty() || !errors.is_empty() {
            tracing::warn!("conflicts_or_errors_detected: attempting rollback for applied files");
            let mut rollback_errors: Vec<(PathBuf, anyhow::Error)> = Vec::new();
            for (p, target, backup) in &applied {
                if let Some(backup) = backup {
                    // Restore through the target the commit wrote, never a
                    // symlink's path: the backup sits beside the target.
                    if let Err(e) = tokio::fs::rename(backup, target).await {
                        rollback_errors.push((p.clone(), anyhow::Error::new(e)));
                    }
                } else {
                    // No backup exists; best-effort remove the file we wrote.
                    if let Err(e) = tokio::fs::remove_file(target).await {
                        rollback_errors.push((p.clone(), anyhow::Error::new(e)));
                    }
                }
            }

            // Append rollback errors to errors list
            for r in rollback_errors {
                errors.push(r);
            }

            // After rollback, clear applied to indicate nothing was successfully applied
            applied.clear();
        }

        // The batch is committed: its backups are no longer needed and must
        // not litter the user's tree.
        for (_, _, backup) in &applied {
            remove_backup(backup.as_deref()).await;
        }

        Ok(CommitResult {
            applied: applied.into_iter().map(|(p, _, _)| p).collect(),
            conflicts,
            errors,
        })
    }
}

/// Commit one staged edit: verify the target still matches the staged checksum
/// (holding an exclusive lock from the check through the rename), keep a
/// permission-preserving backup for rollback, and replace the target through a
/// temp file carrying its permissions.
async fn commit_one(path: PathBuf, content: String, original_checksum: String) -> CommitTaskResult {
    let target = match resolve_target(&path).await {
        Ok(target) => target,
        Err(e) => {
            let same = path.clone();
            return Ok((
                path.clone(),
                same,
                None,
                Some((path, anyhow::Error::new(e))),
                None,
            ));
        }
    };

    // Conflict detection: re-read the target and compare the checksum. The lock
    // stays held until the rename below, so another batch cannot write inside
    // the window; the content read is also what the backup holds.
    let (lock, staged, permissions) = match staged_state(&target, &original_checksum) {
        Staged::Conflict(msg) => {
            return Ok((path.clone(), target, Some((path, msg)), None, None));
        }
        Staged::Unreadable(e) => {
            return Ok((
                path.clone(),
                target,
                None,
                Some((path, anyhow::Error::new(e))),
                None,
            ));
        }
        Staged::New => (None, None, None),
        Staged::Unchanged {
            lock,
            content: staged,
        } => {
            let meta = match lock.metadata() {
                Ok(meta) => meta,
                Err(e) => {
                    return Ok((
                        path.clone(),
                        target,
                        None,
                        Some((path, anyhow::Error::new(e))),
                        None,
                    ));
                }
            };
            // A read-only target stays unwritable: rename would otherwise
            // replace it (and the temp would silently carry a new mode).
            if meta.permissions().readonly() {
                let e = std::io::Error::new(
                    std::io::ErrorKind::PermissionDenied,
                    "the file is read-only",
                );
                return Ok((
                    path.clone(),
                    target,
                    None,
                    Some((path, anyhow::Error::new(e))),
                    None,
                ));
            }
            (Some(lock), Some(staged), Some(meta.permissions()))
        }
    };
    // Kept alive (and released) until after the rename.
    let _lock = lock;

    // backup written in case we need rollback
    let mut backup: Option<PathBuf> = None;
    if let Some(staged) = &staged {
        // write backup; a failure is a per-file error like the others so the
        // batch still rolls back sibling writes
        match write_backup(&target, staged.as_bytes()).await {
            Ok(b) => backup = Some(b),
            Err(e) => {
                return Ok((
                    path.clone(),
                    target,
                    None,
                    Some((path, anyhow::Error::new(e))),
                    None,
                ));
            }
        }
    }

    // simple atomic write: write to temp then rename, beside the target so the
    // rename stays on one filesystem.
    let tmp = target.with_extension(format!("codemason_tmp_{}", Uuid::new_v4()));
    if let Err(e) = tokio::fs::write(&tmp, content.as_bytes()).await {
        remove_backup(backup.as_deref()).await;
        return Ok((
            path.clone(),
            target,
            None,
            Some((path, anyhow::Error::new(e))),
            None,
        ));
    }
    // The temp inherits the target's permissions before it takes the target's
    // place: an edit must not turn a 0600 file world-readable or a 0755 script
    // into a plain 0644 one.
    if let Some(permissions) = permissions
        && let Err(e) = tokio::fs::set_permissions(&tmp, permissions).await
    {
        let _ = tokio::fs::remove_file(&tmp).await;
        remove_backup(backup.as_deref()).await;
        return Ok((
            path.clone(),
            target,
            None,
            Some((path, anyhow::Error::new(e))),
            None,
        ));
    }
    if let Err(e) = tokio::fs::rename(&tmp, &target).await {
        // clean up the abandoned temp file so it does not leak on disk
        let _ = tokio::fs::remove_file(&tmp).await;
        remove_backup(backup.as_deref()).await;
        return Ok((
            path.clone(),
            target,
            None,
            Some((path, anyhow::Error::new(e))),
            None,
        ));
    }

    // successful write
    Ok((path, target, None, None, backup))
}

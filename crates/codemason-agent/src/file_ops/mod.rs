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
async fn write_backup(path: &Path, contents: &[u8]) -> std::io::Result<PathBuf> {
    use tokio::io::AsyncWriteExt as _;

    let mut name = path.file_name().unwrap_or_default().to_os_string();
    name.push(format!(".{}.codemason_backup", Uuid::new_v4()));
    let backup = path.with_file_name(name);
    let mut file = tokio::fs::OpenOptions::new()
        .write(true)
        .create_new(true)
        .open(&backup)
        .await?;
    let written = async {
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

/// Alias for the result produced by each commit task: the path, a conflict,
/// an error, and the backup this task wrote, if any (rollback and cleanup
/// must only touch a backup written by this commit, never a file found on disk).
type CommitTaskResult = anyhow::Result<(
    PathBuf,
    Option<(PathBuf, String)>,
    Option<(PathBuf, anyhow::Error)>,
    Option<PathBuf>,
)>;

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
    pub async fn stage_edit<P: AsRef<Path>>(&mut self, path: P, new_content: String) -> Result<()> {
        let path = path.as_ref().to_path_buf();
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
            return Ok(CommitResult {
                applied: self.edits.iter().map(|e| e.path.clone()).collect(),
                conflicts: Vec::new(),
                errors: Vec::new(),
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
                // simple atomic write: write to temp then rename
                let tmp = path.with_extension(format!("codemason_tmp_{}", Uuid::new_v4()));
                // backup written in case we need rollback
                let mut backup: Option<PathBuf> = None;

                // Conflict detection: re-read current file and compare checksum
                if path.exists() {
                    match tokio::fs::read_to_string(&path).await {
                        Ok(cur) => {
                            let cur_sum =
                                format!("sha256:{}", hex::encode(Sha256::digest(cur.as_bytes())));
                            if cur_sum != original_checksum {
                                return Ok((
                                    path.clone(),
                                    Some((
                                        path.clone(),
                                        "checksum mismatch: file changed since staging".to_string(),
                                    )),
                                    None,
                                    None,
                                ));
                            }
                            // write backup; a failure is a per-file error like the
                            // others so the batch still rolls back sibling writes
                            match write_backup(&path, cur.as_bytes()).await {
                                Ok(b) => backup = Some(b),
                                Err(e) => {
                                    return Ok((
                                        path.clone(),
                                        None,
                                        Some((path, anyhow::Error::new(e))),
                                        None,
                                    ));
                                }
                            }
                        }
                        Err(e) => {
                            return Ok((
                                path.clone(),
                                None,
                                Some((path.clone(), anyhow::Error::new(e))),
                                None,
                            ));
                        }
                    }
                }

                if let Err(e) = tokio::fs::write(&tmp, content.as_bytes()).await {
                    remove_backup(backup.as_deref()).await;
                    return Ok((
                        path.clone(),
                        None,
                        Some((path, anyhow::Error::new(e))),
                        None,
                    ));
                }
                if let Err(e) = tokio::fs::rename(&tmp, &path).await {
                    // clean up the abandoned temp file so it does not leak on disk
                    let _ = tokio::fs::remove_file(&tmp).await;
                    remove_backup(backup.as_deref()).await;
                    return Ok((
                        path.clone(),
                        None,
                        Some((path, anyhow::Error::new(e))),
                        None,
                    ));
                }

                // successful write
                Ok((path.clone(), None, None, backup))
            });
            handles.push(h);
        }

        let mut applied = Vec::new();
        let mut conflicts = Vec::new();
        let mut errors = Vec::new();
        for h in handles {
            match h.await {
                Ok(Ok((p, conflict, err, backup))) => {
                    if let Some(c) = conflict {
                        conflicts.push(c);
                    } else if let Some(e) = err {
                        errors.push(e);
                    } else {
                        applied.push((p, backup));
                    }
                }
                Ok(Err(e)) => return Err(e).context("commit task failed"),
                Err(e) => return Err(anyhow::Error::new(e)).context("join error"),
            }
        }

        // If there were conflicts or errors, attempt rollback for files that were applied.
        if !conflicts.is_empty() || !errors.is_empty() {
            tracing::warn!("conflicts_or_errors_detected: attempting rollback for applied files");
            let mut rollback_errors: Vec<(PathBuf, anyhow::Error)> = Vec::new();
            for (p, backup) in &applied {
                if let Some(backup) = backup {
                    if let Err(e) = tokio::fs::rename(backup, p).await {
                        rollback_errors.push((p.clone(), anyhow::Error::new(e)));
                    }
                } else {
                    // No backup exists; best-effort remove the file we wrote.
                    if let Err(e) = tokio::fs::remove_file(&p).await {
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
        for (_, backup) in &applied {
            remove_backup(backup.as_deref()).await;
        }

        Ok(CommitResult {
            applied: applied.into_iter().map(|(p, _)| p).collect(),
            conflicts,
            errors,
        })
    }
}

//! High-level batch-edit API.
//!
//! Applies a collection of `(path, new_content)` edits through the
//! [`EditStaging`] flow; this is the entry point used by tools and skills that
//! need concurrent multi-file edits.

use super::{CommitResult, EditStaging};
use anyhow::{Context, Result, anyhow, bail};
use std::path::{Path, PathBuf};

/// Check that `path` stays inside `workspace_root`, resolving every symlink on
/// the way to the target (the deepest existing ancestor is canonicalised, then
/// the missing tail is re-appended lexically).
///
/// Returns the path to stage: relative paths are joined to the canonical root,
/// while an absolute path keeps its spelling so a symlinked leaf is still
/// reported as the staged path and edited through to its target.
async fn contained_path(workspace_root: &Path, path: &Path) -> Result<PathBuf> {
    let canon_root = tokio::fs::canonicalize(workspace_root)
        .await
        .with_context(|| format!("canonicalizing workspace root {}", workspace_root.display()))?;
    let joined = if path.is_absolute() {
        path.to_path_buf()
    } else {
        canon_root.join(path)
    };
    let joined = crate::session::loop_state::lexical_normalize(&joined);
    // Keep an absolute caller path's spelling so `CommitResult::applied`
    // reports the path the caller staged; the containment check already ran on
    // the normalised form above.
    let stage_path = if path.is_absolute() {
        path.to_path_buf()
    } else {
        joined.clone()
    };

    let mut probe = joined;
    let mut tail: Vec<std::ffi::OsString> = Vec::new();
    let resolved = loop {
        match tokio::fs::canonicalize(&probe).await {
            Ok(found) => break found,
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => {
                let Some(name) = probe.file_name() else {
                    bail!("{} has no existing ancestor", path.display());
                };
                tail.push(name.to_os_string());
                probe = probe
                    .parent()
                    .ok_or_else(|| anyhow!("{} has no parent", path.display()))?
                    .to_path_buf();
            }
            Err(e) => {
                return Err(anyhow::Error::new(e))
                    .with_context(|| format!("resolving {}", path.display()));
            }
        }
    };
    let mut resolved = resolved;
    for part in tail.iter().rev() {
        resolved.push(part);
    }
    if !resolved.starts_with(&canon_root) {
        bail!(
            "{} resolves outside the workspace root {}",
            path.display(),
            workspace_root.display()
        );
    }
    Ok(stage_path)
}

/// High-level API: apply a batch of (path, `new_content`) pairs using the `EditStaging` flow.
/// This is the entry point used by tools and skills to perform concurrent edits.
///
/// Every path is contained to `workspace_root`: relative paths are joined to it
/// and any path whose resolved target (symlinks included) lies outside it is
/// refused before anything is staged or written.
///
/// # Errors
///
/// Returns an error if:
/// - A path resolves outside `workspace_root`
/// - File I/O errors occur when reading original files during staging
/// - Errors from `staging.stage_edit()` (file read failures)
/// - Errors from `staging.commit_all()` (write failures, conflict detection, join errors)
pub async fn apply_batch_edits<I>(
    workspace_root: &Path,
    pairs: I,
    concurrency: usize,
    dry_run: bool,
) -> Result<CommitResult>
where
    I: IntoIterator<Item = (PathBuf, String)>,
{
    let mut staging = EditStaging::new(dry_run);
    for (p, content) in pairs {
        let path = contained_path(workspace_root, &p).await?;
        staging.stage_edit(path, content).await?;
    }
    let res = staging.commit_all(concurrency).await?;
    Ok(res)
}

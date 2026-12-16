//! What a permission request will do, for the permission dialog.
//!
//! A permission request raised for a tool call carries that call: its id,
//! name and the input it will run with, after any `pre_tool_use` hook (the
//! `tool_call` entry of the request's metadata, from
//! `Event::PermissionRequested`). [`permission_preview`] previews exactly
//! that input: the diffs an edit will make, or the full command a `Bash`
//! call will run. A `Write` or `create` of a file that exists is diffed
//! against the file's current contents. A request without a call has no
//! preview, and the dialog shows the request text.
//!
//! Depends on `codemason-config` (the request type), `serde_json`,
//! [`crate::diff_view`] and [`crate::message_text`].

use std::path::Path;
use std::sync::{Mutex, OnceLock};

use codemason_config::permission::PermissionRequest;
use serde_json::Value;

use crate::diff_view::{FileDiff, diffs_from_tool_input, file_diff};
use crate::message_text::canonical_tool_name;

/// Largest existing file read to diff a `Write` against, in bytes.
const MAX_CURRENT_BYTES: u64 = 1024 * 1024;

/// A preview of what a permission request will do.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum PermissionPreview {
    /// The files an edit will change.
    Diffs(Vec<FileDiff>),
    /// The full command a shell call will run.
    Command(String),
}

/// The tool name and input of the call `request` is about, if it carries
/// one.
fn request_call(request: &PermissionRequest) -> Option<(&str, &Value)> {
    let call = request.metadata.get("tool_call")?;
    Some((call.get("name")?.as_str()?, call.get("input")?))
}

/// `diff` of a whole-file write, redone against the file's current
/// contents when it exists under `working_dir` and is small enough to read.
///
/// The model-supplied path is never trusted: a path that is absolute or
/// resolves outside `working_dir` (through `..` or a symlink) is not read and
/// `diff` is returned unchanged.
fn against_current(diff: FileDiff, working_dir: &Path, content: &str) -> FileDiff {
    let Ok(root) = std::fs::canonicalize(working_dir) else {
        return diff;
    };
    let requested = working_dir.join(&diff.path);
    let Ok(path) = std::fs::canonicalize(&requested) else {
        return if requested.exists() {
            diff
        } else {
            // A file that does not exist yet: every line is new.
            FileDiff {
                whole_file: false,
                ..diff
            }
        };
    };
    if !path.starts_with(&root) {
        return diff;
    }
    let current = std::fs::metadata(&path)
        .ok()
        .filter(|meta| meta.is_file() && meta.len() <= MAX_CURRENT_BYTES)
        .and_then(|_| std::fs::read_to_string(&path).ok());
    match current {
        Some(current) => file_diff(&diff.path, &current, content),
        None => diff,
    }
}

/// The last preview and the key it was computed for, so a dialog redrawn
/// every frame does not re-read and re-diff the file each time.
fn preview_cache() -> &'static Mutex<Option<(String, Option<PermissionPreview>)>> {
    static CACHE: OnceLock<Mutex<Option<(String, Option<PermissionPreview>)>>> = OnceLock::new();
    CACHE.get_or_init(|| Mutex::new(None))
}

/// A key naming the request and working directory a preview was computed
/// for; a different request or directory is a cache miss.
fn preview_key(request: &PermissionRequest, working_dir: &Path) -> String {
    format!(
        "{}\0{}\0{}\0{}",
        request.id,
        request.tool_call_id.as_deref().unwrap_or_default(),
        working_dir.display(),
        request.patterns.join("\u{1f}")
    )
}

/// Compute the preview of `request` without the cache.
fn compute_preview(request: &PermissionRequest, working_dir: &Path) -> Option<PermissionPreview> {
    let (name, input) = request_call(request)?;
    let diffs = diffs_from_tool_input(name, input);
    if !diffs.is_empty() {
        let content = input
            .get("content")
            .and_then(Value::as_str)
            .unwrap_or_default();
        let diffs = diffs
            .into_iter()
            .map(|diff| {
                if diff.whole_file {
                    against_current(diff, working_dir, content)
                } else {
                    diff
                }
            })
            .collect();
        return Some(PermissionPreview::Diffs(diffs));
    }
    if canonical_tool_name(name) == "Bash" {
        return input
            .get("command")
            .and_then(Value::as_str)
            .map(|command| PermissionPreview::Command(command.to_string()));
    }
    None
}

/// The preview of `request`.
///
/// # Arguments
///
/// * `request` - the permission request.
/// * `working_dir` - the directory a relative path in the call is under.
///
/// # Returns
///
/// The diffs of an edit call, or the command of a `Bash` call; `None` for a
/// request without a call, or for any other tool.
#[must_use]
pub fn permission_preview(
    request: &PermissionRequest,
    working_dir: &Path,
) -> Option<PermissionPreview> {
    let key = preview_key(request, working_dir);
    {
        let guard = preview_cache()
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        if let Some((cached_key, cached)) = guard.as_ref()
            && *cached_key == key
        {
            return cached.clone();
        }
    }
    let preview = compute_preview(request, working_dir);
    let mut guard = preview_cache()
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner);
    *guard = Some((key, preview.clone()));
    preview
}

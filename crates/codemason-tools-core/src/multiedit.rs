//! Atomic batch text replacement tool for editing multiple files.
//!
//! Provides [`MultiEditTool`], which applies multiple search-and-replace
//! operations across one or more files atomically. All edits are validated
//! before any files are written - if any match fails, no files are modified.
//!
//! # Matching (editrenewal FR-004 / FR-009, amended by editplan P2)
//!
//! Each edit is resolved with the fallback cascade in
//! [`find_replacement_cascade`]: exact -> whitespace-flexible ->
//! indent-normalised. The first lane producing exactly one match wins. If
//! every lane fails, the error carries a line-similarity hint (P2.6) or
//! multi-match disambiguation (P2.7) so the model's next attempt lands closer.
//!
//! # Dry-run mode
//!
//! Pass `"dry_run": true` to validate every edit and preview the changes
//! without writing any files.
//!
//! # Parameter names (editrenewal FR-009)
//!
//! Each edit object accepts the canonical parameter names `file_path`,
//! `old_string`, and `new_string`. For backward compatibility during the
//! deprecation window, the legacy names `path`, `old_str`, and `new_str` are
//! still accepted and normalised to the canonical names before execution.
//!
//! # Ordering & overlap safety (WSPLAN Milestone 3)
//!
//! Edits targeting the same file are resolved against the **original** file
//! content to produce absolute byte ranges, checked for overlap, and then
//! applied from the highest end-offset to the lowest so that earlier edits'
//! offsets remain stable regardless of the JSON input order. Overlapping
//! edits on the same file produce a clear error naming the edit indices and
//! file path.

use anyhow::{Context, Result, bail};
use serde_json::{Value, json};
use std::collections::HashMap;
use std::path::{Path, PathBuf};

use super::edit_common::{
    STALE_BYPASS_NOTE, check_stale_file, exact_unique_anchors, record_edit_timestamp,
};
use super::edit_log::{EntryExtras, log_edit_operation, log_edit_operation_ex};
use super::path_util::resolve_path;
use super::replace::{
    CascadeFail, CascadeMatch, FindDiag, FindError, MatchLane, disambiguation_hint,
    find_flexible_replacement_range, find_replacement_cascade, format_match_failure, length_note,
};
use super::{Tool, ToolContext, ToolOutput};
use crate::check_path_within_allowed_roots_cached;

/// An edit match failed with `outcome`; log the failure (with the match lane
/// and a length note) and return it as the tool error.
///
/// `#[allow(dead_code)]` - used by the lib build but not by the test target that
/// re-imports this source via `#[path]`.
#[allow(dead_code)]
fn fail_match(
    ctx: &ToolContext,
    path: &Path,
    old_str: &str,
    new_str: &str,
    outcome: String,
    lane: &'static str,
    dry_run: bool,
) -> anyhow::Error {
    log_edit_operation_ex(
        &ctx.working_dir,
        path,
        EntryExtras {
            tool: "multi_edit",
            old_str,
            new_str,
            outcome: &outcome,
            dry_run,
            match_lane: Some(lane),
            note: length_note(old_str),
        },
    );
    anyhow::anyhow!(outcome)
}

/// Applies multiple search-and-replace edits across one or more files atomically.
///
/// Each edit specifies a file path, an exact search string, and its replacement.
/// All edits are validated first (each `old_string` must match exactly once in
/// its target file). Only after all validations pass are the files written. If
/// any edit fails validation, no files are modified.
///
/// `#[allow(dead_code)]` - the type is registered and used by the lib target,
/// but it is never directly constructed by the external integration test target
/// that re-imports this source via `#[path]`.
#[allow(dead_code)]
pub struct MultiEditTool;

/// The files a `multi_edit` call would edit, for the permission layer: each
/// one is checked on its own, so a path rule or the directory denylist sees
/// every file in `edits[]`, not just the first.
///
/// `input` is the tool's JSON input; each edit names its file by `file_path`
/// or the legacy `path`. Returns an empty list when `edits` is missing; the
/// tool refuses such a call itself, and the caller falls back to its
/// single-resource check.
pub fn permission_paths(input: &Value) -> Vec<String> {
    input["edits"]
        .as_array()
        .map(|edits| {
            edits
                .iter()
                .filter_map(|e| e["file_path"].as_str().or_else(|| e["path"].as_str()))
                .map(str::to_string)
                .collect()
        })
        .unwrap_or_default()
}
// `MultiEditTool` is constructed and registered via
// `crates/codemason-tools-core/src/lib.rs`. The "never constructed" warning
// appears only because the integration test target re-imports this source
// file via `#[path]` and compiles a fresh copy that is not wired into a
// registry.
/// A single edit operation parsed from the input JSON.
///
/// `#[allow(dead_code)]` - used by the lib build but not by the test target that
/// re-imports this source via `#[path]`.
#[allow(dead_code)]
struct EditOp {
    path: PathBuf,
    old_str: String,
    new_str: String,
    /// Opt-in whitespace-collapse matching for this edit (default false).
    collapse_ws: bool,
}

/// A resolved edit: the original input index, the byte range against the
/// original file content, and the replacement text.
///
/// `#[allow(dead_code)]` - used by the lib build but not by the test target that
/// re-imports this source via `#[path]`.
#[allow(dead_code)]
struct ResolvedEdit {
    /// Index of this edit in the original JSON `edits` array (for diagnostics).
    input_index: usize,
    /// Which cascade lane matched this edit (for the success log).
    lane: MatchLane,
    /// Inclusive start byte offset against the original file content.
    start: usize,
    /// Exclusive end byte offset against the original file content.
    end: usize,
    /// Replacement text (inserted verbatim - never re-indented).
    effective_new: String,
    /// Original `old_str` line count (for stats).
    old_lines: usize,
    /// Effective new line count (for stats).
    new_lines: usize,
}

#[async_trait::async_trait]
impl Tool for MultiEditTool {
    fn name(&self) -> &'static str {
        "multi_edit"
    }

    /// # Errors
    ///
    /// Returns an error if the `edits` array is missing, malformed, or empty.
    ///
    /// Workflow and failure-recovery rules come FIRST: tool references truncate
    /// descriptions, so the read-first / uniqueness / stale-retry guidance and
    /// the follow-the-hint recovery advice must lead.
    fn description(&self) -> &'static str {
        "Apply multiple surgical text edits to one or more files atomically. \
         WORKFLOW: read each target section before editing and copy every \
         `old_string` verbatim from what you read, including exact \
         indentation and whitespace; include 3-5 lines of context around each \
         change point so every match is unique, and keep each `old_string` \
         under 20 lines where possible. After any successful edit, your \
         in-context copy of that file is stale: re-read before composing the \
         next `old_string` for it. Each edit must match exactly once in its \
         file; if any single edit fails validation, no files are modified \
         (atomic rollback), so split uncertain batches into separate \
         `multi_edit` calls or single `Edit` calls. On failure the error names \
         the failing edit index and tells you what to do - follow it: \
         not-found errors include a numbered near-miss snippet (\"almost \
         matches a block starting at line N - rebuild old_string from the \
         snippet\"), so rebuild that edit's needle from the snippet instead of \
         guessing; multiple-match errors list numbered candidate blocks, so \
         extend old_string with unique context from the one you want. Retry a \
         failing needle at most twice, then re-read the file fresh and \
         rebuild. When exact matching fails, a fallback cascade retries with \
         whitespace-flexible and indent-normalised matching before erroring; \
         a whitespace run may only fold across a line boundary when both the \
         needle run and the matched file run contain a newline, so matching \
         can never join or split lines (use `patch` or `apply_patch` for \
         line-structure changes). Each edit also accepts `collapse_whitespace` \
         (boolean, default false) to relax matching for that edit: backslash \
         escapes (\\t, \\n, \\r, \\\\) in old_string are decoded and every \
         whitespace run matches a non-empty whitespace run in the file (same \
         line-boundary rule). Line endings are matched and preserved. Required \
         parameter: `edits` (array of edit objects); each edit object must \
         provide `file_path` (string), `old_string` (string), and `new_string` \
         (string). Edits to the same file are overlap-checked and applied \
         highest-offset-first, so input order does not matter. Legacy aliases \
         `path`/`old_str`/`new_str` are accepted inside each edit object but \
         deprecated."
    }

    fn parameters_schema(&self) -> Value {
        json!({
            "type": "object",
            "properties": {
                "edits": {
                    "type": "array",
                    "description": "REQUIRED. Array of edit operations to apply. Each edit is a single-instance exact replacement.",
                    "items": {
                        "type": "object",
                        "properties": {
                            "file_path": {
                                "type": "string",
                                "description": "REQUIRED. Absolute path to the file to edit"
                            },
                            "old_string": {
                                "type": "string",
                                "description": "REQUIRED. String to find (must match exactly once, byte-for-byte)"
                            },
                            "new_string": {
                                "type": "string",
                                "description": "REQUIRED. Replacement string"
                            },
                            "collapse_whitespace": {
                                "type": "boolean",
                                "description": "If true, relax matching for this edit: backslash escapes (\\t, \\n, \\r, \\\\) in old_string are decoded and every whitespace run matches a non-empty whitespace run in the file. Default false (byte-for-byte exact).",
                                "default": false
                            },
                            "path": {
                                "type": "string",
                                "description": "Legacy alias for file_path (deprecated)"
                            },
                            "old_str": {
                                "type": "string",
                                "description": "Legacy alias for old_string (deprecated)"
                            },
                            "new_str": {
                                "type": "string",
                                "description": "Legacy alias for new_string (deprecated)"
                            }
                        },
                        "required": ["file_path", "old_string", "new_string"],
                        "additionalProperties": false
                    }
                }
            },
            "required": ["edits"],
            "additionalProperties": false
        })
    }

    fn permission_category(&self) -> &'static str {
        "file:write"
    }

    /// Executes all edits atomically.
    ///
    /// # Errors
    ///
    /// Returns an error if the `edits` array is missing or empty, if any file
    /// cannot be read, if any `old_str` does not match exactly once in its
    /// target file, or if two edits on the same file overlap.
    async fn execute(&self, input: Value, ctx: &ToolContext) -> Result<ToolOutput> {
        let dry_run = input
            .get("dry_run")
            .and_then(serde_json::Value::as_bool)
            .unwrap_or(false);

        let edits_arr = input["edits"]
            .as_array()
            .context("Missing required 'edits' array parameter")?;

        if edits_arr.is_empty() {
            bail!("The 'edits' array is empty. Provide at least one edit operation.");
        }

        // Parse all edit operations. Accept the canonical parameter names
        // (file_path, old_string, new_string) and the legacy names
        // (path, old_str, new_str) for backward compatibility (editrenewal
        // FR-009 / FR-012).
        let mut ops: Vec<EditOp> = Vec::with_capacity(edits_arr.len());
        for (i, edit) in edits_arr.iter().enumerate() {
            let path_str = edit["file_path"]
                .as_str()
                .or_else(|| edit["path"].as_str())
                .with_context(|| format!("Edit {i}: missing 'file_path' (or legacy 'path')"))?;
            let old_str = edit["old_string"]
                .as_str()
                .or_else(|| edit["old_str"].as_str())
                .with_context(|| format!("Edit {i}: missing 'old_string' (or legacy 'old_str')"))?;
            let new_str = edit["new_string"]
                .as_str()
                .or_else(|| edit["new_str"].as_str())
                .with_context(|| format!("Edit {i}: missing 'new_string' (or legacy 'new_str')"))?;
            let collapse_ws = edit
                .get("collapse_whitespace")
                .and_then(serde_json::Value::as_bool)
                .unwrap_or(false);

            let path = resolve_path(&ctx.working_dir, path_str);

            // SEC-codemason-tools-core-001: every edit target must stay inside the
            // allowed roots. This is the same containment check `edit.rs` and
            // the other file tools apply; without it `multi_edit` was the sole
            // file tool that could be pointed at an absolute path or a `..`
            // path outside the workspace and overwrite any file the agent's
            // uid can write.
            check_path_within_allowed_roots_cached(
                &path,
                &ctx.working_dir,
                &ctx.allowed_roots,
                &ctx.canonical_cache,
            )
            .with_context(|| format!("Edit {i}: file path {}", path.display()))?;

            ops.push(EditOp {
                path,
                old_str: old_str.to_string(),
                new_str: new_str.to_string(),
                collapse_ws,
            });
        }

        // Collect unique paths and acquire locks in sorted order to prevent deadlocks.
        let mut unique_paths: Vec<PathBuf> = ops.iter().map(|op| op.path.clone()).collect();
        unique_paths.sort();
        unique_paths.dedup();

        // Acquire all file locks before reading/writing.
        let mut _locks = Vec::new();
        for path in &unique_paths {
            _locks.push(super::file_lock::lock_file(path).await);
        }

        // Phase 1: Read all target files once. Each edit is resolved against
        // this ORIGINAL content so byte ranges are stable and comparable.
        //
        // F-5: bytes + explicit UTF-8 validation give a precise encoding
        // error instead of the blanket read-failure context.
        //
        // F-4: a leading UTF-8 BOM is stripped for matching and re-prefixed
        // on write (Phase 5), so first-line edits can match and the file
        // keeps its original encoding.
        let mut file_contents: HashMap<PathBuf, String> = HashMap::new();
        let mut had_bom: HashMap<PathBuf, bool> = HashMap::new();
        for path in &unique_paths {
            let bytes = tokio::fs::read(path)
                .await
                .with_context(|| format!("Failed to read file: {}", path.display()))?;
            let content = String::from_utf8(bytes).map_err(|_| {
                anyhow::anyhow!(
                    "Failed to read file {}: the file is not valid UTF-8; \
                     edit tools require UTF-8 text files",
                    path.display()
                )
            })?;
            let (bom, stripped) = match content.strip_prefix('\u{feff}') {
                Some(rest) => (true, rest.to_string()),
                None => (false, content),
            };
            had_bom.insert(path.clone(), bom);
            file_contents.insert(path.clone(), stripped);
        }

        // Phase 1b: Stale-file detection (editrenewal FR-003 / FR-009).
        // For every target file that the session has recorded a read
        // timestamp for, reject the batch if the file was modified after it
        // was read. P1.3: refresh the read timestamp once so the model's next
        // attempt starts from the live content. A stale file passes when every
        // edit on it is an exact, unique anchor in the live content.
        let mut stale_bypassed: Vec<&PathBuf> = Vec::new();
        for path in &unique_paths {
            if let Err(e) = check_stale_file(path, ctx) {
                let live = file_contents.get(path).map_or("", String::as_str);
                let anchors = ops
                    .iter()
                    .filter(|op| &op.path == path)
                    .map(|op| op.old_str.as_str());
                if exact_unique_anchors(live, anchors) {
                    stale_bypassed.push(path);
                    continue;
                }
                record_edit_timestamp(path, ctx);
                for op in &ops {
                    if &op.path == path {
                        log_edit_operation_ex(
                            &ctx.working_dir,
                            &op.path,
                            EntryExtras {
                                tool: "multi_edit",
                                old_str: &op.old_str,
                                new_str: &op.new_str,
                                outcome: &format!("stale-file rejected: {e}"),
                                dry_run,
                                match_lane: None,
                                note: Some("stale retry-once: read timestamp refreshed"),
                            },
                        );
                    }
                }
                bail!(
                    "{e}. The session's read timestamp has been refreshed - \
                     re-issue the batch against the live content."
                );
            }
        }
        // Phase 2: Resolve every edit against the original file content and
        // group resolved edits by file path. Uses the strict exact-byte matcher.
        let mut resolved_by_file: HashMap<PathBuf, Vec<ResolvedEdit>> = HashMap::new();
        for (i, op) in ops.iter().enumerate() {
            let original = file_contents
                .get(&op.path)
                .with_context(|| format!("Missing original content for {}", op.path.display()))?;

            let (lane, start, end, effective_new) = if op.collapse_ws {
                match find_flexible_replacement_range(original, &op.old_str, &op.new_str) {
                    Ok((s, e, ns)) => (MatchLane::Flexible, s, e, ns),
                    Err(e) => {
                        let err_prefix = match e {
                            FindError::NotFound => super::replace::not_found_hint(
                                original,
                                &op.old_str,
                                &op.path,
                                Some(i),
                                false,
                            ),
                            FindError::MultipleMatches(n) => {
                                let decoded = super::replace::decode_escapes(&op.old_str);
                                let starts: Vec<usize> = original
                                    .match_indices(decoded.as_str())
                                    .take(3)
                                    .map(|(x, _)| x)
                                    .collect();
                                format!(
                                    "Edit {}: {}\n{}",
                                    i,
                                    format_match_failure(&FindDiag::multiple(n), &op.path),
                                    disambiguation_hint(original, &op.old_str, &starts)
                                )
                            }
                        };
                        let err = format!("{err_prefix} (collapse_whitespace mode)");
                        let lane_str = match e {
                            FindError::NotFound => "not_found",
                            FindError::MultipleMatches(_) => "multiple",
                        };
                        return Err(fail_match(
                            ctx,
                            &op.path,
                            &op.old_str,
                            &op.new_str,
                            err,
                            lane_str,
                            dry_run,
                        ));
                    }
                }
            } else {
                match find_replacement_cascade(original, &op.old_str, &op.new_str) {
                    CascadeMatch::Found {
                        lane,
                        start,
                        end,
                        new_str,
                    } => (lane, start, end, new_str),
                    CascadeMatch::Failed(CascadeFail::NotFound) => {
                        let err = super::replace::not_found_hint(
                            original,
                            &op.old_str,
                            &op.path,
                            Some(i),
                            false,
                        );
                        return Err(fail_match(
                            ctx,
                            &op.path,
                            &op.old_str,
                            &op.new_str,
                            err,
                            "not_found",
                            dry_run,
                        ));
                    }
                    CascadeMatch::Failed(CascadeFail::MultipleMatches {
                        lane: m_lane,
                        count,
                        starts,
                    }) => {
                        let err = format!(
                            "Edit {}: {}\n{}",
                            i,
                            format_match_failure(&FindDiag::multiple(count), &op.path),
                            disambiguation_hint(original, &op.old_str, &starts)
                        );
                        return Err(fail_match(
                            ctx,
                            &op.path,
                            &op.old_str,
                            &op.new_str,
                            err,
                            m_lane.as_str(),
                            dry_run,
                        ));
                    }
                }
            };

            let old_lines = original[start..end].lines().count().max(1);
            let new_lines = effective_new.lines().count();

            resolved_by_file
                .entry(op.path.clone())
                .or_default()
                .push(ResolvedEdit {
                    input_index: i,
                    lane,
                    start,
                    end,
                    effective_new,
                    old_lines,
                    new_lines,
                });
        }
        // Phase 3: Overlap detection. For each file, verify no two resolved
        // edits' byte ranges (against the original content) intersect. Ranges
        // that merely touch (a.end == b.start) are allowed.
        for (path, edits) in &resolved_by_file {
            for a in 0..edits.len() {
                for b in (a + 1)..edits.len() {
                    let ea = &edits[a];
                    let eb = &edits[b];
                    if ea.start < eb.end && eb.start < ea.end {
                        let err = format!(
                            "Edits {} and {} overlap in {} (bytes {}-{} and {}-{}). \
                             Merge them into a single edit or remove one.",
                            ea.input_index,
                            eb.input_index,
                            path.display(),
                            ea.start,
                            ea.end,
                            eb.start,
                            eb.end
                        );
                        log_edit_operation(
                            &ctx.working_dir,
                            "multi_edit",
                            path,
                            "",
                            "",
                            &err,
                            dry_run,
                        );
                        bail!(err);
                    }
                }
            }
        }

        // Phase 4: Apply edits per file, highest end-offset first so that
        // earlier (lower-offset) edits' ranges remain valid against the
        // in-memory content as it grows or shrinks. This makes the JSON input
        // order irrelevant for non-overlapping edits.
        struct FileStats {
            edits: usize,
            added: usize,
            removed: usize,
        }
        let mut file_stats: HashMap<PathBuf, FileStats> = HashMap::new();
        let mut total_edits = 0usize;
        let mut total_added = 0usize;
        let mut total_removed = 0usize;

        for (path, edits) in resolved_by_file.iter_mut() {
            // Sort end-to-start (descending by end, tie-break by start desc).
            edits.sort_by(|a, b| b.end.cmp(&a.end).then(b.start.cmp(&a.start)));

            let content = file_contents
                .get_mut(path)
                .with_context(|| format!("Missing live content for {}", path.display()))?;

            for edit in &mut *edits {
                // F-3: splice offsets come from the matcher lanes; assert the
                // char-boundary invariant in debug builds so a lane regression
                // panics instead of slicing mid-char.
                debug_assert!(
                    content.is_char_boundary(edit.start) && content.is_char_boundary(edit.end)
                );
                *content = format!(
                    "{}{}{}",
                    &content[..edit.start],
                    edit.effective_new,
                    &content[edit.end..]
                );
            }

            let edits_count = edits.len();
            let added: usize = edits.iter().map(|e| e.new_lines).sum();
            let removed: usize = edits.iter().map(|e| e.old_lines).sum();

            file_stats.insert(
                path.clone(),
                FileStats {
                    edits: edits_count,
                    added,
                    removed,
                },
            );
            total_edits += edits_count;
            total_added += added;
            total_removed += removed;
        }

        // Phase 5: Write all modified files (skipped in dry-run mode).
        // F-4: files whose BOM was stripped at read time get it re-prefixed.
        // TL-12: written all-or-nothing as far as the filesystem allows (see
        // `write_all_staged`), so a failed write no longer leaves some files
        // edited and others not without saying which.
        let mut write_errors: Vec<String> = Vec::new();
        if !dry_run {
            let staged: Vec<(PathBuf, Vec<u8>)> = file_contents
                .iter()
                .filter(|(path, _)| file_stats.contains_key(*path))
                .map(|(path, content)| {
                    let bytes = if had_bom.get(path).copied().unwrap_or(false) {
                        let mut bytes = b"\xef\xbb\xbf".to_vec();
                        bytes.extend_from_slice(content.as_bytes());
                        bytes
                    } else {
                        content.as_bytes().to_vec()
                    };
                    (path.clone(), bytes)
                })
                .collect();
            match write_all_staged(&staged).await {
                Ok(()) => {
                    // Refresh the read timestamps so a follow-up edit in the
                    // same session does not trip the stale-file check on a
                    // file we just wrote (editrenewal FR-003).
                    for (path, _) in &staged {
                        record_edit_timestamp(path, ctx);
                    }
                }
                Err(e) => write_errors.push(e),
            }
        }

        if let Some(first_err) = write_errors.first() {
            for (path, edits) in &resolved_by_file {
                for edit in edits {
                    log_edit_operation(
                        &ctx.working_dir,
                        "multi_edit",
                        path,
                        &ops[edit.input_index].old_str,
                        &ops[edit.input_index].new_str,
                        &format!("write error: {first_err}"),
                        dry_run,
                    );
                }
            }
            bail!("{first_err}");
        }

        // Log a success entry for every resolved edit operation.
        for (path, edits) in &resolved_by_file {
            for edit in edits {
                log_edit_operation_ex(
                    &ctx.working_dir,
                    path,
                    EntryExtras {
                        tool: "multi_edit",
                        old_str: &ops[edit.input_index].old_str,
                        new_str: &ops[edit.input_index].new_str,
                        outcome: "success",
                        dry_run,
                        match_lane: Some(edit.lane.as_str()),
                        note: stale_bypassed.contains(&path).then_some(STALE_BYPASS_NOTE),
                    },
                );
            }
        }

        let file_count = file_stats.len();

        // Build per-file stats array sorted by path for stable display order.
        let mut sorted_paths: Vec<&PathBuf> = file_stats.keys().collect();
        sorted_paths.sort();
        let per_file: Vec<serde_json::Value> = sorted_paths
            .iter()
            .map(|p| {
                let s = &file_stats[*p];
                json!({
                    "path": p.to_string_lossy(),
                    "edits": s.edits,
                    "added": s.added,
                    "removed": s.removed,
                })
            })
            .collect();

        let summary = format!(
            "{} {} edit{} across {} file{}",
            if dry_run { "Would apply" } else { "Applied" },
            total_edits,
            if total_edits == 1 { "" } else { "s" },
            file_count,
            if file_count == 1 { "" } else { "s" },
        );

        Ok(ToolOutput {
            content: summary,
            metadata: Some(json!({
                "file_count": file_count,
                "edits": total_edits,
                "dry_run": dry_run,
                "lines_added": total_added,
                "lines_removed": total_removed,
                "file_stats": per_file,
            })),
        })
    }
}

// Unit tests

/// Write every `(path, bytes)` pair, all or nothing as far as the filesystem
/// allows (TL-12).
///
/// Each new content is first staged in a temp file beside its target, taking
/// the target's permissions; if any staging write fails, the temps are removed
/// and no file is touched. The temps are then renamed over their targets (a
/// symlink's target is replaced, not the link). A rename can still fail, for
/// example on a file another process holds open on Windows; the error then
/// names the files that were already replaced.
async fn write_all_staged(files: &[(PathBuf, Vec<u8>)]) -> std::result::Result<(), String> {
    let mut staged: Vec<(PathBuf, PathBuf)> = Vec::with_capacity(files.len());
    for (path, bytes) in files {
        match stage_file(path, bytes).await {
            Ok(pair) => staged.push(pair),
            Err(e) => {
                for (_, temp) in &staged {
                    // INTENTIONAL: best-effort cleanup; nothing was replaced yet
                    let _ = tokio::fs::remove_file(temp).await;
                }
                return Err(format!(
                    "Failed to write file: {}: {e}; no file was modified",
                    path.display()
                ));
            }
        }
    }

    let mut replaced: Vec<String> = Vec::new();
    for (index, (target, temp)) in staged.iter().enumerate() {
        if let Err(e) = tokio::fs::rename(temp, target).await {
            for (_, left) in &staged[index..] {
                // INTENTIONAL: best-effort cleanup of the temps not yet renamed
                let _ = tokio::fs::remove_file(left).await;
            }
            let already = if replaced.is_empty() {
                "none".to_string()
            } else {
                replaced.join(", ")
            };
            return Err(format!(
                "Failed to write file: {}: {e}; files already written: {already}",
                target.display()
            ));
        }
        replaced.push(target.display().to_string());
    }
    Ok(())
}

/// Stage `bytes` for `path` in a unique temp file in the target's directory,
/// returning `(target, temp)`. The target is `path` resolved through a
/// symlink, and the temp carries the target's current permissions.
async fn stage_file(path: &Path, bytes: &[u8]) -> std::io::Result<(PathBuf, PathBuf)> {
    let target = match tokio::fs::symlink_metadata(path).await {
        Ok(meta) if meta.file_type().is_symlink() => tokio::fs::canonicalize(path).await?,
        _ => path.to_path_buf(),
    };
    // A read-only file stays unwritable, as it was for the in-place write; a
    // rename would otherwise replace it on Unix (and fail halfway on Windows).
    if let Ok(meta) = tokio::fs::metadata(&target).await
        && meta.permissions().readonly()
    {
        return Err(std::io::Error::new(
            std::io::ErrorKind::PermissionDenied,
            "the file is read-only",
        ));
    }
    let dir = target.parent().unwrap_or_else(|| Path::new("."));
    let name = target
        .file_name()
        .map(|n| n.to_string_lossy().into_owned())
        .unwrap_or_default();
    let nanos = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|d| d.as_nanos())
        .unwrap_or(0);
    let temp = dir.join(format!(".{name}.{}.{nanos}.multiedit", std::process::id()));
    let result = async {
        let mut file = tokio::fs::OpenOptions::new()
            .write(true)
            .create_new(true)
            .open(&temp)
            .await?;
        tokio::io::AsyncWriteExt::write_all(&mut file, bytes).await?;
        file.sync_all().await?;
        if let Ok(meta) = tokio::fs::metadata(&target).await {
            tokio::fs::set_permissions(&temp, meta.permissions()).await?;
        }
        Ok::<(), std::io::Error>(())
    }
    .await;
    if let Err(e) = result {
        // INTENTIONAL: best-effort removal of a half-written temp
        let _ = tokio::fs::remove_file(&temp).await;
        return Err(e);
    }
    Ok((target, temp))
}

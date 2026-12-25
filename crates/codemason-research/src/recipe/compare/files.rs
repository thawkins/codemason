//! `COMPARISON-<date>.json`: a finished comparison on disk.
//!
//! It holds its own quotes and links, so a later run that rewrites
//! `sources/` changes nothing in it.
//!
//! Depends on [`crate::io`] for the item's folder and atomic writes.

use std::io::ErrorKind;
use std::path::{Path, PathBuf};

use serde::Deserialize;

use super::score::{COMPARISON_VERSION, Comparison};
use crate::io::{ResearchIo, ResearchIoError, is_iso_date_component};
use crate::manager::ResearchError;
use crate::recipe::model::RecipeError;
use crate::research_name::ResearchName;

/// Where the comparison of item `name` from the day `stamp` is.
///
/// # Arguments
/// * `root` - the `research/` folder.
/// * `name` - the item.
/// * `stamp` - the date as in the report's file name: `2026-12-22`.
#[must_use]
pub fn comparison_path(root: &Path, name: &ResearchName, stamp: &str) -> PathBuf {
    ResearchIo::item_dir(root, name).join(format!("COMPARISON-{stamp}.json"))
}

/// The part of the file that says which build can read the rest.
#[derive(Deserialize)]
struct Header {
    #[serde(default)]
    version: u64,
}

/// Read a comparison.
///
/// A file edited by hand is accepted as long as its plan is whole: parts that
/// are missing are empty, and a score that is no number from 0 to 10 is
/// brought into that range or counts as none.
///
/// # Errors
/// [`RecipeError::Comparison`], which names the file, when it cannot be read,
/// is not a comparison, or was written by a newer version.
pub fn load_comparison(path: &Path) -> Result<Comparison, RecipeError> {
    let unusable = |reason: String| RecipeError::Comparison {
        file: path.file_name().map_or_else(
            || path.display().to_string(),
            |f| f.to_string_lossy().into(),
        ),
        reason,
    };
    let text = std::fs::read_to_string(path).map_err(|e| unusable(e.to_string()))?;
    // The version first: a newer file need not have this build's fields.
    let header: Header = serde_json::from_str(&text).map_err(|e| unusable(e.to_string()))?;
    if header.version > u64::from(COMPARISON_VERSION) {
        return Err(unusable(format!(
            "it was written by a newer codemason (comparison version {}; this one reads up to \
             {COMPARISON_VERSION})",
            header.version
        )));
    }
    serde_json::from_str(&text).map_err(|e| unusable(e.to_string()))
}

/// The day of the newest comparison of item `name`, or `None` when it has none. It
/// blocks.
///
/// # Arguments
/// * `root` - the `research/` folder.
/// * `name` - the item.
///
/// # Errors
/// [`RecipeError::Io`] when the item's folder cannot be read.
pub fn newest_comparison_stamp(
    root: &Path,
    name: &ResearchName,
) -> Result<Option<String>, RecipeError> {
    let failed = |e: std::io::Error| ResearchError::from(ResearchIoError::Io(e));
    let entries = match std::fs::read_dir(ResearchIo::item_dir(root, name)) {
        Ok(entries) => entries,
        Err(e) if e.kind() == ErrorKind::NotFound => return Ok(None),
        Err(e) => return Err(failed(e).into()),
    };
    let mut newest: Option<String> = None;
    for entry in entries {
        let file = entry.map_err(failed)?.file_name();
        let stamp = file
            .to_str()
            .and_then(|file| file.strip_prefix("COMPARISON-")?.strip_suffix(".json"))
            .filter(|stamp| is_iso_date_component(stamp));
        newest = newest.max(stamp.map(str::to_string));
    }
    Ok(newest)
}

/// The newest comparison of item `name`, or `None` when it has none. It blocks.
///
/// # Arguments
/// * `root` - the `research/` folder.
/// * `name` - the item.
///
/// # Errors
/// [`RecipeError::Io`] when the item's folder cannot be read, and those of
/// [`load_comparison`]. An older one is never returned instead.
pub fn newest_comparison(
    root: &Path,
    name: &ResearchName,
) -> Result<Option<Comparison>, RecipeError> {
    newest_comparison_stamp(root, name)?
        .map(|stamp| load_comparison(&comparison_path(root, name, &stamp)))
        .transpose()
}

/// Save `comparison` at `path` in one step, replacing one of the same day.
pub(super) async fn save_comparison(
    path: &Path,
    comparison: &Comparison,
) -> Result<(), RecipeError> {
    let text = serde_json::to_string_pretty(comparison).map_err(|e| RecipeError::Comparison {
        file: path.display().to_string(),
        reason: e.to_string(),
    })?;
    ResearchIo::atomic_write(path, &text)
        .await
        .map_err(|e| ResearchError::from(e).into())
}

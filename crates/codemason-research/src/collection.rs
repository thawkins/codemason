//! Research collections (gap G6): named groups of research items that share
//! instructions, pinned sources and default run settings.
//!
//! A collection is `research/_collections/<name>.json`. The research list
//! skips `_`-prefixed directories, so the folder never shows as an item. An
//! item belongs to a collection through its `collection:` frontmatter field.
//!
//! When a run is created in a collection, [`apply_to_request`] merges the
//! collection into the run request:
//! - `instructions` are put in front of the run's brief;
//! - each pinned source that is a URL is fetched as a seed source
//!   (`--from-url`), and every other pinned source is read as a local file
//!   (`--from-file`);
//! - `defaults` fill depth, tier, mode and format where the run gave none.
//!
//! Dependencies: `serde`/`serde_json` (the file format). File I/O is
//! synchronous: a collection is one small file, and the GUI reads them
//! between frames.

use std::path::{Path, PathBuf};

use serde::{Deserialize, Serialize};

use crate::ResearchName;
use crate::recipe::ResearchKind;
use crate::run_request::ResearchRunRequest;

/// The folder under the research root that holds the collections.
pub const COLLECTIONS_DIR: &str = "_collections";

/// Run settings a collection gives runs that set none of their own.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct CollectionDefaults {
    /// `--depth`.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub depth: Option<String>,
    /// `--tier`.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub tier: Option<String>,
    /// `--mode`.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub mode: Option<String>,
    /// `--format`.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub format: Option<String>,
}

/// A research collection.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct Collection {
    /// URL-safe name; also the file name. Optional in JSON: the file name
    /// (or the HTTP route's path) supplies it.
    #[serde(default)]
    pub name: String,
    /// Put in front of the brief of every run created in the collection.
    #[serde(default)]
    pub instructions: String,
    /// URLs and local file paths every run in the collection starts from.
    #[serde(default)]
    pub pinned_sources: Vec<String>,
    /// Settings for runs that give none of their own.
    #[serde(default)]
    pub defaults: CollectionDefaults,
}

/// Why a collection could not be read or written.
#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
pub enum CollectionError {
    /// The name is not a valid research name.
    #[error("invalid collection name: {0}")]
    InvalidName(String),
    /// No collection has that name.
    #[error("no collection named '{0}'")]
    NotFound(String),
    /// The file could not be read or written.
    #[error("collection I/O failed: {0}")]
    Io(String),
    /// The file is not a valid collection.
    #[error("collection '{0}' could not be read: {1}")]
    Parse(String, String),
}

/// The file of collection `name`.
///
/// # Errors
///
/// [`CollectionError::InvalidName`] when `name` is not a valid research name.
pub fn collection_path(root: &Path, name: &str) -> Result<PathBuf, CollectionError> {
    let name = ResearchName::try_new(name)
        .map_err(|e| CollectionError::InvalidName(format!("{name}: {e}")))?;
    Ok(root.join(COLLECTIONS_DIR).join(format!("{name}.json")))
}

/// Write `collection`, replacing a collection of the same name. The file is
/// written to a temporary name and renamed into place.
///
/// # Arguments
///
/// * `root` - the research root.
/// * `collection` - the collection to write.
///
/// # Errors
///
/// An invalid name or a write failure.
pub fn save(root: &Path, collection: &Collection) -> Result<(), CollectionError> {
    let path = collection_path(root, &collection.name)?;
    let text =
        serde_json::to_string_pretty(collection).map_err(|e| CollectionError::Io(e.to_string()))?;
    let io = |e: std::io::Error| CollectionError::Io(e.to_string());
    if let Some(dir) = path.parent() {
        std::fs::create_dir_all(dir).map_err(io)?;
    }
    // A temporary name of this save's own: two saves of one collection at
    // once would otherwise write the same `.tmp`, and the second rename would
    // find no file.
    static SEQ: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(0);
    let seq = SEQ.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
    let tmp = path.with_extension(format!("json.{}.{seq}.tmp", std::process::id()));
    std::fs::write(&tmp, text).map_err(io)?;
    std::fs::rename(&tmp, &path).map_err(|e| {
        // INTENTIONAL: the rename error is the one reported; a leftover
        // temporary file is only clutter.
        let _ = std::fs::remove_file(&tmp);
        io(e)
    })
}

/// Read collection `name`. Synchronous, so a caller can decide before it
/// spawns (the app's create command); the file is small.
///
/// # Errors
///
/// An invalid name, a missing collection, or an unreadable file.
pub fn load(root: &Path, name: &str) -> Result<Collection, CollectionError> {
    let path = collection_path(root, name)?;
    let text = match std::fs::read_to_string(&path) {
        Ok(text) => text,
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => {
            return Err(CollectionError::NotFound(name.to_string()));
        }
        Err(e) => return Err(CollectionError::Io(e.to_string())),
    };
    let mut collection: Collection = serde_json::from_str(&text)
        .map_err(|e| CollectionError::Parse(name.to_string(), e.to_string()))?;
    collection.name = name.to_string();
    Ok(collection)
}

/// Every collection, by name. A file that cannot be read is skipped.
///
/// # Errors
///
/// The collections folder exists but cannot be listed.
pub fn list(root: &Path) -> Result<Vec<Collection>, CollectionError> {
    let dir = root.join(COLLECTIONS_DIR);
    let entries = match std::fs::read_dir(&dir) {
        Ok(entries) => entries,
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Ok(Vec::new()),
        Err(e) => return Err(CollectionError::Io(e.to_string())),
    };
    let mut out = Vec::new();
    for entry in entries {
        let path = entry
            .map_err(|e| CollectionError::Io(e.to_string()))?
            .path();
        if path.extension().and_then(|e| e.to_str()) != Some("json") {
            continue;
        }
        let Some(name) = path.file_stem().and_then(|s| s.to_str()) else {
            continue;
        };
        match load(root, name) {
            Ok(collection) => out.push(collection),
            Err(e) => tracing::warn!(error = %e, "research: skipping an unreadable collection"),
        }
    }
    out.sort_by(|a, b| a.name.cmp(&b.name));
    Ok(out)
}

/// Delete collection `name`. Its items keep their `collection:` field, so
/// recreating the collection gathers them again.
///
/// # Errors
///
/// An invalid name, a missing collection, or a failed delete.
pub fn delete(root: &Path, name: &str) -> Result<(), CollectionError> {
    let path = collection_path(root, name)?;
    match std::fs::remove_file(&path) {
        Ok(()) => Ok(()),
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => {
            Err(CollectionError::NotFound(name.to_string()))
        }
        Err(e) => Err(CollectionError::Io(e.to_string())),
    }
}

/// Whether a pinned source is a URL rather than a local path.
#[must_use]
pub fn is_url(source: &str) -> bool {
    let lower = source.trim().to_ascii_lowercase();
    lower.starts_with("http://") || lower.starts_with("https://")
}

/// Merge `collection` into a run request (see the module docs).
///
/// # Arguments
///
/// * `collection` - the run's collection.
/// * `req` - the request; its explicit settings win over the defaults. Its
///   `recipe` must already be set: a comparison or tracker takes only the depth.
pub fn apply_to_request(collection: &Collection, req: &mut ResearchRunRequest) {
    req.collection = Some(collection.name.clone());
    match req.recipe.kind {
        ResearchKind::Report => {}
        ResearchKind::Compare | ResearchKind::Track => {
            apply_search_settings(collection, req);
            return;
        }
    }
    let instructions = collection.instructions.trim();
    if !instructions.is_empty() {
        req.brief = Some(match req.brief.as_deref().map(str::trim) {
            Some(brief) if !brief.is_empty() => format!("{instructions}\n\n{brief}"),
            _ => instructions.to_string(),
        });
    }
    for source in collection.pinned_sources.iter().map(|s| s.trim()) {
        if source.is_empty() {
            continue;
        }
        let list = if is_url(source) {
            &mut req.from_urls
        } else {
            &mut req.from_files
        };
        if !list.iter().any(|s| s == source) {
            list.push(source.to_string());
        }
    }
    let defaults = &collection.defaults;
    for (slot, default) in [
        (&mut req.depth, &defaults.depth),
        (&mut req.tier, &defaults.tier),
        (&mut req.mode, &defaults.mode),
        (&mut req.output_format, &defaults.format),
    ] {
        if slot.is_none() {
            slot.clone_from(default);
        }
    }
}

/// The part of `collection` a comparison or tracker takes: the depth. What
/// only a report takes is noted in the request, not applied.
fn apply_search_settings(collection: &Collection, req: &mut ResearchRunRequest) {
    let defaults = &collection.defaults;
    if req.depth.is_none() {
        req.depth.clone_from(&defaults.depth);
    }
    let pinned = || {
        collection
            .pinned_sources
            .iter()
            .map(|s| s.trim())
            .filter(|s| !s.is_empty())
    };
    req.ignored_settings = [
        ("--brief", !collection.instructions.trim().is_empty()),
        ("--from-url", pinned().any(is_url)),
        ("--from-file", pinned().any(|s| !is_url(s))),
        ("--tier", defaults.tier.is_some()),
        ("--mode", defaults.mode.is_some()),
        ("--format", defaults.format.is_some()),
    ]
    .into_iter()
    .filter(|(_, present)| *present)
    .map(|(flag, _)| flag.to_string())
    .collect();
}

/// Point a replayed run (an update) at the item's *current* collection.
///
/// A recorded invocation keeps the `--collection` it was created with, but
/// membership lives in the item's frontmatter and a move changes it. Every
/// replay front-end (app, CLI, HTTP, scheduled update) calls this after
/// rebuilding the request, so an item moved elsewhere (or out of any
/// collection) is not moved back, and the run gets the instructions, pinned
/// sources and defaults of the collection it is in now. A collection that no
/// longer exists keeps the membership and adds nothing.
///
/// # Arguments
///
/// * `root` - the research root.
/// * `current` - the item's collection, from its frontmatter.
/// * `req` - the rebuilt request.
pub fn apply_current(root: &Path, current: Option<&str>, req: &mut ResearchRunRequest) {
    req.collection = current.map(str::to_string);
    let Some(name) = current else {
        return;
    };
    match load(root, name) {
        Ok(collection) => apply_to_request(&collection, req),
        Err(e) => tracing::warn!(
            collection = name,
            error = %e,
            "replay: the item's collection cannot be read; replaying without it"
        ),
    }
}

//! A process-wide claim on one research item, so two writers of the same item
//! (an interactive run, a scheduled update, a Run now, a move or a delete)
//! never run at once.
//!
//! The app's per-session `research_live_runs` set cannot do this alone: a
//! scheduled update runs from the cron scheduler, which has no `App`, and the
//! set is keyed by item name only. Claims here are keyed by the item's
//! directory under the project root, so two projects' items of the same name
//! do not exclude each other. A claim is released when its [`ItemRunClaim`]
//! drops.

use std::collections::HashSet;
use std::path::{Path, PathBuf};
use std::sync::{Mutex, OnceLock};

/// The claimed item directories.
fn claims() -> &'static Mutex<HashSet<PathBuf>> {
    static CLAIMS: OnceLock<Mutex<HashSet<PathBuf>>> = OnceLock::new();
    CLAIMS.get_or_init(Mutex::default)
}

/// The key for item `name` under `research_root`: the root made absolute when
/// it exists, so a relative and an absolute spelling of one project agree.
fn key(research_root: &Path, name: &str) -> PathBuf {
    absolute(research_root).join(name)
}

/// `research_root`, made absolute when its project exists.
fn absolute(research_root: &Path) -> PathBuf {
    research_root
        .parent()
        .and_then(|project| std::fs::canonicalize(project).ok())
        .map_or_else(
            || research_root.to_path_buf(),
            |project| project.join(research_root.file_name().unwrap_or_default()),
        )
}

/// Holds one research item; dropping it releases the item.
#[derive(Debug)]
pub struct ItemRunClaim {
    key: PathBuf,
}

impl ItemRunClaim {
    /// Claim item `name` under `research_root`.
    ///
    /// # Arguments
    /// * `research_root` - the project's `research/` directory.
    /// * `name` - the item name.
    ///
    /// # Returns
    /// The claim, or `None` when something else holds the item.
    #[must_use]
    pub fn try_claim(research_root: &Path, name: &str) -> Option<Self> {
        let key = key(research_root, name);
        let mut held = claims()
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        // `then`, not `then_some`: a claim built when the insert failed would
        // drop here, release the other holder's key, and take this lock again.
        held.insert(key.clone()).then(|| Self { key })
    }
}

impl Drop for ItemRunClaim {
    fn drop(&mut self) {
        claims()
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .remove(&self.key);
    }
}

/// The items under `research_root` that something in this process holds.
///
/// # Arguments
/// * `research_root` - the project's `research/` directory.
///
/// # Returns
/// Their names, in no order. The disk is only looked at while something is held.
#[must_use]
pub fn claimed_items(research_root: &Path) -> Vec<String> {
    let held = || {
        claims()
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
    };
    if held().is_empty() {
        return Vec::new();
    }
    // Without the lock: a slow disk must not hold up a run that starts or ends.
    let root = absolute(research_root);
    held()
        .iter()
        .filter(|item| item.parent() == Some(&root))
        .filter_map(|item| Some(item.file_name()?.to_str()?.to_string()))
        .collect()
}

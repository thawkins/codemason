//! Runtime bash allowlist / denylist management.
//!
//! At startup the lists are populated from the merged global (`~/.config/codemason/codemason.json`)
//! and project (`./.codemason/codemason.json`) config files.  The `/bash add|remove` slash commands then
//! mutate the in-memory lists and persist changes back to whichever config file the user
//! targets (project by default, global with the `--global` flag).
//!
//! # Interaction with validation in `tool::bash`
//!
//! - **allowlist** entries are command prefixes.  A command whose first word matches an
//!   allowlist entry is exempt from the built-in banned-command check, allowing e.g. `curl`
//!   to be re-enabled without entering YOLO mode.
//! - **denylist** entries are substring patterns.  If any entry is found anywhere in the
//!   command string the command is rejected unconditionally.

use std::sync::{OnceLock, RwLock};

use anyhow::Result;

// -- Global state -------------------------------------------------------------

/// In-memory snapshot of the merged bash allowlist and denylist.
#[derive(Debug, Clone, Default)]
pub struct BashLists {
    /// Command prefixes exempted from the banned-command check.
    pub allowlist: Vec<String>,
    /// Substring patterns that unconditionally reject a command.
    pub denylist: Vec<String>,
}

impl BashLists {
    /// The lists of `config`.
    #[must_use]
    pub fn of(config: &crate::Config) -> Self {
        Self {
            allowlist: config.bash.allowlist.clone(),
            denylist: config.bash.denylist.clone(),
        }
    }

    /// Whether the first token of `command` is an allowlist entry.
    #[must_use]
    pub fn allows(&self, command: &str) -> bool {
        let first_token = command.split_whitespace().next().unwrap_or("");
        self.allowlist
            .iter()
            .any(|entry| first_token == entry.as_str())
    }

    /// The first denylist pattern that appears in `command`, if any.
    #[must_use]
    pub fn denied_by(&self, command: &str) -> Option<String> {
        self.denylist
            .iter()
            .find(|p| command.contains(p.as_str()))
            .cloned()
    }
}

static BASH_LISTS: OnceLock<RwLock<BashLists>> = OnceLock::new();

fn global() -> &'static RwLock<BashLists> {
    BASH_LISTS.get_or_init(|| RwLock::new(BashLists::default()))
}

// -- Initialisation ------------------------------------------------------------

/// Load the bash lists from the merged global + project config.
///
/// For a reload (e.g. `/reload`): it replaces the in-memory state. At startup
/// [`crate::sync_runtime_flags`] sets the lists.
pub fn load_from_config() {
    match crate::config::Config::reload_for(std::path::Path::new(".")) {
        Ok(cfg) => sync_from_config(&cfg),
        Err(e) => {
            tracing::warn!("bash_lists: failed to load config: {e}");
            replace(BashLists::default());
        }
    }
}

/// Take the bash lists from an already loaded config.
///
/// # Arguments
/// * `config` - the config whose `bash` lists replace the in-memory state.
pub fn sync_from_config(config: &crate::Config) {
    replace(BashLists::of(config));
}

/// Replace the in-memory lists.
fn replace(lists: BashLists) {
    // Poison recovery: a stale snapshot is better than silently dropping the
    // user's allow/deny list update.
    let mut guard = global()
        .write()
        .unwrap_or_else(std::sync::PoisonError::into_inner);
    *guard = lists;
}

// -- Read accessors ------------------------------------------------------------

/// Returns a snapshot of the current allowlist.
#[must_use]
pub fn get_allowlist() -> Vec<String> {
    match global().read() {
        Ok(g) => g.allowlist.clone(),
        Err(_) => {
            tracing::warn!("bash_lists: allowlist lock poisoned; returning empty list");
            Vec::new()
        }
    }
}

/// Returns a snapshot of the current denylist.
#[must_use]
pub fn get_denylist() -> Vec<String> {
    match global().read() {
        Ok(g) => g.denylist.clone(),
        Err(_) => {
            tracing::warn!("bash_lists: denylist lock poisoned; returning empty list");
            Vec::new()
        }
    }
}

/// Returns `true` if the command's first token matches any user-defined allowlist entry.
#[must_use]
pub fn is_allowlisted(command: &str) -> bool {
    match global().read() {
        Ok(g) => g.allows(command),
        Err(_) => {
            tracing::warn!("bash_lists: allowlist lock poisoned in is_allowlisted");
            false
        }
    }
}

/// Returns the first user-defined denylist pattern that appears in `command`, if any.
#[must_use]
pub fn matches_denylist(command: &str) -> Option<String> {
    match global().read() {
        Ok(g) => g.denied_by(command),
        Err(_) => {
            tracing::warn!("bash_lists: denylist lock poisoned in matches_denylist");
            None
        }
    }
}

// -- Mutation helpers ----------------------------------------------------------

/// The config scope targeted by a mutation (shared with `dir_lists`, T-306).
pub use crate::list_config::Scope;

/// Add `entry` to the allowlist.  Persists to the chosen config file.
pub fn add_allowlist(entry: &str, scope: Scope) -> Result<()> {
    {
        let mut g = global()
            .write()
            .map_err(|_| anyhow::anyhow!("lock poisoned"))?;
        if !g.allowlist.iter().any(|e| e == entry) {
            g.allowlist.push(entry.to_string());
        }
    }
    crate::list_config::patch_config(scope, "bash", &["allowlist", "denylist"], |bash| {
        if let Some(arr) = bash["allowlist"].as_array_mut() {
            let val = serde_json::Value::String(entry.to_string());
            if !arr.contains(&val) {
                arr.push(val);
            }
        }
    })
}

/// Remove `entry` from the allowlist.  Persists to the chosen config file.
pub fn remove_allowlist(entry: &str, scope: Scope) -> Result<bool> {
    let removed = {
        let mut g = global()
            .write()
            .map_err(|_| anyhow::anyhow!("lock poisoned"))?;
        let before = g.allowlist.len();
        g.allowlist.retain(|e| e != entry);
        g.allowlist.len() < before
    };
    crate::list_config::patch_config(scope, "bash", &["allowlist", "denylist"], |bash| {
        if let Some(arr) = bash["allowlist"].as_array_mut() {
            arr.retain(|v| v.as_str() != Some(entry));
        }
    })?;
    Ok(removed)
}

/// Add `pattern` to the denylist.  Persists to the chosen config file.
pub fn add_denylist(pattern: &str, scope: Scope) -> Result<()> {
    {
        let mut g = global()
            .write()
            .map_err(|_| anyhow::anyhow!("lock poisoned"))?;
        if !g.denylist.iter().any(|e| e == pattern) {
            g.denylist.push(pattern.to_string());
        }
    }
    crate::list_config::patch_config(scope, "bash", &["allowlist", "denylist"], |bash| {
        if let Some(arr) = bash["denylist"].as_array_mut() {
            let val = serde_json::Value::String(pattern.to_string());
            if !arr.contains(&val) {
                arr.push(val);
            }
        }
    })
}

/// Remove `pattern` from the denylist.  Persists to the chosen config file.
pub fn remove_denylist(pattern: &str, scope: Scope) -> Result<bool> {
    let removed = {
        let mut g = global()
            .write()
            .map_err(|_| anyhow::anyhow!("lock poisoned"))?;
        let before = g.denylist.len();
        g.denylist.retain(|e| e != pattern);
        g.denylist.len() < before
    };
    crate::list_config::patch_config(scope, "bash", &["allowlist", "denylist"], |bash| {
        if let Some(arr) = bash["denylist"].as_array_mut() {
            arr.retain(|v| v.as_str() != Some(pattern));
        }
    })?;
    Ok(removed)
}

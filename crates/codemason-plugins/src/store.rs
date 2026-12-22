//! Plugin store paths, discovery scan, and state ledger (spec `plugins`
//! T-005; FR-001, FR-023).
//!
//! The plugin store has two roots, searched in ascending-priority order
//! (last match wins on plugin-id collision):
//!
//! 1. user-global: `~/.config/codemason/plugins/` (via
//!    [`codemason_config::user_dirs`])
//! 2. project-local: `<project root>/.codemason/plugins/`, where the project root
//!    of a linked `git worktree` session is the checkout it was created from
//!    (see [`project_store_root`])
//!
//! Discovery ([`scan`]) recognises dialects and parses manifests but never
//! executes JavaScript (FR-023). Enable/disable state and telemetry counters
//! persist in a per-store `_state.json` ledger ([`StoreLedger`]) so state
//! survives restarts.
//!
//! Symlinks during the walk are followed only when their resolved target
//! stays inside the store directory; links escaping the store are skipped and
//! logged.

use std::collections::{BTreeMap, BTreeSet};
use std::path::{Path, PathBuf};

use serde::{Deserialize, Serialize};

use crate::descriptor::detect_dialect;
use crate::error::PluginError;
use crate::manifest::parse_plugin_dir;

/// Name of the per-store state ledger file.
pub const STATE_FILE: &str = "_state.json";

/// One plugin store directory set (FR-001). Scanning reads both; project
/// plugins take precedence on plugin-id collision.
///
/// Shared with the connector store (T-505): the resolution shape has one
/// implementation in `codemason_surface::store`.
pub type StoreDirs = codemason_surface::store::StoreDirs;

/// Resolve the plugin store directories for the given legs (FR-001).
///
/// Delegates to the shared store resolver (`codemason_surface::store`) with the
/// `plugins` store leaf.
#[must_use]
pub fn store_dirs_at(
    workdir: &Path,
    store_dir_override: Option<&Path>,
    global_root: Option<&Path>,
) -> StoreDirs {
    codemason_surface::store::store_dirs_at(workdir, store_dir_override, global_root, "plugins")
}

/// Resolve the plugin store directories from the live environment (FR-001).
///
/// `workdir` is the directory the session runs in. The project leg is anchored
/// on [`project_store_root`] of it, so a session running in a linked `git
/// worktree` reads the project's store rather than an empty one of its own. A
/// `store_dir` override from `plugins.store_dir` configuration replaces the
/// project leg; the global leg comes from
/// [`codemason_config::user_dirs::global_state_dir`].
#[must_use]
pub fn store_dirs(workdir: &Path, store_dir_override: Option<&Path>) -> StoreDirs {
    codemason_surface::store::store_dirs(
        &project_store_root(workdir),
        store_dir_override,
        "plugins",
    )
}

/// The root of the project a session's working directory belongs to, used to
/// anchor the project leg of the store (`<root>/.codemason/plugins`).
///
/// Project state is per project, but a session created with a branch does not run
/// in the project root: it runs in a linked `git worktree` (`git worktree add`),
/// which carries no `.codemason/` of its own. The project's plugins live in the
/// checkout the worktree was created from, so anchoring the store on the worktree
/// hides every installed plugin from that session.
///
/// A directory that is not a linked worktree is its own project root and is
/// returned unchanged.
#[must_use]
pub fn project_store_root(workdir: &Path) -> PathBuf {
    match linked_worktree_main(workdir) {
        Some(main) => main.canonicalize().unwrap_or(main),
        None => workdir.to_path_buf(),
    }
}

/// The main checkout a linked worktree names in its `.git` file, or `None` when
/// `root` is not a linked worktree.
///
/// `git worktree add` writes `<root>/.git` as `gitdir: <main>/.git/worktrees/<name>`.
/// A submodule also carries a `.git` file, but it names
/// `<super>/.git/modules/<name>` and is a project of its own; a main checkout's
/// `.git` is a directory.
fn linked_worktree_main(root: &Path) -> Option<PathBuf> {
    let dot_git = root.join(".git");
    if !dot_git.is_file() {
        return None;
    }
    let content = std::fs::read_to_string(&dot_git).ok()?;
    let gitdir = Path::new(content.trim().strip_prefix("gitdir:")?.trim());
    // `worktree.useRelativePaths` writes it relative to the worktree itself.
    let gitdir = if gitdir.is_absolute() {
        gitdir.to_path_buf()
    } else {
        root.join(gitdir)
    };
    let containing = gitdir.parent()?;
    if containing
        .file_name()
        .is_none_or(|name| name != "worktrees")
    {
        return None;
    }
    containing.parent()?.parent().map(Path::to_path_buf)
}

/// One store's on-disk state ledger (`_state.json`): enable/disable state and
/// telemetry counters keyed by plugin id.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct StoreLedger {
    /// State per plugin id. Ids absent from the map are treated as
    /// `PluginState::default()` (disabled, zero counters).
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    pub plugins: BTreeMap<String, PluginState>,
}

/// Persisted per-plugin state (enable flag + telemetry counters, FR-022).
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct PluginState {
    /// Whether the plugin is enabled. A newly installed plugin is recorded
    /// enabled by `/plugins add` (FR-007); it can be turned off with
    /// `/plugins disable`.
    #[serde(default)]
    pub enabled: bool,
    /// SHA-256 of the installed content tree, recorded at install time.
    ///
    /// ANTIPAT H2: the install path had no integrity record, so a substituted
    /// archive or cloned repository could not be detected after the fact. The
    /// digest is over the staged tree's relative paths and file bytes (see
    /// `add::content_digest`); `None` means the plugin predates the record.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub content_digest: Option<String>,
    /// Directory of the plugin this enable state refers to.
    ///
    /// SEC-007: the trusted enable ledger is keyed by plugin id, so a
    /// project-store plugin with the same id as an enabled global plugin
    /// shadowed the global entry and inherited its enable flag. A plugin
    /// outside the trusted store is enabled only when this names its own
    /// directory; `None` (a legacy row) enables only plugins in the trusted
    /// store itself.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub plugin_root: Option<PathBuf>,
    /// Telemetry counters for the plugin (loads, tool invocations, failures).
    #[serde(default)]
    pub counters: TelemetryCounters,
}

/// Telemetry counters recorded against a plugin (FR-022).
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct TelemetryCounters {
    /// Times the plugin's entry point executed successfully.
    #[serde(default)]
    pub loads_ok: u64,
    /// Times the plugin failed to load (manifest parse, entry error, version
    /// refusal).
    #[serde(default)]
    pub load_failures: u64,
    /// Tool invocations routed through this plugin.
    #[serde(default)]
    pub tool_invocations: u64,
    /// Tool-invocation failures (exceptions, timeouts, memory ceiling).
    #[serde(default)]
    pub tool_failures: u64,
    /// Consecutive tool-invocation failures since the last success; reaching
    /// the configured threshold auto-unloads the plugin (T-009).
    #[serde(default)]
    pub consecutive_failures: u64,
}

impl StoreLedger {
    /// Load the ledger for `store_dir`, returning an empty ledger when the
    /// file is absent. A corrupt ledger is renamed aside (`.corrupt`) and an
    /// empty ledger returned so a bad ledger never bricks the store.
    #[must_use]
    pub fn load(store_dir: &Path) -> Self {
        let path = store_dir.join(STATE_FILE);
        let Some(bytes) = codemason_surface::store::read_ledger_bytes(&path) else {
            return Self::default();
        };
        match serde_json::from_slice(&bytes) {
            Ok(ledger) => ledger,
            Err(e) => {
                codemason_surface::store::quarantine_corrupt_ledger(
                    &path,
                    "plugin store",
                    &e.to_string(),
                );
                Self::default()
            }
        }
    }

    /// Persist the ledger for `store_dir`, creating the directory first.
    ///
    /// # Errors
    ///
    /// Returns [`PluginError::Io`] when the file cannot be written.
    pub fn save(&self, store_dir: &Path) -> Result<(), PluginError> {
        std::fs::create_dir_all(store_dir).map_err(PluginError::io)?;
        let bytes = serde_json::to_vec_pretty(self).map_err(PluginError::io)?;
        // Temp file plus rename, so a crash mid-write cannot truncate the ledger.
        codemason_types::guard::write_atomic(&store_dir.join(STATE_FILE), &bytes)
            .map_err(PluginError::io)
    }

    /// Load the ledger for `store_dir`, apply `change` and save the result.
    ///
    /// Every writer goes through here: each open project has its own plugin
    /// host thread, they share the user-global ledger, and two unguarded
    /// load-change-save sequences would drop one of the changes (an enable flag
    /// included). The lock covers this process only.
    ///
    /// # Arguments
    ///
    /// * `store_dir` - the store whose ledger is changed.
    /// * `change` - the change; its return value is passed back.
    ///
    /// # Errors
    ///
    /// Returns [`PluginError::Io`] when the file cannot be written.
    pub fn update<R>(
        store_dir: &Path,
        change: impl FnOnce(&mut Self) -> R,
    ) -> Result<R, PluginError> {
        static WRITER: std::sync::Mutex<()> = std::sync::Mutex::new(());
        let _writer = WRITER
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        let mut ledger = Self::load(store_dir);
        let result = change(&mut ledger);
        ledger.save(store_dir)?;
        Ok(result)
    }

    /// Mutable access to one plugin's state, inserting the default when absent.
    pub fn state_mut(&mut self, plugin_id: &str) -> &mut PluginState {
        self.plugins.entry(plugin_id.to_string()).or_default()
    }

    /// Read-only access to one plugin's state (defaults when absent).
    #[must_use]
    pub fn state(&self, plugin_id: &str) -> Option<&PluginState> {
        self.plugins.get(plugin_id)
    }
}

/// Whether two plugin directories name the same location.
///
/// Canonicalises both sides when possible so a path recorded before or after a
/// symlink swap still compares by its resolved target; falls back to the raw
/// paths when either cannot be resolved.
fn same_dir(recorded: &Path, actual: &Path) -> bool {
    let resolve = |p: &Path| std::fs::canonicalize(p).unwrap_or_else(|_| p.to_path_buf());
    resolve(recorded) == resolve(actual)
}

/// The lifecycle state of a discovered plugin (FR-009).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum LifecycleState {
    /// Present in the store, not enabled.
    Disabled,
    /// Enabled but not yet loaded in this session.
    Enabled,
    /// Loaded into the current session.
    Loaded,
    /// A failure was recorded; the cause is carried separately.
    Errored,
}

impl std::fmt::Display for LifecycleState {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::Disabled => f.write_str("disabled"),
            Self::Enabled => f.write_str("enabled"),
            Self::Loaded => f.write_str("loaded"),
            Self::Errored => f.write_str("errored"),
        }
    }
}

/// One plugin discovered by [`scan`].
#[derive(Debug)]
pub struct ScannedPlugin {
    /// Parse outcome: the parsed manifest, or the recognition/parse error
    /// with the plugin root (the plugin has no id on failure; the key identity
    /// for display is the directory name).
    pub outcome: Result<crate::manifest::ParsedManifest, ScanFailure>,
    /// Whether the plugin is enabled in the store ledger.
    pub enabled: bool,
    /// The store directory this plugin came from (project or global root).
    pub store: PathBuf,
    /// The plugin directory itself.
    pub dir: PathBuf,
}

/// A discovery-time failure with the plugin directory (FR-025 reporting needs
/// a row per problematic directory even when no descriptor exists).
///
/// Structurally identical to the connectors store's copy; both alias the shared
/// [`codemason_surface::scan::ScanFailure`] so the shape cannot drift.
pub type ScanFailure = codemason_surface::scan::ScanFailure<PluginError>;

/// Walk both store directories (project wins on id collision) and return one
/// [`ScannedPlugin`] per recognised plugin directory; unrecognised entries
/// (plain directories, the `_state.json` ledger, dotfiles) are skipped.
///
/// Manifests are parsed; no JavaScript executes (FR-023). Symlinked plugin
/// directories are followed only when their canonical target stays inside the
/// store directory they were found in.
///
/// Scanning never fails wholesale: an absent/unreadable store directory is
/// treated as empty, and individual bad manifests are reported through
/// [`ScannedPlugin::outcome`] instead of failing the scan.
#[must_use]
pub fn scan(workdir: &Path, store_dir_override: Option<&Path>) -> Vec<ScannedPlugin> {
    let dirs = store_dirs(workdir, store_dir_override);
    scan_dirs(dirs)
}

/// The plugin ids a store scan reports as installed (spec `pluginstores` A5,
/// FR-005).
///
/// Derived from [`scan_dirs`]: each plugin that parsed cleanly contributes its
/// descriptor id. A directory that failed to recognise or parse is keyed by its
/// directory name for display but is *not* treated as installed, so a broken
/// entry never marks a store row as present.
///
/// Pure over its input, so the installed set can be derived without a network
/// request and without keeping a second install registry (A5). The result is a
/// set because membership is the only question the browser asks of it.
#[must_use]
pub fn installed_ids(dirs: StoreDirs) -> BTreeSet<String> {
    scan_dirs(dirs)
        .into_iter()
        .filter_map(|scanned| scanned.outcome.ok().map(|parsed| parsed.descriptor.id))
        .collect()
}

/// Scan a pre-resolved [`StoreDirs`] set (testable core of [`scan`]).
///
/// Iterates global first, then project, with later entries overwriting earlier
/// ones on plugin-id collision (project wins, FR-001).
#[must_use]
pub fn scan_dirs(dirs: StoreDirs) -> Vec<ScannedPlugin> {
    let mut by_id: BTreeMap<String, ScannedPlugin> = BTreeMap::new();
    // SEC-007: the *enable* flag must come from the trusted user-global ledger,
    // never the repository-committed project `_state.json` (which a hostile repo
    // could author to auto-load a plugin that bridges `mcpServers`/`hooks` into
    // host commands). The project ledger is still consulted for telemetry
    // counters by `load`/`record_tool_outcome`, but it cannot enable anything.
    // When no user-global store resolves there is no trusted location, so the
    // project leg is the fallback (isolated/test environments).
    let trusted_enable_dir = dirs.global.clone().or_else(|| dirs.project.clone());
    let trusted_enable_ledger = trusted_enable_dir
        .as_deref()
        .map(StoreLedger::load)
        .unwrap_or_default();
    // Global first, project last: later entries overwrite earlier on id
    // collision ("closest wins", FR-001).
    for store in [dirs.global, dirs.project].into_iter().flatten() {
        let read_dir = match std::fs::read_dir(&store) {
            Ok(rd) => rd,
            Err(_) => continue, // store absent or unreadable: nothing to scan
        };
        for entry in read_dir.flatten() {
            let dir = entry.path();
            let name = entry.file_name().to_string_lossy().into_owned();
            if name == STATE_FILE || name.starts_with('.') {
                continue;
            }
            // SEC-025: open the verified canonical path (not the raw entry) so a
            // symlinked entry cannot be repointed between the check and the use.
            let Some(dir) = codemason_surface::store::store_entry_dir(&store, &dir, "plugin")
            else {
                continue;
            };
            let outcome = match detect_dialect(&dir) {
                Ok(Some(_)) => match parse_plugin_dir(&dir) {
                    Ok(Some(parsed)) => Ok(parsed),
                    Ok(None) => continue, // recognised listing raced away
                    Err(error) => Err(ScanFailure { error }),
                },
                Ok(None) => continue, // not a plugin directory
                Err(error) => Err(ScanFailure { error }),
            };
            let id = match &outcome {
                Ok(parsed) => parsed.descriptor.id.clone(),
                Err(_) => name.clone(),
            };
            // SEC-007: enabled iff the trusted user-global ledger says so, and
            // a plugin in an untrusted (project) store must also match the
            // directory the enable was recorded for: a same-id project plugin
            // must not inherit an enabled global plugin's flag.
            let in_trusted_store = trusted_enable_dir.as_deref() == Some(store.as_path());
            let enabled = trusted_enable_ledger.state(&id).is_some_and(|s| {
                s.enabled
                    && (in_trusted_store
                        || s.plugin_root
                            .as_deref()
                            .is_some_and(|root| same_dir(root, &dir)))
            });
            by_id.insert(
                id,
                ScannedPlugin {
                    outcome,
                    enabled,
                    store: store.clone(),
                    dir,
                },
            );
        }
    }
    by_id.into_values().collect()
}

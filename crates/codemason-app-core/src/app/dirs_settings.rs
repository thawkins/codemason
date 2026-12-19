//! Root-directory settings: the read model behind `Config > Setup > Dirs` and
//! the write that makes a trusted folder a permitted root at once.
//!
//! `dirs.allowed_roots` in the user-global `codemason.json` lists the
//! directories besides the launch directory that projects and sessions may be
//! opened in. [`App::dirs_settings`] reports the roots the runtime is enforcing
//! now (the same list `/dirs show` prints), and [`App::add_allowed_root`] adds
//! one to that file and applies it without a reload - the same effect as
//! `/dirs add roots <path> --global` followed by `/reload config`:
//!
//! 1. the path is appended to `dirs.allowed_roots` in the user-global config
//!    ([`config_file`], which is the `--config` file when one was given),
//!    preserving every other key;
//! 2. the config load cache and the runtime directory lists are reloaded, so
//!    `/dirs show` reports the new root;
//! 3. the session processor's cached config is dropped, so the next folder
//!    check (`allowed_session_path`) and the next turn's tool contexts accept
//!    the new root immediately.
//!
//! The destination is never the project-local `.codemason/codemason.json`: a
//! root trusted here is the user's decision, not the repository's.
//!
//! Dependencies: `codemason-config` (the config file and directory lists),
//! `codemason-agent` (the runtime directory lists) and `serde_json` (the
//! raw-JSON write).

use serde_json::Value;

use crate::app::state::App;

use super::websearch_settings::config_file;

/// The permitted roots the `Config > Setup > Dirs` dialog lists.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct DirsSettings {
    /// Every configured `dirs.allowed_roots` entry the runtime enforces now.
    pub allowed_roots: Vec<String>,
}

/// What the `Dirs` dialog's **Test** button reports for one folder: whether it
/// exists, is a directory, and is not caught by the enforced denylist.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct RootTest {
    /// The folder path, `~` expanded.
    pub path: String,
    /// Whether the folder exists.
    pub exists: bool,
    /// Whether the folder is a directory.
    pub is_dir: bool,
    /// The first denylist pattern (built-in or user) that would block the folder
    /// or a file directly inside it.
    pub blocked_by: Option<String>,
}

impl RootTest {
    /// Whether the folder would be accepted.
    #[must_use]
    pub fn is_ok(&self) -> bool {
        self.exists && self.is_dir && self.blocked_by.is_none()
    }

    /// One line saying what the test found.
    #[must_use]
    pub fn summary(&self) -> String {
        if !self.exists {
            return format!("`{}` does not exist.", self.path);
        }
        if !self.is_dir {
            return format!("`{}` is not a directory.", self.path);
        }
        if let Some(pattern) = &self.blocked_by {
            return format!(
                "Blocked by the denylist pattern `{pattern}`: files in this folder would be refused."
            );
        }
        "OK: this folder is not blocked by the denylist.".to_string()
    }
}

/// Expand a leading `~/` to the home directory, as the permission checks do.
fn expand_home(path: &str) -> String {
    if let Some(rest) = path.strip_prefix("~/")
        && let Some(home) = std::env::var_os("HOME")
    {
        return std::path::Path::new(&home)
            .join(rest)
            .to_string_lossy()
            .into_owned();
    }
    path.to_string()
}

impl App {
    /// Test `path` against the folder checks the `Dirs` dialog's **Test** button
    /// reports: does it exist, is it a directory, and does no enforced denylist
    /// pattern (built-in or user) block it or a file inside it?
    ///
    /// # Arguments
    ///
    /// * `path` - the folder to check; `~` is expanded.
    #[must_use]
    pub fn test_allowed_root(&self, path: &str) -> RootTest {
        let expanded = expand_home(path.trim());
        let meta = std::fs::metadata(&expanded);
        let exists = meta.is_ok();
        let is_dir = meta.is_ok_and(|m| m.is_dir());
        RootTest {
            blocked_by: codemason_agent::dir_lists::denied_pattern_for(&expanded),
            path: expanded,
            exists,
            is_dir,
        }
    }

    /// Remove `path` from the user-global `dirs.allowed_roots` and apply the
    /// change at once: the config load cache and the runtime directory lists
    /// are reloaded and the session processor's cached config is invalidated.
    ///
    /// Returns `true` when the user config held the root, `false` when it did
    /// not (it may then still be supplied by a project config).
    ///
    /// # Errors
    ///
    /// Returns a message when there is no user config file or the update fails.
    pub fn remove_allowed_root(&mut self, path: &str) -> Result<bool, String> {
        let path = path.trim();
        let target = config_file()
            .ok_or_else(|| "no user config file to remove the root from".to_string())?;
        let mut removed = false;
        if target.exists() {
            crate::app::state::atomic_config_update(&target, |json| {
                let Some(roots) = json
                    .get_mut("dirs")
                    .and_then(|d| d.get_mut("allowed_roots"))
                    .and_then(Value::as_array_mut)
                else {
                    return Ok(());
                };
                let before = roots.len();
                roots.retain(|v| v.as_str() != Some(path));
                removed = roots.len() < before;
                Ok(())
            })?;
        }
        codemason_config::Config::invalidate_load_cache();
        codemason_agent::dir_lists::load_from_config();
        self.session_processor.invalidate_config_cache();
        Ok(removed)
    }

    /// The permitted roots the `Config > Setup > Dirs` dialog lists: every
    /// `dirs.allowed_roots` entry the runtime enforces now, as `/dirs show`
    /// reports them.
    #[must_use]
    pub fn dirs_settings(&self) -> DirsSettings {
        DirsSettings {
            allowed_roots: codemason_agent::dir_lists::get_allowed_roots(),
        }
    }

    /// Add `path` to the user-global `dirs.allowed_roots` and make it available
    /// at once, as `/dirs add roots <path> --global` followed by `/reload` does.
    ///
    /// A folder picked in the `Dirs` dialog or trusted while opening a project
    /// reaches the same function, so the two cannot drift.
    ///
    /// # Arguments
    ///
    /// * `path` - the directory to permit; `~` is expanded when the path is
    ///   checked, so it is stored exactly as given.
    ///
    /// # Errors
    ///
    /// Returns a message when the path is empty, when there is no user-global
    /// config file to write, or when the file cannot be updated.
    pub fn add_allowed_root(&mut self, path: &str) -> Result<(), String> {
        let path = path.trim();
        if path.is_empty() {
            return Err("a root needs a directory path".to_string());
        }
        let target =
            config_file().ok_or_else(|| "no user config file to save the root to".to_string())?;
        if let Some(parent) = target.parent() {
            std::fs::create_dir_all(parent)
                .map_err(|e| format!("create {}: {e}", parent.display()))?;
        }
        crate::app::state::atomic_config_update(&target, |json| {
            let root = json
                .as_object_mut()
                .ok_or_else(|| "the config file is not a JSON object".to_string())?;
            let dirs = root
                .entry("dirs")
                .or_insert_with(|| Value::Object(serde_json::Map::new()));
            let dirs = dirs
                .as_object_mut()
                .ok_or_else(|| "`dirs` in the config file is not a JSON object".to_string())?;
            let roots = dirs
                .entry("allowed_roots")
                .or_insert_with(|| Value::Array(Vec::new()));
            let roots = roots.as_array_mut().ok_or_else(|| {
                "`dirs.allowed_roots` in the config file is not a JSON array".to_string()
            })?;
            let entry = Value::String(path.to_string());
            if !roots.contains(&entry) {
                roots.push(entry);
            }
            Ok(())
        })?;
        // The next check must read the freshly-saved file rather than a cached
        // snapshot: invalidate the config load cache, reload the runtime
        // directory lists (`/dirs show`), and drop the processor's cached
        // config so the next turn and the next folder check see the new root.
        codemason_config::Config::invalidate_load_cache();
        codemason_agent::dir_lists::load_from_config();
        self.session_processor.invalidate_config_cache();
        Ok(())
    }
}

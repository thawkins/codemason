//! Per-project services (spec MULTISESSION, milestone M8).
//!
//! Each open project (the git work tree of a session's directory) has its own
//! code index and file watcher, specs, custom agents and plugin commands. The
//! focused project's services live in the existing `App` fields
//! (`code_index`, `code_index_watch_session`, `spec_manager`,
//! `custom_agent_defs`, ...), so every command keeps reading them as before;
//! the other open projects' code indexes are parked in
//! `App::project_services`. Each such project also gets its own MCP client
//! (phase B): the user-global and plugin servers, started in the project
//! root, with its own tool registry, so its sessions see its MCP tools and
//! not the launch project's. The JavaScript of a project's enabled plugins
//! runs in a host of its own too (spec `plugins` FR-008), the launch project's
//! included. Switching to a session in another project parks
//! the old project's index, restores or opens the new one, and reloads the
//! project-scoped lists. A project's services are released when no open
//! session uses it; the launch project's are kept for the whole run.

use std::path::{Path, PathBuf};
use std::sync::Arc;

use codemason_agent::agent::AgentInfo;
use codemason_agent::agent::custom::CustomAgentDef;

use super::state::App;

/// A parked project's code index and its file watcher.
#[derive(Default)]
pub struct ProjectServices {
    /// The project's code index, when indexing is enabled there.
    pub code_index: Option<Arc<codemason_codeindex::CodeIndex>>,
    /// The watcher keeping the index current; dropping it stops the watcher.
    pub watch_session: Option<codemason_codeindex::WatchSession>,
    /// Whether indexing is enabled in the project's config.
    pub code_index_enabled: bool,
}

impl std::fmt::Debug for ProjectServices {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("ProjectServices")
            .field("code_index", &self.code_index.is_some())
            .field("watching", &self.watch_session.is_some())
            .field("code_index_enabled", &self.code_index_enabled)
            .finish()
    }
}

impl ProjectServices {
    /// Stops the project's reindex and watcher.
    pub(super) fn stop(self) {
        if let Some(index) = &self.code_index {
            index.request_stop();
        }
        drop(self.watch_session);
        if let Some(index) = &self.code_index {
            empty_index_log(index);
        }
    }
}

/// Empties the write-ahead log of a code index that is no longer used. Call it
/// once the index's watcher has stopped. A failure only leaves the log on disk,
/// so it is logged.
pub(super) fn empty_index_log(index: &codemason_codeindex::CodeIndex) {
    match index.try_checkpoint_wal() {
        Ok(true) => {}
        Ok(false) => tracing::debug!("code index in use; its write-ahead log is kept"),
        Err(e) => tracing::warn!(error = %e, "cannot empty the code index's write-ahead log"),
    }
}

/// The main window's services that a command of another project replaced and
/// that are not parked with the code index.
#[must_use]
pub(super) struct LentServices {
    /// The project whose services were lent.
    root: PathBuf,
    spec_manager: Option<Arc<codemason_specs::SpecManager>>,
    code_index_busy: bool,
}

/// The project root of a directory (see `codemason_storage::project_root`).
pub(super) fn root_of(directory: &Path) -> PathBuf {
    PathBuf::from(codemason_storage::project_root(
        &directory.display().to_string(),
    ))
}

/// The launch project's root (the project of the process cwd).
pub(super) fn launch_root() -> PathBuf {
    root_of(&std::env::current_dir().unwrap_or_default())
}

/// Whether `root` is a linked git worktree, i.e. its `.git` entry is a file
/// naming a gitdir under the main checkout's `worktrees/` directory.
///
/// codemason creates every session worktree with `git worktree add`, and such a
/// worktree is its own project root, so it needs its own code index.
///
/// A submodule also has a `.git` file, but it names `.git/modules/<name>`: a
/// submodule belongs to its superproject rather than being a project of its
/// own, so it does not get this exemption (focusing a session in an untouched
/// submodule must not create `.codemason/codeindex` in it).
pub(super) fn is_linked_worktree(root: &Path) -> bool {
    let Ok(content) = std::fs::read_to_string(root.join(".git")) else {
        return false;
    };
    let Some(gitdir) = content.trim().strip_prefix("gitdir:") else {
        return false;
    };
    let gitdir = Path::new(gitdir.trim());
    // `git worktree add` writes an absolute path, but `worktree.useRelativePaths`
    // makes it relative to the worktree itself.
    let gitdir = if gitdir.is_absolute() {
        gitdir.to_path_buf()
    } else {
        root.join(gitdir)
    };
    // A linked worktree's gitdir is `<main>/.git/worktrees/<name>`; a
    // submodule's is `<super>/.git/modules/<path>`.
    gitdir
        .parent()
        .and_then(Path::file_name)
        .is_some_and(|name| name == "worktrees")
}

/// The code index configuration of the project rooted at `root`.
///
/// Opening an index creates `<root>/.codemason/codeindex`, and the index
/// directory has to stay inside the project (SEC-016), so it cannot be moved
/// out of a session worktree. In a worktree that directory is inside a
/// checkout git reports on: without an ignore rule, every session worktree
/// starts with an untracked `.codemason/` and reads as having uncommitted
/// changes. Cleanup, `project prune`, the delete-session worktree removal and
/// Auto-fix's uncommitted-changes note all take that verdict, so codemason's
/// own bookkeeping would keep every worktree it created unremovable.
///
/// A linked worktree therefore gets `<root>/.codemason/.gitignore` holding
/// `*`, which hides the state directory and itself from git. A project's main
/// checkout has that directory before indexing is opened (the "used here
/// before" gate requires it), so codemason creates nothing there and writes no
/// marker.
pub(super) fn code_index_config(root: &Path) -> codemason_codeindex::types::CodeIndexConfig {
    if is_linked_worktree(root) {
        mark_state_dir_ignored(root);
    }
    codemason_codeindex::types::CodeIndexConfig {
        enabled: true,
        project_root: root.to_path_buf(),
        index_dir: root.join(".codemason/codeindex"),
        scan_config: codemason_codeindex::types::ScanConfig::default(),
    }
}

/// Writes `<root>/.codemason/.gitignore` (`*`) unless the project already has
/// one, so the state directory never counts as a change in `git status`.
///
/// Only a state directory codemason is about to set up is marked: an index
/// directory that already exists was opened by a codemason that wrote the
/// marker with it, and adding files to a checkout that is already set up would
/// change a tree the session only asked to open.
///
/// A failure is logged, not fatal: the index still works, and the alternative
/// (refusing to open it) would leave the session with no code index at all.
fn mark_state_dir_ignored(root: &Path) {
    let state_dir = root.join(".codemason");
    let marker = state_dir.join(".gitignore");
    if marker.is_file() || state_dir.join("codeindex").is_dir() {
        return;
    }
    let written = std::fs::create_dir_all(&state_dir).and_then(|()| std::fs::write(&marker, "*\n"));
    if let Err(e) = written {
        tracing::warn!(
            error = %e,
            root = %root.display(),
            "failed to mark the project state directory ignored"
        );
    }
}

impl App {
    /// Moves the project-scoped services from the project of `old_directory`
    /// to the project of the current `cwd_path` (spec MULTISESSION M8).
    ///
    /// Only for the main window: a session window borrows the services while a
    /// command runs ([`Self::lend_services`]).
    ///
    /// # Arguments
    ///
    /// * `old_directory` - the working directory before the focus change.
    pub(crate) fn switch_project_services(&mut self, old_directory: &Path) {
        let old_root = root_of(old_directory);
        let new_root = root_of(&self.cwd_path);
        self.follow_plugin_directory();
        if old_root == new_root {
            return;
        }
        self.exchange_code_index(old_root, &new_root);
        self.spec_manager = Some(self.specs_of_cwd());
    }

    /// Parks the loaded code index as that of `old_root` and loads the one of
    /// `new_root`, opening it when it is not parked.
    fn exchange_code_index(&mut self, old_root: PathBuf, new_root: &Path) {
        let parked = ProjectServices {
            code_index: self.code_index.take(),
            watch_session: self.code_index_watch_session.take(),
            code_index_enabled: self.code_index_enabled,
        };
        self.project_services.insert(old_root, parked);
        let services = match self.project_services.remove(new_root) {
            Some(services) => services,
            None => self.open_project_services(new_root),
        };
        self.code_index = services.code_index;
        self.code_index_watch_session = services.watch_session;
        self.code_index_enabled = services.code_index_enabled;
        self.code_index_busy = false;
    }

    /// A manager of the specs in `cwd_path`.
    fn specs_of_cwd(&self) -> Arc<codemason_specs::SpecManager> {
        Arc::new(codemason_specs::SpecManager::new(
            self.cwd_path.join("specs"),
        ))
    }

    /// Load the services of the current session's project for a command, when
    /// another session than the selected one is current and its project is
    /// another one. Its menus are there already.
    ///
    /// # Returns
    ///
    /// What [`Self::return_services`] needs, or `None` when the right services
    /// are loaded.
    pub(super) fn lend_services(&mut self) -> Option<LentServices> {
        if !self.is_swapped_in() || self.session_windows.lent_project.is_some() {
            return None;
        }
        let main_root = root_of(self.main_directory());
        let root = root_of(&self.cwd_path);
        if main_root == root {
            return None;
        }
        let code_index_busy = self.code_index_busy;
        self.exchange_code_index(main_root, &root);
        self.session_processor.open_plugin_host(&self.cwd_path);
        let specs = self.specs_of_cwd();
        self.session_windows.lent_project = Some(root.clone());
        Some(LentServices {
            root,
            spec_manager: self.spec_manager.replace(specs),
            code_index_busy,
        })
    }

    /// Load the main window's services again, after the command that borrowed
    /// others. Call it however the command ended.
    ///
    /// # Arguments
    ///
    /// * `lent` - what [`Self::lend_services`] returned.
    pub(super) fn return_services(&mut self, lent: Option<LentServices>) {
        let Some(lent) = lent else {
            return;
        };
        // Still those that were lent: a selection that was made meanwhile takes
        // effect when the window is left (`App::after_focus_change`).
        self.session_windows.lent_project = None;
        let main_root = root_of(self.main_directory());
        self.exchange_code_index(lent.root, &main_root);
        self.spec_manager = lent.spec_manager;
        self.code_index_busy = lent.code_index_busy;
        // The panel lists the main window's project.
        self.memory_cache_dirty = true;
        // The command may have closed the last session of its project.
        self.release_unused_projects();
    }

    /// Stops and drops the code index codemason holds for the project rooted at
    /// `root`, so nothing codemason keeps open outlives the checkout.
    ///
    /// Windows refuses to delete a file another handle still holds, and a
    /// project's index keeps its SQLite database (and its full-text index) open
    /// inside `<root>/.codemason/codeindex`. A worktree removed while its index
    /// is open therefore cannot be deleted: `git worktree remove` reports
    /// `failed to delete '<path>': Invalid argument` and the checkout is kept,
    /// although the person asked for it to go. The two removal paths that a
    /// person drives - the Cleanup dialog and deleting a session - release the
    /// index first through this.
    ///
    /// The focused project's services live in the `App`'s own fields and every
    /// other project's in [`App::project_services`], so both are released, along
    /// with the session processor's registry, which is what tool dispatch
    /// reads.
    ///
    /// # Arguments
    ///
    /// * `root` - the project root, as [`root_of`] resolves it.
    ///
    /// # Returns
    ///
    /// Nothing: a project that has no index is left as it is.
    pub(super) fn release_project_index(&mut self, root: &Path) {
        let loaded = match &self.session_windows.lent_project {
            Some(lent) => lent.clone(),
            None => root_of(self.main_directory()),
        };
        if loaded == root {
            if let Some(index) = self.code_index.take() {
                index.request_stop();
            }
            // Dropping the session stops the watcher and joins its worker, whose
            // own handle on the index would otherwise keep the database open.
            self.code_index_watch_session = None;
        } else if let Some(services) = self.project_services.remove(root) {
            services.stop();
        }
        self.session_processor.release_project_code_index(root);
    }

    /// Opens a project's code index when its config enables indexing and
    /// codemason has been used there before (it has a `.codemason` directory), so
    /// focusing a session never creates index files in an unrelated project.
    ///
    /// A linked git worktree is exempt from that "used here before" gate: it is
    /// one of the session worktrees codemason itself created, it is its own
    /// project root (`project_root` stops at its `.git` file), and it never has
    /// a `.codemason` directory until something creates one. Without the
    /// exemption every worktree session ran with no code index at all, so its
    /// tools reported "not available" and the model fell back to `Grep`.
    fn open_project_services(&mut self, root: &Path) -> ProjectServices {
        let config = self.session_processor.load_config_for(root);
        self.open_project_mcp(root, &config);
        let enabled = config.code_index.enabled;
        if !enabled || (!root.join(".codemason").is_dir() && !is_linked_worktree(root)) {
            return ProjectServices {
                code_index_enabled: enabled,
                ..ProjectServices::default()
            };
        }
        let index_config = code_index_config(root);
        let index = match codemason_codeindex::CodeIndex::open(&index_config) {
            Ok(index) => Arc::new(index),
            Err(e) => {
                tracing::warn!(
                    error = %e,
                    root = %root.display(),
                    "failed to open project code index"
                );
                return ProjectServices {
                    code_index_enabled: enabled,
                    ..ProjectServices::default()
                };
            }
        };
        // The watcher runs the initial reindex on its own thread.
        let watch_session = match codemason_codeindex::start_watching(
            Arc::clone(&index),
            codemason_codeindex::worker::WorkerConfig::default(),
        ) {
            Ok(session) => Some(session),
            Err(e) => {
                tracing::warn!(
                    error = %e,
                    root = %root.display(),
                    "project code index watcher failed"
                );
                None
            }
        };
        self.session_processor
            .register_project_code_index(root.to_path_buf(), Arc::clone(&index));
        ProjectServices {
            code_index: Some(index),
            watch_session,
            code_index_enabled: enabled,
        }
    }

    /// Starts a project's own MCP servers in the background
    /// (spec MULTISESSION M8): the user-global servers plus those of the
    /// project's enabled plugins, with stdio servers started in the project
    /// root. A project's own `.codemason/codemason.json` cannot add servers - the
    /// project-local config guard drops them (SEC-001) - so a repository
    /// still cannot start a process just by being opened.
    fn open_project_mcp(&self, root: &Path, config: &codemason_config::Config) {
        let servers = codemason_agent::plugin::plugin_mcp_servers(root, &config.mcp);
        if servers.is_empty() {
            return;
        }
        let processor = Arc::clone(&self.session_processor);
        let root = root.to_path_buf();
        tokio::spawn(async move {
            let total = servers.len();
            let connected = processor.open_project_mcp(root.clone(), servers).await;
            tracing::info!(
                project = %root.display(),
                connected,
                total,
                "project MCP servers started"
            );
        });
    }

    /// Releases the parked services of every project that no open session
    /// uses any more (spec MULTISESSION M8). The launch project's services
    /// are kept.
    pub(crate) fn release_unused_projects(&mut self) {
        let in_use: std::collections::HashSet<PathBuf> = std::iter::once(&self.session)
            .chain(self.background.iter())
            .map(|v| root_of(&v.directory))
            .chain(std::iter::once(root_of(&self.cwd_path)))
            .chain(std::iter::once(root_of(self.main_directory())))
            .collect();
        let launch = launch_root();
        let unused: Vec<PathBuf> = self
            .project_services
            .keys()
            .filter(|root| **root != launch && !in_use.contains(*root))
            .cloned()
            .collect();
        let open_dirs: Vec<PathBuf> = std::iter::once(&self.session)
            .chain(self.background.iter())
            .map(|view| view.directory.clone())
            .chain([self.cwd_path.clone(), self.main_directory().to_path_buf()])
            .chain(std::env::current_dir())
            .collect();
        self.session_processor.close_unused_plugin_hosts(&open_dirs);
        for root in unused {
            if let Some(services) = self.project_services.remove(&root) {
                services.stop();
            }
            self.session_processor.release_project_code_index(&root);
            let processor = Arc::clone(&self.session_processor);
            tokio::spawn(async move {
                processor.release_project_mcp(&root).await;
            });
        }
    }

    /// Stops every parked project's code index (TUI shutdown).
    pub fn stop_project_services(&mut self) {
        for (_, services) in self.project_services.drain() {
            services.stop();
        }
    }

    /// Reloads custom agent definitions for `cwd_path` and rebuilds the
    /// cycleable agent list, keeping the active agent selected when it still
    /// exists.
    ///
    /// # Returns
    ///
    /// Load diagnostics (parse errors, name collisions) for the caller to
    /// report.
    pub(crate) fn reload_custom_agents(&mut self) -> Vec<String> {
        let (defs, cycleable, diags) = load_agents(&self.cwd_path);
        self.custom_agent_defs = defs;
        self.custom_agent_diagnostics = diags.clone();
        self.session.current_agent_index =
            super::session_windows::agent_index(&cycleable, &self.session.agent_name);
        self.cycleable_agents = cycleable;
        diags
    }
}

/// Reads the custom agents of `directory`.
///
/// # Returns
///
/// Their definitions, the agents a person can choose (the built-in ones that
/// are not hidden, then the custom ones), and the load diagnostics.
pub(super) fn load_agents(directory: &Path) -> (Vec<CustomAgentDef>, Vec<AgentInfo>, Vec<String>) {
    let builtin_agents = codemason_agent::agent::create_builtin_agents();
    let builtin_names: std::collections::HashSet<String> =
        builtin_agents.iter().map(|a| a.name.clone()).collect();
    let (defs, mut diags) = codemason_agent::agent::custom::load_custom_agents(directory);
    let mut cycleable: Vec<_> = builtin_agents.into_iter().filter(|a| !a.hidden).collect();
    for def in &defs {
        let mut info = def.agent_info.as_ref().clone();
        if builtin_names.contains(&info.name) {
            let new_name = format!("custom:{}", info.name);
            diags.push(format!(
                "custom agent '{}' collides with a built-in - loaded as '{}'",
                info.name, new_name
            ));
            info.name = new_name;
        }
        if !info.hidden {
            cycleable.push(info);
        }
    }
    (defs, cycleable, diags)
}

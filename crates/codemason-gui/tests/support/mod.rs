//! Shared test-support helpers for `codemason-gui` integration tests.
//!
//! Provides [`make_app`], a minimal equivalent of the `codemason-tui` test
//! helper of the same name: it builds a frontend-neutral
//! `codemason_app_core::app::App` (codemason-gui must not depend on
//! codemason-tui, so the helper cannot be shared).

use std::sync::Arc;

use codemason_agent::{
    agent,
    event::EventBus,
    permission::PermissionChecker,
    provider,
    session::{SessionManager, processor::SessionProcessor},
    storage::Storage,
    tool,
};
use codemason_app_core::app::App;

#[allow(dead_code)]
pub mod session_windows;
#[allow(dead_code)]
pub mod windows;

/// Build an [`App`] backed by an in-memory database.
///
/// Creates a full `SessionProcessor`, provider/tool registries, and permission
/// checker wired to an in-memory `Storage` instance.  The agent is resolved as
/// `"general"` with default config.
///
#[must_use]
pub fn make_app() -> App {
    make_app_with(provider::create_default_registry())
}

/// [`make_app`] with these model providers, such as a scripted one.
#[must_use]
pub fn make_app_with(providers: provider::ProviderRegistry) -> App {
    codemason_app_core::app::use_scratch_log_root_for_tests();
    let event_bus = Arc::new(EventBus::default());
    let storage = Arc::new(Storage::open_in_memory().expect("in-memory storage"));
    let provider_registry = Arc::new(providers);
    let tool_registry = Arc::new(tool::create_default_registry());
    let permission_checker = Arc::new(parking_lot::RwLock::new(PermissionChecker::new(vec![])));
    let session_manager = Arc::new(SessionManager::new(storage.clone(), event_bus.clone()));
    let session_processor = Arc::new(SessionProcessor {
        session_manager,
        provider_registry: provider_registry.clone(),
        tool_registry,
        permission_checker,
        event_bus: event_bus.clone(),
        agent_manager: std::sync::OnceLock::new(),
        bg_service: std::sync::OnceLock::new(),
        team_managers: Default::default(),
        mcp_client: std::sync::OnceLock::new(),
        mcp_launch: Default::default(),
        connector_session: tokio::sync::RwLock::new(None),
        connector_statuses: tokio::sync::RwLock::new(None),
        code_index: std::sync::OnceLock::new(),
        project_code_indexes: Default::default(),
        project_tool_registries: Default::default(),
        plugin_hosts: Default::default(),
        mcp_notifications: Default::default(),
        extraction_engine: std::sync::OnceLock::new(),
        stream_config: codemason_agent::StreamConfig::default(),
        active_spec: tokio::sync::RwLock::new(None),
        spec_manager: std::sync::OnceLock::new(),
        cached_tool_definitions: parking_lot::RwLock::new(None),
        cached_tool_names: parking_lot::RwLock::new(None),
        cached_tool_definition_bytes: parking_lot::RwLock::new(None),
        llm_client_cache: parking_lot::RwLock::new(std::collections::HashMap::new()),
        cached_config: parking_lot::Mutex::new(None),
        team_context_cache: std::sync::Arc::new(parking_lot::RwLock::new(
            std::collections::HashMap::new(),
        )),
        tool_repeat_guard: std::sync::Arc::new(parking_lot::Mutex::new(
            std::collections::HashMap::new(),
        )),
        auto_approve: false,
        system_prompt_cache: parking_lot::RwLock::new(None),
        skill_body_cache: std::sync::Arc::new(std::sync::RwLock::new(
            std::collections::HashMap::new(),
        )),
        read_timestamps: std::sync::Arc::new(std::sync::RwLock::new(
            std::collections::HashMap::new(),
        )),
        activity_log: std::sync::OnceLock::new(),
        activity_log_tx: tokio::sync::Mutex::new(None),
        skill_registry_cache: parking_lot::Mutex::new(None),
        active_loops: tokio::sync::RwLock::new(std::collections::HashMap::new()),
        active_loop_specs: tokio::sync::RwLock::new(std::collections::HashMap::new()),
        active_loop_interrupts: parking_lot::RwLock::new(std::collections::HashMap::new()),
        active_loop_captures: tokio::sync::RwLock::new(std::collections::HashMap::new()),
        last_message_end_reason: std::sync::RwLock::new(std::collections::HashMap::new()),
        pending_verdicts: codemason_agent::session::pending::PendingVerdicts::new(),
        loop_store: Default::default(),
    });
    let agent_info =
        agent::resolve_agent("general", &Default::default()).expect("resolve general agent");

    App::new(
        event_bus,
        storage,
        provider_registry,
        session_processor,
        Arc::unwrap_or_clone(agent_info),
        false,
        std::path::PathBuf::new(),
    )
}

/// Past this, the pending question's answer delay has elapsed, so its widget's
/// controls can answer it (spec `userquestion` FR-018).
#[allow(dead_code)]
pub const PAST_ANSWER_DELAY: std::time::Duration = std::time::Duration::from_secs(1);

/// Draw the pending questions once so app-core stamps each one's first-shown
/// instant, then move the frozen test clock past
/// [`codemason_app_core::app::QUESTION_ANSWER_DELAY`] and draw again, so the
/// widgets' controls become usable.
///
/// Draw `view` (with the app) once before calling this: the stamp is written by
/// the frame that first draws the widget, and this helper needs a frame of its
/// own to move the clock. Nothing sleeps.
///
/// # Arguments
///
/// * `app` - the application the widgets are drawn for.
#[allow(dead_code)]
pub fn let_answer_delay_elapse(app: &mut App) {
    app.advance_permission_clock_for_tests(PAST_ANSWER_DELAY);
}

/// Read the Auto-fix panel's rows and wait for the read to land, as
/// `codemason-app-core`'s helper of the same name does.
///
/// `App::refresh_autofix_panel` hands the read to a worker thread, so a window
/// built over a fixture asserts on rows that were read rather than on rows
/// that are still being read.
///
/// # Arguments
///
/// * `app` - the application whose Auto-fix panel to read.
#[allow(dead_code)]
pub fn read_autofix_panel(app: &mut App) {
    let deadline = std::time::Instant::now() + std::time::Duration::from_secs(30);
    loop {
        app.refresh_autofix_panel();
        if !app.autofix_panel_reading() {
            return;
        }
        assert!(
            std::time::Instant::now() < deadline,
            "the Auto-fix panel read never landed"
        );
        std::thread::sleep(std::time::Duration::from_millis(2));
    }
}

/// Makes `root` a permitted session root for `app`, as a `dirs.allowed_roots`
/// entry would, by injecting a config into the processor's cache.
///
/// The injected config is honoured only while no `CODEMASON_CONFIG*` override
/// is set, and the launch directory comes from the process cwd; both are
/// process-global, so a caller holds `crate::global_env_lock()` for as long
/// as it relies on the permitted roots.
#[allow(dead_code)]
pub fn allow_session_root(app: &App, root: &std::path::Path) {
    let mut config = codemason_config::Config::default();
    config.dirs.allowed_roots = vec![root.display().to_string()];
    *app.session_processor.cached_config.lock() =
        Some(codemason_agent::session::processor::CachedConfig {
            config: Arc::new(config),
            file_mtimes: Vec::new(),
            env_overrides_present: false,
            load_error: None,
        });
}

/// A scratch config file that receives config writes (such as the theme
/// `/theme` saves) for as long as the guard lives, so a test never edits the
/// developer's own config.
///
/// Holds the binary-wide `global_env_lock` for its lifetime, because the write
/// target is a process-global; dropping it restores the previous target and
/// deletes the scratch directory. A test that takes this guard must not take
/// `crate::global_env_lock()` itself.
#[allow(dead_code)]
pub struct ScratchConfig {
    path: std::path::PathBuf,
    previous: Option<std::path::PathBuf>,
    _dir: tempfile::TempDir,
    _lock: std::sync::MutexGuard<'static, ()>,
}

#[allow(dead_code)]
impl ScratchConfig {
    /// The scratch `codemason.json`; it does not exist until something is
    /// written.
    pub fn path(&self) -> &std::path::Path {
        &self.path
    }
}

impl Drop for ScratchConfig {
    fn drop(&mut self) {
        codemason_config::Config::set_config_write_target(self.previous.take());
    }
}

/// Points config writes at a fresh `codemason.json` under `target/temp` until
/// the returned guard is dropped.
#[allow(dead_code)]
pub fn scratch_config_target() -> ScratchConfig {
    let lock = crate::global_env_lock();
    let dir = crate::scratch_tempdir("config-writes-");
    let path = dir.path().join("codemason.json");
    let previous = codemason_config::Config::config_write_target();
    codemason_config::Config::set_config_write_target(Some(path.clone()));
    ScratchConfig {
        path,
        previous,
        _dir: dir,
        _lock: lock,
    }
}

/// A scratch user-global config that receives config writes (such as the
/// Dirs dialog's roots and the trust-folder confirmation) for as long as the
/// guard lives, so a test never edits the developer's own config.
///
/// Points both `XDG_CONFIG_HOME` (the config `Config::load` reads) and the
/// config write target at the same scratch `codemason/codemason.json`, so a
/// write and the next load agree. Holds the binary-wide `global_env_lock` for
/// its lifetime, because both paths are process-globals; dropping it restores
/// the previous values and deletes the scratch directory. A test that takes
/// this guard must not take `crate::global_env_lock()` itself.
#[allow(dead_code)]
pub struct ScratchGlobalConfig {
    path: std::path::PathBuf,
    prev_xdg: Option<std::ffi::OsString>,
    previous: Option<std::path::PathBuf>,
    _dir: tempfile::TempDir,
    _lock: std::sync::MutexGuard<'static, ()>,
}

#[allow(dead_code)]
impl ScratchGlobalConfig {
    /// The scratch user-global `codemason.json`.
    pub fn path(&self) -> &std::path::Path {
        &self.path
    }
}

#[allow(unsafe_code)]
impl Drop for ScratchGlobalConfig {
    fn drop(&mut self) {
        codemason_config::Config::set_config_write_target(self.previous.take());
        // env-isolation: restores the value under the same lock the guard holds.
        // SAFETY: single-threaded under the crate-wide env lock.
        unsafe {
            match self.prev_xdg.take() {
                Some(prev) => std::env::set_var("XDG_CONFIG_HOME", prev),
                None => std::env::remove_var("XDG_CONFIG_HOME"),
            }
        }
        codemason_config::Config::invalidate_load_cache();
    }
}

/// Writes `json` as the scratch user-global `codemason.json` under
/// `target/temp` and makes it both the config `Config::load` reads and the
/// config write target until the returned guard is dropped.
#[allow(dead_code, unsafe_code)]
pub fn scratch_global_config(json: &str) -> ScratchGlobalConfig {
    let lock = crate::global_env_lock();
    let dir = crate::scratch_tempdir("global-config-");
    let config_home = dir.path().join(".config");
    let global_dir = config_home.join("codemason");
    std::fs::create_dir_all(&global_dir).expect("global config dir");
    let path = global_dir.join("codemason.json");
    std::fs::write(&path, json).expect("global config writable");
    let prev_xdg = std::env::var_os("XDG_CONFIG_HOME");
    let previous = codemason_config::Config::config_write_target();
    // env-isolation: the guard holds the crate-wide env lock until it drops.
    // SAFETY: single-threaded under the crate-wide env lock.
    unsafe { std::env::set_var("XDG_CONFIG_HOME", &config_home) };
    codemason_config::Config::set_config_write_target(Some(path.clone()));
    codemason_config::Config::invalidate_load_cache();
    ScratchGlobalConfig {
        path,
        prev_xdg,
        previous,
        _dir: dir,
        _lock: lock,
    }
}

/// A scratch project directory under `target/temp`, removed when it is dropped.
///
/// Two tests never share one: [`crate::scratch_tempdir`] gives every instance
/// its own directory, and the `TempDir` it returns removes it on drop, so a run
/// leaves the repository byte-identical. A test lays its project out through
/// [`Scratch::dir`].
#[allow(dead_code)]
pub struct Scratch {
    dir: tempfile::TempDir,
}

#[allow(dead_code)]
impl Scratch {
    /// An empty scratch directory.
    #[must_use]
    pub fn new() -> Self {
        Self {
            dir: crate::scratch_tempdir("scratch-"),
        }
    }

    /// The directory a test builds its project in.
    #[must_use]
    pub fn dir(&self) -> &std::path::Path {
        self.dir.path()
    }
}

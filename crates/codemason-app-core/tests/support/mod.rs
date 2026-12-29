//! Shared test-support helpers for `codemason-app-core` integration tests and benches.
//!
//! Provides [`make_app`] - the standard `App` constructor used across ~20 test
//! files and 3 bench files.  Previously copy-pasted verbatim into every test.

use std::sync::Arc;

use codemason_agent::{
    agent,
    event::EventBus,
    permission::PermissionChecker,
    plugin_host::PluginHosts,
    provider,
    session::{SessionManager, processor::SessionProcessor},
    storage::Storage,
    tool,
};
use codemason_app_core::app::App;

/// Build an [`App`] backed by an in-memory database.
///
/// Creates a full `SessionProcessor`, provider/tool registries, and permission
/// checker wired to an in-memory `Storage` instance.  The agent is resolved as
/// `"general"` with default config.
///
/// Files that need a customised `App` (e.g. with a shared `EventBus`, a custom
/// `Storage`, or a debug flag) should define their own local helper.
#[allow(dead_code)]
#[must_use]
pub fn make_app() -> App {
    make_app_with_storage(Arc::new(
        Storage::open_in_memory().expect("in-memory storage"),
    ))
}

/// Build an [`App`] like [`make_app`] over an existing `storage`, so a test
/// can start a second, fresh `App` over the same database (an app restart).
#[allow(dead_code)]
#[must_use]
pub fn make_app_with_storage(storage: Arc<Storage>) -> App {
    make_app_with_registry(storage, Arc::new(provider::create_default_registry()))
}

/// Build an [`App`] over an in-memory database whose provider registry holds
/// only `provider`.
///
/// A test that needs a run to stay inside a stage (for example, a model whose
/// `chat` never answers while the test inspects the live run) installs its
/// mock here; replacing the default registry makes the agent's resolved model
/// deterministic.
#[allow(dead_code)]
#[must_use]
pub fn make_app_with_provider(provider: Box<dyn provider::Provider>) -> App {
    let mut registry = provider::ProviderRegistry::new();
    registry.register(provider);
    make_app_with_registry(
        Arc::new(Storage::open_in_memory().expect("in-memory storage")),
        Arc::new(registry),
    )
}

/// Build an [`App`] over `storage` with an explicit `provider_registry`.
#[allow(dead_code)]
#[must_use]
pub fn make_app_with_registry(
    storage: Arc<Storage>,
    provider_registry: Arc<provider::ProviderRegistry>,
) -> App {
    build_app(storage, provider_registry, PluginHosts::default(), false)
}

/// Build an [`App`] like [`make_app`] whose session processor runs plugins in
/// `plugin_hosts`. The app shares its processor from the start, so they cannot
/// be put in later.
#[allow(dead_code)]
#[must_use]
pub fn make_app_with_plugin_hosts(plugin_hosts: PluginHosts) -> App {
    build_app(
        Arc::new(Storage::open_in_memory().expect("in-memory storage")),
        Arc::new(provider::create_default_registry()),
        plugin_hosts,
        false,
    )
}

/// Build an [`App`] like [`make_app`] that was started with `--yes`.
#[allow(dead_code)]
#[must_use]
pub fn make_app_with_yes() -> App {
    build_app(
        Arc::new(Storage::open_in_memory().expect("in-memory storage")),
        Arc::new(provider::create_default_registry()),
        PluginHosts::default(),
        true,
    )
}

fn build_app(
    storage: Arc<Storage>,
    provider_registry: Arc<provider::ProviderRegistry>,
    plugin_hosts: PluginHosts,
    auto_approve: bool,
) -> App {
    codemason_app_core::app::use_scratch_log_root_for_tests();
    let event_bus = Arc::new(EventBus::default());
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
        plugin_hosts,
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
        auto_approve,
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

    let mut app = App::new(
        event_bus,
        storage,
        provider_registry,
        session_processor,
        Arc::unwrap_or_clone(agent_info),
        false,
        std::path::PathBuf::new(),
    );
    // The session sidebar (MULTISESSION M5) is on by default and would take
    // the left columns of every rendered layout; tests that are not about the
    // sidebar keep the full-width chat layout they were written against.
    // Sidebar tests turn it back on.
    app.sidebar.visible = false;
    app
}

/// Read the Auto-fix panel's rows and wait for the read to land.
///
/// `App::refresh_autofix_panel` hands the read to a worker thread, so a test
/// that asserts on the pane's rows waits here instead of sleeping: the helper
/// applies a finished read and returns as soon as the panel is no longer
/// reading. A read already in flight when it is called describes the state
/// from before the test set the fixture up, so it is waited out first and the
/// view the test reads is the one made afterwards.
#[allow(dead_code)]
pub fn read_autofix_panel(app: &mut App) {
    wait_for_autofix_panel_read(app);
    app.autofix_panel_read_at = None;
    app.refresh_autofix_panel();
    wait_for_autofix_panel_read(app);
}

/// Apply the Auto-fix panel read in flight, if any, and wait for it to land.
#[allow(dead_code)]
pub fn wait_for_autofix_panel_read(app: &mut App) {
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

/// A scratch git checkout named `name`, under `target/temp/<area>/`.
///
/// The checkout is a repository of its own with no remote, so it is a project
/// root rather than a directory of this repository's work tree. It is unique to
/// `name`, so parallel test processes never share one, and it lives in the
/// git-ignored `target/temp` tree, so nothing is written into the repository.
///
/// # Arguments
///
/// * `area` - the scratch tree to create it in; each test file uses its own, so
///   two files' checkouts called by the same name cannot collide.
/// * `name` - the checkout's name.
///
/// # Returns
///
/// The canonicalised directory.
#[allow(dead_code)]
pub fn scratch_checkout(area: &str, name: &str) -> std::path::PathBuf {
    let dir = std::path::Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("../../target/temp")
        .join(area)
        .join(name);
    let _ = std::fs::remove_dir_all(&dir); // INTENTIONAL: may not exist yet
    std::fs::create_dir_all(&dir).expect("checkout dir");
    let status = std::process::Command::new("git")
        .args(["init", "--quiet"])
        .current_dir(&dir)
        .env("GIT_CONFIG_GLOBAL", "/dev/null")
        .env("GIT_CONFIG_SYSTEM", "/dev/null")
        .status()
        .expect("git init");
    assert!(status.success(), "git init {}", dir.display());
    dir.canonicalize().expect("canonical checkout dir")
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

/// Points the user-global config at `<dir>/.config` for the guard's lifetime
/// and writes `json` there as `codemason/codemason.json`.
///
/// Privileged sections (`plugins`, `connectors`, `scheduled`, `backends`,
/// ...) are ignored in a project-local `.codemason/codemason.json`, so a test
/// that configures one must put it in the user-global file. The caller holds
/// the crate-wide env lock for the guard's lifetime (this helper does not
/// take it); dropping the guard restores the previous `XDG_CONFIG_HOME`.
#[allow(dead_code)]
pub struct GlobalConfigGuard {
    prev_xdg: Option<std::ffi::OsString>,
}

#[allow(dead_code, unsafe_code)]
impl GlobalConfigGuard {
    /// Write `json` as the user-global config under `dir` and redirect to it.
    pub fn install(dir: &std::path::Path, json: &str) -> Self {
        let prev_xdg = std::env::var_os("XDG_CONFIG_HOME");
        let config_home = dir.join(".config");
        let global_dir = config_home.join("codemason");
        std::fs::create_dir_all(&global_dir).expect("global config dir");
        std::fs::write(global_dir.join("codemason.json"), json).expect("global config writable");
        // env-isolation: the caller holds the crate-wide env lock for the guard's lifetime.
        // SAFETY: single-threaded under the crate-wide env lock.
        unsafe { std::env::set_var("XDG_CONFIG_HOME", &config_home) };
        codemason_config::Config::invalidate_load_cache();
        Self { prev_xdg }
    }
}

#[allow(unsafe_code)]
impl Drop for GlobalConfigGuard {
    fn drop(&mut self) {
        // env-isolation: restores the value under the same lock the caller holds.
        // SAFETY: single-threaded under the crate-wide env lock.
        match self.prev_xdg.take() {
            Some(prev) => unsafe { std::env::set_var("XDG_CONFIG_HOME", prev) },
            None => unsafe { std::env::remove_var("XDG_CONFIG_HOME") },
        }
        codemason_config::Config::invalidate_load_cache();
    }
}

/// Fill the store-cache slot of plugin store `kind` with `entries`, as the
/// background fetch job would, and return the slot's generation. The open
/// browser picks it up on the next `App::poll_store_cache`.
#[allow(dead_code)]
pub fn deliver_plugin_index(
    app: &App,
    kind: codemason_plugins::StoreKind,
    entries: Vec<codemason_plugins::StoreEntry>,
    skipped: usize,
) -> u64 {
    let key = codemason_app_core::app::StoreCacheKey::Plugins(kind);
    let mut cache = app.store_cache.lock().expect("store cache");
    let generation = cache.begin(key);
    cache.fill_plugins(kind, generation, entries, skipped, Vec::new(), Vec::new());
    generation
}

/// Record a failed fetch of plugin store `kind` in the store cache with the
/// fetch job's own detail for `err` (`StoreError::panel_detail`).
#[allow(dead_code)]
pub fn deliver_plugin_failure(
    app: &App,
    kind: codemason_plugins::StoreKind,
    err: &codemason_plugins::StoreError,
) {
    let key = codemason_app_core::app::StoreCacheKey::Plugins(kind);
    let mut cache = app.store_cache.lock().expect("store cache");
    let generation = cache.begin(key);
    cache.fail(key, generation, err.panel_detail(kind));
}

/// Fill the connector-catalogue store-cache slot with `entries`, as the
/// background fetch job would, and return the slot's generation.
#[allow(dead_code)]
pub fn deliver_connectors(
    app: &App,
    entries: Vec<codemason_connectors::ConnectorDescriptor>,
    skipped: usize,
    warnings: Vec<String>,
) -> u64 {
    let key = codemason_app_core::app::StoreCacheKey::Connectors;
    let mut cache = app.store_cache.lock().expect("store cache");
    let generation = cache.begin(key);
    cache.fill_connectors(generation, entries, skipped, warnings);
    generation
}

/// Record a failed connector-catalogue fetch with `cause` in the store cache.
#[allow(dead_code)]
pub fn deliver_connector_failure(app: &App, cause: &str) {
    let key = codemason_app_core::app::StoreCacheKey::Connectors;
    let mut cache = app.store_cache.lock().expect("store cache");
    let generation = cache.begin(key);
    cache.fail(key, generation, cause.to_string());
}

/// Whether the store-cache fetch for the open plugin-store browser has landed:
/// no fetch in flight and the slot holds an index or a failure. `false` when no
/// browser is open.
#[allow(dead_code)]
pub fn store_fetch_landed(app: &App) -> bool {
    let Some(kind) = app.plugin_store.as_ref().map(|browser| browser.kind) else {
        return false;
    };
    let cache = app.store_cache.lock().expect("store cache");
    let slot = cache.plugin(kind);
    slot.in_flight.is_none() && !matches!(slot.data, codemason_app_core::app::SlotData::Empty)
}

/// Wire what a team leader needs into `app`: a real primary session (rooted at
/// `app.cwd_path`) as `app.session.session_id`, and an `AgentManager` on the
/// processor. `/team create` and `/swarm` launch a `team-leader` child session
/// of the primary, so both must exist.
///
/// The selected model names a provider that is not registered, so a launched
/// leader fails at once instead of calling a real LLM with whatever API key
/// the environment holds.
///
/// # Returns
///
/// The `AgentManager` (the one already set, if the processor had one).
#[allow(dead_code)]
pub fn attach_leader_runtime(app: &mut App) -> Arc<codemason_agent::task::AgentManager> {
    attach_runtime(app, 60)
}

/// [`attach_leader_runtime`] with an explicit background time bound.
///
/// A launch that would otherwise hang on the unregistered model is cut off after
/// `background_timeout_secs` and recorded as a failed (terminal) run, so a test
/// that has to wait for a run to *finish* can bound how long that takes.
///
/// # Arguments
///
/// * `app` - the App to wire.
/// * `background_timeout_secs` - the manager's bound on one background run.
#[allow(dead_code)]
pub fn attach_runtime(
    app: &mut App,
    background_timeout_secs: u64,
) -> Arc<codemason_agent::task::AgentManager> {
    let session = app
        .session_processor
        .session_manager
        .create_session(app.cwd_path.clone())
        .expect("primary session");
    app.session.session_id = Some(session.id);
    app.session.selected_model = Some("leader-test-unregistered/none".to_string());
    let manager = Arc::new(codemason_agent::task::AgentManager::new(
        Arc::clone(&app.event_bus),
        Arc::clone(&app.session_processor),
        8,
        background_timeout_secs,
    ));
    let _ = app
        .session_processor
        .agent_manager
        .set(Arc::clone(&manager));
    app.session_processor
        .agent_manager
        .get()
        .cloned()
        .unwrap_or(manager)
}

/// Install a project-local team blueprint `name` under `root` (which must be
/// a scratch project, never the repository). Each entry of `teammates` is a
/// teammate the blueprint spawns (`general` agent); an empty slice makes a
/// blueprint that seeds nothing.
#[allow(dead_code)]
pub fn install_test_blueprint(root: &std::path::Path, name: &str, teammates: &[&str]) {
    let dir = root.join(".codemason/blueprints/teams").join(name);
    std::fs::create_dir_all(&dir).expect("create blueprint dir");
    std::fs::write(dir.join("README.md"), "A test blueprint.").expect("write blueprint readme");
    if !teammates.is_empty() {
        let prompts: Vec<serde_json::Value> = teammates
            .iter()
            .map(|t| serde_json::json!({"tool": "team_spawn", "teammate_name": t, "agent_type": "general", "prompt": "go"}))
            .collect();
        std::fs::write(
            dir.join("spawn-prompts.json"),
            serde_json::to_string(&prompts).expect("blueprint json"),
        )
        .expect("write spawn prompts");
    }
}

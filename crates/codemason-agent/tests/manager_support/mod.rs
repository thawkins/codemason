//! Shared helper for constructing a real `TeamManager` over a stub
//! `SessionProcessor` so the manager's disk-backed coordination paths
//! (tasks, plan approval, adoption, hooks) can be exercised from an external
//! test crate without a live model or provider.

use std::collections::HashMap;
use std::sync::Arc;

use codemason_agent::event::EventBus;
use codemason_agent::permission::PermissionChecker;
use codemason_agent::session::SessionManager;
use codemason_agent::session::processor::SessionProcessor;
use codemason_agent::storage::Storage;
use codemason_agent::team::TeamManager;
use codemason_agent::tool::create_default_registry;
use codemason_config::Config as CodemasonConfig;
use tempfile::TempDir;

/// Build a `SessionProcessor` with in-memory storage and no provider. Only the
/// `session_manager` / `event_bus` fields are ever touched by the team manager.
pub fn stub_processor(event_bus: Arc<EventBus>) -> Arc<SessionProcessor> {
    crate::pin_catalog();
    let storage = Arc::new(Storage::open_in_memory().expect("in-memory storage"));
    let session_manager = Arc::new(SessionManager::new(storage, event_bus.clone()));
    let config: CodemasonConfig = serde_json::from_str("{}").expect("valid config JSON");

    Arc::new(SessionProcessor {
        session_manager,
        provider_registry: Arc::new(codemason_agent::provider::ProviderRegistry::new()),
        tool_registry: Arc::new(create_default_registry()),
        permission_checker: Arc::new(parking_lot::RwLock::new(PermissionChecker::new(vec![]))),
        event_bus,
        agent_manager: std::sync::OnceLock::new(),
        team_managers: Default::default(),
        team_context_cache: Arc::new(parking_lot::RwLock::new(HashMap::new())),
        tool_repeat_guard: Arc::new(parking_lot::Mutex::new(HashMap::new())),
        mcp_client: std::sync::OnceLock::new(),
        mcp_launch: Default::default(),
        connector_session: tokio::sync::RwLock::new(None),
        connector_statuses: tokio::sync::RwLock::new(None),
        code_index: std::sync::OnceLock::new(),
        project_code_indexes: Default::default(),
        project_tool_registries: Default::default(),
        plugin_hosts: Default::default(),
        mcp_notifications: Default::default(),
        active_spec: tokio::sync::RwLock::new(None),
        spec_manager: std::sync::OnceLock::new(),
        cached_tool_definitions: parking_lot::RwLock::new(None),
        cached_tool_names: parking_lot::RwLock::new(None),
        cached_tool_definition_bytes: parking_lot::RwLock::new(None),
        llm_client_cache: parking_lot::RwLock::new(HashMap::new()),
        cached_config: parking_lot::Mutex::new(Some(
            codemason_agent::session::processor::CachedConfig {
                config: Arc::new(config),
                file_mtimes: Vec::new(),
                env_overrides_present: false,
                load_error: None,
            },
        )),
        extraction_engine: std::sync::OnceLock::new(),
        stream_config: Default::default(),
        auto_approve: false,
        system_prompt_cache: parking_lot::RwLock::new(None),
        skill_body_cache: Arc::new(std::sync::RwLock::new(HashMap::new())),
        read_timestamps: Arc::new(std::sync::RwLock::new(HashMap::new())),
        bg_service: std::sync::OnceLock::new(),
        activity_log: std::sync::OnceLock::new(),
        activity_log_tx: tokio::sync::Mutex::new(None),
        skill_registry_cache: parking_lot::Mutex::new(None),
        active_loops: tokio::sync::RwLock::new(HashMap::new()),
        active_loop_specs: tokio::sync::RwLock::new(HashMap::new()),
        active_loop_interrupts: parking_lot::RwLock::new(HashMap::new()),
        active_loop_captures: tokio::sync::RwLock::new(HashMap::new()),
        last_message_end_reason: std::sync::RwLock::new(HashMap::new()),
        pending_verdicts: codemason_agent::session::pending::PendingVerdicts::new(),
        loop_store: Default::default(),
    })
}

/// A `TeamManager` together with the temp dir that owns its team directory.
///
/// The manager holds the (strong) `Arc<EventBus>` and a `Weak` processor; the
/// returned `TempDir` must be kept alive for the test body.
///
/// `#[allow(dead_code)]`: this helper is `#[path]`-included by every test file
/// that needs a manager, so each inclusion is its own module and the files that
/// only want [`stub_processor`] would otherwise report it unused.
#[allow(dead_code)]
pub fn team_manager(
    team_name: &str,
    lead_session: &str,
    project_local: bool,
) -> (Arc<TeamManager>, TempDir, Arc<EventBus>) {
    let bus = Arc::new(EventBus::new(256));
    let tmp = crate::test_temp_dir().expect("tempdir");
    let workspace = tmp.path().join("ws");
    std::fs::create_dir_all(workspace.join(".codemason")).expect("create .codemason");

    let mut store =
        codemason_agent::team::TeamStore::create(team_name, "old-lead", &workspace, project_local)
            .expect("create team");
    // Give the team one member so adoption / plan logic has something to act on.
    //
    // The member starts `Working`: nothing is spawning a freshly created team,
    // and `Spawning` has no edge to the parked or shutdown statuses (FR-003), so
    // a `Spawning` fixture would make `suspend_teammate` / `shutdown_teammate`
    // tests assert against fixture state instead of the behaviour under test.
    let mut member = codemason_agent::team::TeamMember::new("alice", "tm-001", "general");
    member.status = codemason_agent::team::config::MemberStatus::Working;
    store.add_member(member).expect("add member");
    let team_dir = store.dir.clone();
    drop(store);

    let processor = stub_processor(bus.clone());
    let manager = TeamManager::into_arc(TeamManager::new(
        team_name,
        lead_session,
        team_dir,
        processor,
        bus.clone(),
    ));
    // Nothing spawned this member, so it has no handle; register one so a test
    // that needs a live (or a returned) agent loop has somewhere to record it.
    manager.register_handle_for_test("tm-001");
    (manager, tmp, bus)
}

/// A `TeamManager` over an **existing** team directory.
///
/// [`team_manager`] always creates its own team, which is the wrong fixture when
/// a test needs the cached (`TeamManager`) and uncached (`TaskStore`) claim paths
/// to read one `tasks.json`: both halves must resolve the same directory. This
/// builds the manager over `team_dir` and adds nothing to it, so the caller's
/// fixture is the only state the manager sees. The returned `TempDir` is only a
/// placeholder workspace root and must be kept alive beside the manager's own.
#[allow(dead_code)]
pub fn team_manager_for(team_dir: &std::path::Path) -> (Arc<TeamManager>, TempDir, Arc<EventBus>) {
    let bus = Arc::new(EventBus::new(256));
    let tmp = crate::test_temp_dir().expect("tempdir");
    let processor = stub_processor(bus.clone());
    let name = codemason_agent::team::TeamStore::load(team_dir)
        .map(|store| store.config.name.clone())
        .unwrap_or_else(|_| "team".to_string());
    let manager = TeamManager::into_arc(TeamManager::new(
        name,
        "lead-session",
        team_dir.to_path_buf(),
        processor,
        bus.clone(),
    ));
    (manager, tmp, bus)
}

/// Write an executable quality-gate hook into `dir` that prints `needs work`
/// and exits 2 (the block/feedback protocol), returning the command string a
/// hook entry should carry.
///
/// `run_hook` execs the command directly with no shell, so the fixture is a
/// `#!/bin/sh` script on unix and an equivalent `gate.cmd` batch file on
/// Windows. The returned path uses `/` separators and is resolved past 8.3
/// short names, because `validate_hook_command` rejects `\` and `~`.
///
/// `#[allow(dead_code)]`: see [`team_manager`].
#[allow(dead_code)]
pub fn write_exit2_gate(dir: &std::path::Path) -> String {
    #[cfg(unix)]
    let script = {
        use std::os::unix::fs::PermissionsExt;
        let script = dir.join("gate.sh");
        std::fs::write(&script, "#!/bin/sh\necho needs work\nexit 2\n").expect("write script");
        let mut perms = std::fs::metadata(&script).expect("meta").permissions();
        perms.set_mode(0o755);
        std::fs::set_permissions(&script, perms).expect("chmod");
        script
    };
    #[cfg(windows)]
    let script = {
        let script = dir.join("gate.cmd");
        std::fs::write(&script, "@echo needs work\r\n@exit /b 2\r\n").expect("write script");
        dunce::canonicalize(&script).expect("canonicalize script")
    };
    script.to_str().expect("utf8").replace('\\', "/")
}

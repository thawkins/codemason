//! Shared [`AppState`] fixture for the `codemason-server` integration tests.
//!
//! Every server test that drives the axum router in process needs the same
//! in-memory storage, event bus, session manager and `SessionProcessor`. Before
//! this module existed each of the seven test files carried its own
//! ~64-line copy of `test_state()`, so a field added to `AppState` or
//! `SessionProcessor` had to be threaded through seven separate places.
//!
//! This module is declared once in `tests/all.rs`, so every child test module
//! reaches it as `crate::support::...`. Call sites that need a non-default
//! value (a config with scheduled jobs, a bigger event-bus capacity, a
//! test-owned research root) adjust the returned state rather than copying the
//! constructor:
//!
//! ```ignore
//! let mut state = crate::support::test_state("token");
//! *state.config.write().await = crate::support::config_with_jobs();
//! ```
//!
//! The scheduled jobs come from the engine's config, not from `state.config`;
//! a test that needs jobs replaces `state.job_engine` (see [`job_engine`]).

#![allow(dead_code)]

pub mod research;

use std::collections::HashMap;
use std::sync::Arc;

use codemason_agent::Config;
use codemason_agent::event::EventBus;
use codemason_agent::permission::PermissionChecker;
use codemason_agent::provider::ProviderRegistry;
use codemason_agent::scheduled::{ConfigSource, JobEngine, service_config};
use codemason_agent::session::SessionManager;
use codemason_agent::session::processor::SessionProcessor;
use codemason_agent::storage::Storage;
use codemason_agent::tool::ToolRegistry;
use codemason_server::routes::AppState;

/// The engine of a server that was started with `config`, for a state with
/// `processor`. Its launch folder is the crate's folder.
#[must_use]
pub fn job_engine(processor: &Arc<SessionProcessor>, config: &Config) -> Arc<JobEngine> {
    JobEngine::new(
        Arc::clone(processor),
        ConfigSource::Fixed(service_config(config)),
        env!("CARGO_MANIFEST_DIR").into(),
    )
}

/// Build a minimal [`AppState`] suitable for driving the router in process.
///
/// The storage is in memory, the provider and tool registries are empty, and
/// the research vault root is a private directory under `target/temp/`, so a
/// test run never rewrites the checked-in research tree.
///
/// # Arguments
///
/// * `token` - the bearer token the returned state will accept.
///
/// # Returns
///
/// A ready-to-use [`AppState`]. Its `config` is [`Config::default()`]; a test
/// that needs a different configuration writes the lock before building the
/// router (see the module docs).
#[must_use]
pub fn test_state(token: &str) -> AppState {
    test_state_with_providers(token, ProviderRegistry::new())
}

/// [`test_state`] with `providers`. The state shares its processor with its job
/// engine from the start, so they cannot be put in later.
#[must_use]
pub fn test_state_with_providers(token: &str, providers: ProviderRegistry) -> AppState {
    let storage = Arc::new(Storage::open_in_memory().expect("in-memory storage"));
    let event_bus = Arc::new(EventBus::new(16));
    let session_manager = Arc::new(SessionManager::new(storage.clone(), event_bus.clone()));
    let processor = Arc::new(SessionProcessor {
        session_manager,
        provider_registry: Arc::new(providers),
        tool_registry: Arc::new(ToolRegistry::new()),
        permission_checker: Arc::new(parking_lot::RwLock::new(PermissionChecker::new(vec![]))),
        event_bus: event_bus.clone(),
        agent_manager: std::sync::OnceLock::new(),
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
        stream_config: Default::default(),
        extraction_engine: std::sync::OnceLock::new(),
        auto_approve: false,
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
        bg_service: std::sync::OnceLock::new(),
    });
    AppState {
        event_bus,
        config: Arc::new(tokio::sync::RwLock::new(Config::default())),
        storage,
        job_engine: job_engine(&processor, &Config::default()),
        session_processor: processor,
        auth_token: token.to_string(),
        rate_limiter: Arc::new(tokio::sync::Mutex::new(HashMap::new())),
        coordinator: None,
        research_runs: Arc::new(tokio::sync::Mutex::new(HashMap::new())),
        research_finished: Arc::new(tokio::sync::Mutex::new(
            codemason_server::routes::research::FinishedRuns::new(),
        )),
        research_root: std::sync::Arc::new(crate::research_sandbox::isolated_research_root()),
        // A sibling of the per-test research root, under `target/temp/`.
        worktree_root: std::sync::Arc::new(
            crate::research_sandbox::isolated_research_root().join("../worktrees"),
        ),
    }
}

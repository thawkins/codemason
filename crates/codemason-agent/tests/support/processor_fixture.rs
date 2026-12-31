//! A shared `SessionProcessor` for the agent tests.
//!
//! `SessionProcessor` has ~40 fields and the agent tests each rebuilt the same
//! literal, so a new field meant editing every copy. The copies differed only
//! in the parts this builder takes as arguments; the rest start empty. A test
//! that needs a different `stream_config` or `auto_approve` sets the field on
//! the returned value (the fields are public).

// Each test file includes this module and uses only part of it.
#![allow(dead_code)]

use std::collections::HashMap;
use std::sync::Arc;

use codemason_agent::event::EventBus;
use codemason_agent::permission::PermissionChecker;
use codemason_agent::provider::ProviderRegistry;
use codemason_agent::session::SessionManager;
use codemason_agent::session::processor::{CachedConfig, SessionProcessor};
use codemason_agent::tool::ToolRegistry;
use codemason_config::Config as CodemasonConfig;

/// A `SessionProcessor` built from the parts a test controls.
///
/// # Arguments
///
/// * `session_manager` - the sessions the processor reads and writes.
/// * `provider_registry` - the providers (usually a scripted mock).
/// * `tool_registry` - the tools the model may call.
/// * `permission_checker` - the permission rules applied to tool calls.
/// * `event_bus` - the bus the processor publishes on.
/// * `config` - `Some` pins this config in the processor's config cache;
///   `None` leaves the cache empty so the processor loads config itself.
///
/// # Returns
///
/// The processor, with default `stream_config`, `auto_approve` off, and every
/// cache, registry and loop map empty.
pub fn processor(
    session_manager: Arc<SessionManager>,
    provider_registry: Arc<ProviderRegistry>,
    tool_registry: Arc<ToolRegistry>,
    permission_checker: Arc<parking_lot::RwLock<PermissionChecker>>,
    event_bus: Arc<EventBus>,
    config: Option<CodemasonConfig>,
) -> SessionProcessor {
    crate::pin_catalog();
    SessionProcessor {
        session_manager,
        provider_registry,
        tool_registry,
        permission_checker,
        event_bus,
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
        active_spec: tokio::sync::RwLock::new(None),
        spec_manager: std::sync::OnceLock::new(),
        cached_tool_definitions: parking_lot::RwLock::new(None),
        cached_tool_names: parking_lot::RwLock::new(None),
        cached_tool_definition_bytes: parking_lot::RwLock::new(None),
        llm_client_cache: parking_lot::RwLock::new(HashMap::new()),
        cached_config: parking_lot::Mutex::new(config.map(|config| CachedConfig {
            config: Arc::new(config),
            file_mtimes: Vec::new(),
            env_overrides_present: false,
            load_error: None,
        })),
        team_context_cache: Arc::new(parking_lot::RwLock::new(HashMap::new())),
        tool_repeat_guard: Arc::new(parking_lot::Mutex::new(HashMap::new())),
        extraction_engine: std::sync::OnceLock::new(),
        stream_config: codemason_agent::StreamConfig::default(),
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
    }
}

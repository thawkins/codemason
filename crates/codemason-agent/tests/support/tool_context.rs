//! A shared `ToolContext` for the Auto-fix tool tests.
//!
//! `ToolContext` has ~28 fields and the Auto-fix tool tests each rebuilt the
//! same literal, so a new field meant editing every copy. This is the one
//! builder they share: a context with a storage handle, an event bus and the
//! default registry, and nothing else set (no model, no provider, no team).

// Each test file includes this module and uses only part of it.
#![allow(dead_code)]

use std::path::PathBuf;
use std::sync::Arc;

use codemason_agent::event::EventBus;
use codemason_agent::tool::ToolContext;
use codemason_storage::Storage;

/// A `ToolContext` over `storage`, for session `session_id`, working in
/// `working_dir`.
///
/// # Arguments
///
/// * `storage` - the database the tool reads and writes.
/// * `session_id` - the calling session's id.
/// * `working_dir` - the directory the tool treats as the session's own.
///
/// # Returns
///
/// The context: an event bus, the default tool registry and a canonical-path
/// cache; no model, provider, team, code index or spec manager.
pub fn tool_context(storage: Arc<Storage>, session_id: &str, working_dir: PathBuf) -> ToolContext {
    ToolContext {
        session_id: session_id.to_string(),
        working_dir,
        event_bus: Arc::new(EventBus::new(16)),
        storage: Some(storage),
        agent_manager: None,
        active_model: None,
        provider_registry: None,
        team_context: None,
        team_manager: None,
        code_index: None,
        bg_service: None,
        spec_manager: None,
        active_spec_id: None,
        config: None,
        allowed_roots: Vec::new(),
        read_timestamps: Arc::new(std::sync::RwLock::new(std::collections::HashMap::new())),
        cached_team_dir: Arc::new(std::sync::Mutex::new(None)),
        agent_role: codemason_agent::agent::AgentRole::Standard,
        user_input_pending: None,
        permission_checker: None,
        tool_registry: ToolContext::default_tool_registry(),
        canonical_cache: Arc::new(codemason_tools_core::CanonicalPathCache::new()),
    }
}

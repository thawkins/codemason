//! Agreement between the lazy-load reporting surfaces (spec `metatoolspec`
//! FR-018, task T-019): `/tools lazy show`, the Context panel and `tool_info`
//! report the same advertised / deferred / loaded counts, all read from the
//! session's adopted set.

#![allow(unsafe_code)]
// The isolation harness holds a process-global mutex across the async test body.
#![allow(clippy::await_holding_lock)]

use std::sync::Arc;

use codemason_agent::agent::AgentRole;
use codemason_agent::event::EventBus;
use codemason_agent::session::history::estimate_tool_definition_bytes;
use codemason_agent::tool::{ToolContext, ToolRegistry};
use codemason_app_core::app::App;
use codemason_app_core::context_items::bytes_to_tokens;
use codemason_app_core::status_text;

#[path = "slash_support/mod.rs"]
mod slash_support;
mod support;

use slash_support::{app_with_session, enter_project, last_message};

/// Restores the process-wide lazy mode to `off` when dropped.
struct LazyModeReset;

impl Drop for LazyModeReset {
    fn drop(&mut self) {
        codemason_config::tools_lazy_load::set_mode(codemason_config::LazyLoadMode::Off);
    }
}

/// A minimal [`ToolContext`] over the app's registry for the session.
fn tool_context(session_id: &str, registry: Arc<ToolRegistry>) -> ToolContext {
    ToolContext {
        session_id: session_id.to_string(),
        working_dir: std::path::PathBuf::from("target/temp"),
        event_bus: Arc::new(EventBus::new(16)),
        storage: None,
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
        agent_role: AgentRole::Standard,
        user_input_pending: None,
        permission_checker: None,
        canonical_cache: Arc::new(codemason_tools_core::CanonicalPathCache::new()),
        tool_registry: registry,
    }
}

/// Pin the app's cwd to a scratch directory so the snapshot reads no checkout
/// files.
fn pin_scratch_cwd(app: &mut App) {
    let scratch = std::path::Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("../../target/temp/test_lazy_surfaces")
        .join(std::process::id().to_string());
    std::fs::create_dir_all(&scratch).expect("scratch dir");
    app.cwd_path = scratch;
}

#[tokio::test]
async fn test_show_context_panel_and_tool_info_report_the_same_counts() {
    let (_g, _e, _t) = enter_project(r#"{ "defaultAgent": "general" }"#);
    let mut app = app_with_session();
    let _reset = LazyModeReset;
    pin_scratch_cwd(&mut app);

    // Start a lazy epoch, then load one bundle into the adopted set.
    app.execute_slash_command("/tools lazy on").await;
    let session_id = app.session.session_id.clone().expect("session id");
    let web = app
        .session_processor
        .adopted_sets()
        .get(&session_id)
        .expect("the mode change started an epoch")
        .catalogue()
        .get("web")
        .expect("web bundle")
        .tools
        .clone();
    let added = app
        .session_processor
        .adopted_sets()
        .append(&session_id, "web", web)
        .expect("the session has a set");
    assert!(!added.is_empty(), "the web bundle loaded some tools");
    let accounting = app
        .session_processor
        .adopted_sets()
        .get(&session_id)
        .expect("adopted set")
        .accounting();
    assert_eq!(accounting.loaded, added.len());

    // The Context panel snapshot.
    let snapshot = app.context_partition_snapshot();
    assert_eq!(snapshot.tool_advertised_count, accounting.advertised);
    assert_eq!(snapshot.tool_deferred_count, accounting.deferred);
    assert_eq!(snapshot.tool_loaded_count, accounting.loaded);

    // `tool_info`.
    let registry = app.session_processor.tool_registry.clone();
    let tool = registry.get("tool_info").expect("tool_info registered");
    let output = tool
        .execute(
            serde_json::json!({}),
            &tool_context(&session_id, registry.clone()),
        )
        .await
        .expect("tool_info runs");
    let parsed: serde_json::Value =
        serde_json::from_str(&output.content).expect("tool_info returns JSON");
    assert_eq!(
        parsed["advertised"].as_u64().expect("advertised") as usize,
        accounting.advertised
    );
    assert_eq!(
        parsed["deferred"].as_u64().expect("deferred") as usize,
        accounting.deferred
    );
    assert_eq!(
        parsed["loaded"].as_u64().expect("loaded") as usize,
        accounting.loaded
    );

    // `/tools lazy show` names the same figures.
    app.execute_slash_command("/tools lazy show").await;
    assert_eq!(app.status, status_text::TOOLS_LAZY_SHOW);
    let text = last_message(&app);
    assert!(
        text.contains(&format!("{} advertised", accounting.advertised)),
        "show reports the advertised count: {text}"
    );
    assert!(
        text.contains(&format!("{} loaded", accounting.loaded)),
        "show reports the loaded count: {text}"
    );
    assert!(
        text.contains(&format!("{} deferred", accounting.deferred)),
        "show reports the deferred count: {text}"
    );
}

#[tokio::test]
async fn test_context_panel_before_the_first_request_counts_the_deferred_tools() {
    let (_g, _e, _t) = enter_project(r#"{ "defaultAgent": "general" }"#);
    let mut app = app_with_session();
    let _reset = LazyModeReset;
    pin_scratch_cwd(&mut app);
    let session_id = app.session.session_id.clone().expect("session id");
    // Lazy loading is on and the session has sent no request yet, so it holds no
    // epoch (FR-016). The panel must still count the base set against the
    // deferred catalogue rather than reporting every registered tool advertised.
    codemason_config::tools_lazy_load::set_mode(codemason_config::LazyLoadMode::On);
    assert!(
        app.session_processor
            .adopted_sets()
            .get(&session_id)
            .is_none(),
        "the session has no stored epoch before its first request"
    );

    let snapshot = app.context_partition_snapshot();
    let registered = app.session_processor.tool_registry.definitions().len();
    assert!(
        snapshot.tool_deferred_count > 0,
        "lazy mode defers the bundle tools: {} advertised of {registered}",
        snapshot.tool_advertised_count
    );
    assert!(
        snapshot.tool_advertised_count < registered,
        "the base set is advertised, not the whole registry"
    );
    assert_eq!(
        snapshot.tool_loaded_count, 0,
        "nothing is loaded before the first request"
    );
    assert!(
        snapshot.tool_deferred_tokens > 0,
        "the deferred tools are priced"
    );
    assert!(
        app.tool_catalog_token_count()
            < bytes_to_tokens(estimate_tool_definition_bytes(
                &app.session_processor.tool_registry.definitions()
            ) as usize),
        "the tool partition counts the base set only"
    );
    assert!(
        app.session_processor
            .adopted_sets()
            .get(&session_id)
            .is_none(),
        "reading the panel installs no adopted set (FR-016)"
    );
}

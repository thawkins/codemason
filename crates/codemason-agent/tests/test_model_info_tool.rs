//! Integration tests for the `model_info` tool.

use codemason_agent::agent::ModelRef;
use codemason_agent::event::EventBus;
use codemason_agent::provider::create_default_registry;
use codemason_agent::tool::{ToolContext, create_default_registry as create_tool_registry};
use serde_json::json;
use std::path::PathBuf;
use std::sync::Arc;

fn base_ctx(active_model: Option<ModelRef>) -> ToolContext {
    ToolContext {
        session_id: "session-1".to_string(),
        working_dir: PathBuf::from("target/temp"),
        event_bus: Arc::new(EventBus::new(16)),
        storage: None,
        agent_manager: None,
        active_model,
        provider_registry: Some(Arc::new(create_default_registry())),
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

#[tokio::test]
async fn test_model_info_reports_router_metadata() {
    let registry = create_tool_registry();
    let tool = registry.get("model_info").expect("model_info registered");
    let ctx = base_ctx(Some(ModelRef {
        provider_id: "router".to_string(),
        model_id: "router".to_string(),
    }));

    let output = tool.execute(json!({}), &ctx).await.expect("execute ok");
    assert!(
        output.content.contains("Model Router"),
        "expected router provider name in output: {}",
        output.content
    );
    assert!(
        output
            .content
            .contains("router selects a concrete downstream"),
        "expected router note: {}",
        output.content
    );
    let meta = output.metadata.expect("metadata present");
    assert_eq!(meta["provider_id"], "router");
    assert_eq!(meta["model_id"], "router");
    assert!(meta["router"].is_object());
}

#[tokio::test]
async fn test_model_info_json_format_omits_markdown() {
    let registry = create_tool_registry();
    let tool = registry.get("model_info").expect("model_info registered");
    let ctx = base_ctx(Some(ModelRef {
        provider_id: "router".to_string(),
        model_id: "router".to_string(),
    }));

    let output = tool
        .execute(json!({"format": "json"}), &ctx)
        .await
        .expect("execute ok");
    assert!(
        !output.content.contains("## "),
        "json format should not contain markdown headings: {}",
        output.content
    );
    let parsed: serde_json::Value = serde_json::from_str(&output.content).expect("valid json");
    assert_eq!(parsed["provider_id"], "router");
}

#[tokio::test]
async fn test_model_info_reports_the_advertised_max_context_window() {
    let registry = create_tool_registry();
    let tool = registry.get("model_info").expect("model_info registered");
    // The openai_account fallback catalog carries the Codex runtime budget
    // (272,000) and the model's advertised maximum (872,000) separately.
    let ctx = base_ctx(Some(ModelRef {
        provider_id: "openai_account".to_string(),
        model_id: "gpt-6.3-astra".to_string(),
    }));

    let output = tool.execute(json!({}), &ctx).await.expect("execute ok");
    let meta = output.metadata.expect("metadata present");
    assert_eq!(
        meta["context_window"], 872_000,
        "model_info reports the model's advertised maximum"
    );
    assert!(
        output.content.contains("872000"),
        "the report shows the advertised maximum: {}",
        output.content
    );
}

#[tokio::test]
async fn test_model_info_errors_without_active_model() {
    let registry = create_tool_registry();
    let tool = registry.get("model_info").expect("model_info registered");
    let ctx = base_ctx(None);

    let err = tool
        .execute(json!({}), &ctx)
        .await
        .expect_err("should fail without active model");
    assert!(err.to_string().contains("No active model"));
}

#[tokio::test]
async fn test_model_info_unknown_provider_falls_back_gracefully() {
    let registry = create_tool_registry();
    let tool = registry.get("model_info").expect("model_info registered");
    let ctx = base_ctx(Some(ModelRef {
        provider_id: "nonexistent".to_string(),
        model_id: "unknown-model".to_string(),
    }));

    let output = tool.execute(json!({}), &ctx).await.expect("execute ok");
    assert!(output.content.contains("nonexistent"));
    assert!(output.content.contains("unknown-model"));
    let meta = output.metadata.expect("metadata present");
    assert_eq!(meta["provider_id"], "nonexistent");
    assert_eq!(meta["model_id"], "unknown-model");
}

//! Tests for the `session_search` tool.

use codemason_agent::event::EventBus;
use codemason_agent::storage::Storage;
use codemason_agent::tool::{Tool, ToolContext, session_search::SessionSearchTool};
use codemason_types::message::{Message, MessagePart, Role, ToolCallState, ToolCallStatus};
use serde_json::json;
use std::path::PathBuf;
use std::sync::Arc;

fn ctx_with_storage(storage: Arc<Storage>, session_id: &str) -> ToolContext {
    ToolContext {
        session_id: session_id.to_string(),
        working_dir: PathBuf::from("target/temp"),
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
        cached_team_dir: Arc::new(std::sync::Mutex::new(None)),
        agent_role: codemason_agent::agent::AgentRole::Standard,
        user_input_pending: None,
        permission_checker: None,
        tool_registry: ToolContext::default_tool_registry(),
        read_timestamps: Arc::new(std::sync::RwLock::new(std::collections::HashMap::new())),
        canonical_cache: std::sync::Arc::new(codemason_tools_core::CanonicalPathCache::new()),
    }
}

#[tokio::test]
async fn test_session_search_finds_messages_across_sessions() {
    let storage = Arc::new(Storage::open_in_memory().expect("storage"));
    storage.create_session("sess-a", "target/temp").unwrap();
    storage.create_session("sess-b", "target/temp").unwrap();
    storage
        .create_message(&Message::user_text("sess-a", "database migration plan"))
        .unwrap();
    storage
        .create_message(&Message::assistant_text(
            "sess-b",
            "the migration is complete",
        ))
        .unwrap();

    let tool = SessionSearchTool;
    let ctx = ctx_with_storage(storage, "current");
    let out = tool
        .execute(json!({"query": "migration", "limit": 10}), &ctx)
        .await
        .expect("execute");

    assert!(
        out.content.contains("sess-a"),
        "output should mention sess-a: {}",
        out.content
    );
    assert!(
        out.content.contains("sess-b"),
        "output should mention sess-b: {}",
        out.content
    );
    let meta = out.metadata.expect("metadata");
    assert_eq!(meta["result_count"], 2);
}

#[tokio::test]
async fn test_session_search_filters_by_session_id() {
    let storage = Arc::new(Storage::open_in_memory().expect("storage"));
    storage.create_session("sess-a", "target/temp").unwrap();
    storage.create_session("sess-b", "target/temp").unwrap();
    storage
        .create_message(&Message::user_text("sess-a", "database migration"))
        .unwrap();
    storage
        .create_message(&Message::assistant_text("sess-b", "migration done"))
        .unwrap();

    let tool = SessionSearchTool;
    let ctx = ctx_with_storage(storage, "current");
    let out = tool
        .execute(json!({"query": "migration", "session_id": "sess-a"}), &ctx)
        .await
        .expect("execute");

    assert!(out.content.contains("sess-a"));
    assert!(!out.content.contains("sess-b"));
}

#[tokio::test]
async fn test_session_search_filters_by_role() {
    let storage = Arc::new(Storage::open_in_memory().expect("storage"));
    storage.create_session("sess-a", "target/temp").unwrap();
    storage
        .create_message(&Message::user_text("sess-a", "migration question"))
        .unwrap();
    storage
        .create_message(&Message::assistant_text("sess-a", "migration answer"))
        .unwrap();

    let tool = SessionSearchTool;
    let ctx = ctx_with_storage(storage, "current");
    let out = tool
        .execute(json!({"query": "migration", "roles": ["user"]}), &ctx)
        .await
        .expect("execute");

    assert!(out.content.contains("user"));
    assert!(!out.content.contains("assistant"));
}

#[tokio::test]
async fn test_session_search_max_per_session() {
    let storage = Arc::new(Storage::open_in_memory().expect("storage"));
    storage.create_session("sess-a", "target/temp").unwrap();
    storage.create_session("sess-b", "target/temp").unwrap();
    storage
        .create_message(&Message::user_text("sess-a", "migration one"))
        .unwrap();
    storage
        .create_message(&Message::user_text("sess-a", "migration two"))
        .unwrap();
    storage
        .create_message(&Message::user_text("sess-b", "migration three"))
        .unwrap();

    let tool = SessionSearchTool;
    let ctx = ctx_with_storage(storage, "current");
    let out = tool
        .execute(
            json!({"query": "migration", "max_per_session": 1, "limit": 10}),
            &ctx,
        )
        .await
        .expect("execute");

    let meta = out.metadata.expect("metadata");
    assert_eq!(meta["result_count"], 2);
}

#[tokio::test]
async fn test_session_search_no_match() {
    let storage = Arc::new(Storage::open_in_memory().expect("storage"));
    storage.create_session("sess-a", "target/temp").unwrap();
    storage
        .create_message(&Message::user_text("sess-a", "hello"))
        .unwrap();

    let tool = SessionSearchTool;
    let ctx = ctx_with_storage(storage, "current");
    let out = tool
        .execute(json!({"query": "kubernetes"}), &ctx)
        .await
        .expect("execute");

    assert!(out.content.contains("No messages"));
    assert_eq!(out.metadata.expect("metadata")["result_count"], 0);
}

fn tool_call_message(session_id: &str, text: &str) -> Message {
    Message::new(
        session_id,
        Role::Assistant,
        vec![
            MessagePart::Text {
                text: text.to_string(),
            },
            MessagePart::ToolCall {
                tool: "Bash".to_string(),
                call_id: "call-1".to_string(),
                state: Box::new(ToolCallState {
                    status: ToolCallStatus::Completed,
                    input: json!({}),
                    output: None,
                    error: None,
                    duration_ms: None,
                }),
            },
        ],
    )
}

#[tokio::test]
async fn test_session_search_defaults_to_current_workspace() {
    let storage = Arc::new(Storage::open_in_memory().expect("storage"));
    storage
        .create_session("sess-here", "target/temp/here")
        .unwrap();
    storage
        .create_session("sess-other", "target/temp/other")
        .unwrap();
    storage
        .create_message(&Message::user_text("sess-here", "workspace migration here"))
        .unwrap();
    storage
        .create_message(&Message::user_text(
            "sess-other",
            "workspace migration elsewhere",
        ))
        .unwrap();

    let tool = SessionSearchTool;
    let mut ctx = ctx_with_storage(storage, "current");
    ctx.working_dir = PathBuf::from("target/temp/here");

    let out = tool
        .execute(json!({"query": "migration"}), &ctx)
        .await
        .expect("execute");
    let meta = out.metadata.expect("metadata");
    assert_eq!(
        meta["result_count"], 1,
        "default scope must be the current workspace: {}",
        out.content
    );
    assert!(out.content.contains("sess-here"));
    assert!(!out.content.contains("sess-other"));

    // An explicit workspace still searches that workspace.
    let out = tool
        .execute(
            json!({"query": "migration", "working_dir": "target/temp/other"}),
            &ctx,
        )
        .await
        .expect("execute explicit");
    assert_eq!(out.metadata.expect("metadata")["result_count"], 1);
    assert!(out.content.contains("sess-other"));
    assert!(!out.content.contains("sess-here"));
}

#[tokio::test]
async fn test_session_search_clamps_oversized_limit() {
    let storage = Arc::new(Storage::open_in_memory().expect("storage"));
    storage.create_session("sess-a", "target/temp").unwrap();
    for i in 0..205 {
        storage
            .create_message(&Message::user_text("sess-a", format!("needle item {i}")))
            .unwrap();
    }

    let tool = SessionSearchTool;
    let ctx = ctx_with_storage(storage, "current");
    let out = tool
        .execute(
            json!({"query": "needle", "limit": 18_446_744_073_709_551_615u64}),
            &ctx,
        )
        .await
        .expect("execute");
    assert_eq!(out.metadata.expect("metadata")["result_count"], 200);
}

#[tokio::test]
async fn test_session_search_explicit_compaction_role_is_returned() {
    let storage = Arc::new(Storage::open_in_memory().expect("storage"));
    storage.create_session("sess-a", "target/temp").unwrap();
    storage
        .create_message(&Message::new(
            "sess-a",
            Role::Compaction,
            vec![MessagePart::Text {
                text: "compaction summary zebra".to_string(),
            }],
        ))
        .unwrap();

    let tool = SessionSearchTool;
    let ctx = ctx_with_storage(storage, "current");
    let out = tool
        .execute(json!({"query": "zebra", "roles": ["compaction"]}), &ctx)
        .await
        .expect("execute");
    assert_eq!(out.metadata.expect("metadata")["result_count"], 1);
    assert!(
        out.content.contains("compaction"),
        "compaction row must be returned: {}",
        out.content
    );

    let out = tool
        .execute(json!({"query": "zebra"}), &ctx)
        .await
        .expect("execute default");
    assert_eq!(out.metadata.expect("metadata")["result_count"], 0);
}

#[tokio::test]
async fn test_session_search_filters_tool_rows_before_limit() {
    let storage = Arc::new(Storage::open_in_memory().expect("storage"));
    storage.create_session("sess-a", "target/temp").unwrap();
    for _ in 0..10 {
        let text = format!("filtneedle {}", "filtneedle ".repeat(20));
        storage
            .create_message(&tool_call_message("sess-a", &text))
            .unwrap();
    }
    storage
        .create_message(&Message::user_text("sess-a", "filtneedle plain"))
        .unwrap();

    let tool = SessionSearchTool;
    let ctx = ctx_with_storage(storage, "current");
    let out = tool
        .execute(
            json!({"query": "filtneedle", "limit": 1, "include_tools": false}),
            &ctx,
        )
        .await
        .expect("execute");
    assert_eq!(
        out.metadata.expect("metadata")["result_count"],
        1,
        "limit must apply after excluding tool rows: {}",
        out.content
    );
    assert!(out.content.contains("plain"));
}

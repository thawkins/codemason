//! The pictures in the result of an MCP tool.

use std::io::Cursor;
use std::net::SocketAddr;
use std::sync::Arc;

use axum::Json;
use axum::Router;
use axum::routing::post;
use base64::Engine as _;
use codemason_agent::mcp::McpClient;
use codemason_agent::tool::{McpToolWrapper, Tool, ToolContext, ToolOutput};
use codemason_config::{McpServerConfig, McpTransport};
use codemason_tools_core::tool_image::images_of;
use serde_json::{Value, json};
use tokio::sync::RwLock;

/// A PNG of that size, as MCP sends it.
fn picture(width: u32, height: u32) -> String {
    let mut bytes = Cursor::new(Vec::new());
    image::DynamicImage::new_rgb8(width, height)
        .write_to(&mut bytes, image::ImageFormat::Png)
        .unwrap();
    base64::engine::general_purpose::STANDARD.encode(bytes.into_inner())
}

fn image_block(data: &str) -> Value {
    json!({ "type": "image", "data": data, "mimeType": "image/png" })
}

/// What the tool `shot` of a server gives that answers each call with `result`.
async fn call(result: Value) -> ToolOutput {
    let answer = move |Json(request): Json<Value>| async move {
        let result = match request["method"].as_str() {
            Some("initialize") => json!({ "protocolVersion": "2024-11-05" }),
            Some("tools/list") => json!({ "tools": [
                { "name": "shot", "description": "", "inputSchema": { "type": "object" } }
            ] }),
            _ => result,
        };
        Json(json!({ "jsonrpc": "2.0", "id": request["id"], "result": result }))
    };
    let listener = tokio::net::TcpListener::bind(SocketAddr::from(([127, 0, 0, 1], 0)))
        .await
        .unwrap();
    let addr = listener.local_addr().unwrap();
    let router = Router::new().route("/mcp", post(answer));
    let server = tokio::spawn(async move { axum::serve(listener, router).await });
    let mut client = McpClient::new();
    let config = McpServerConfig {
        type_: McpTransport::Http,
        url: Some(format!("http://{addr}/mcp")),
        ..McpServerConfig::default()
    };
    client.connect("camera", config).await.unwrap();
    let client = Arc::new(RwLock::new(client));
    let tool = McpToolWrapper::new("camera", "shot", "", json!({}), client);
    let output = tool.execute(json!({}), &context()).await.unwrap();
    server.abort();
    output
}

fn context() -> ToolContext {
    ToolContext {
        session_id: "test".to_string(),
        working_dir: crate::test_temp_root(),
        event_bus: Arc::new(codemason_types::event::EventBus::new(16)),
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
        cached_team_dir: Arc::default(),
        agent_role: codemason_agent::agent::AgentRole::Standard,
        user_input_pending: None,
        permission_checker: None,
        tool_registry: ToolContext::default_tool_registry(),
        read_timestamps: Arc::default(),
        canonical_cache: Arc::new(codemason_tools_core::CanonicalPathCache::new()),
    }
}

#[tokio::test]
#[allow(clippy::await_holding_lock)] // the data folder must stay the same
async fn a_picture_is_taken_out_of_the_text() {
    let _lock = crate::global_env_lock();
    let data = picture(80, 60);
    let output = call(json!({
        "content": [{ "type": "text", "text": "here it is" }, image_block(&data)],
        "isError": false
    }))
    .await;
    assert!(output.content.contains("here it is"));
    assert!(output.content.contains("image/png, 80x60"));
    assert!(!output.content.contains(&data));
    let images = images_of(output.metadata.as_ref());
    assert_eq!(images.len(), 1);
    assert_eq!((images[0].width, images[0].height), (80, 60));
    // Hooks get the metadata, where there is any: the text must be in it.
    assert_eq!(output.metadata.unwrap()["content"], json!(output.content));
}

#[tokio::test]
async fn a_result_without_a_picture_is_unchanged() {
    let result = json!({
        "content": [{ "type": "text", "text": "called" }, { "type": "resource_link", "uri": "a:b" }],
        "isError": false
    });
    let output = call(result.clone()).await;
    assert_eq!(
        output.content,
        serde_json::to_string_pretty(&result).unwrap()
    );
    assert!(output.metadata.is_none());
}

#[tokio::test]
#[allow(clippy::await_holding_lock)]
async fn broken_data_becomes_a_note() {
    let _lock = crate::global_env_lock();
    let no_picture = base64::engine::general_purpose::STANDARD.encode("hello hello hello");
    for data in ["%%%", &no_picture] {
        let output = call(json!({ "content": [image_block(data)] })).await;
        assert!(output.content.contains("left out"), "{}", output.content);
        assert!(!output.content.contains(data));
        assert!(images_of(output.metadata.as_ref()).is_empty());
    }
}

#[tokio::test]
#[allow(clippy::await_holding_lock)]
async fn the_sixth_picture_becomes_a_note() {
    let _lock = crate::global_env_lock();
    let blocks: Vec<_> = (1..=6)
        .map(|side| image_block(&picture(side, side)))
        .collect();
    let output = call(json!({ "content": blocks })).await;
    let images = images_of(output.metadata.as_ref());
    let sides: Vec<_> = images.iter().map(|image| image.width).collect();
    assert_eq!(sides, [1, 2, 3, 4, 5]);
    assert_eq!(output.content.matches("left out").count(), 1);
}

//! MCP server notifications reach the client's notification sink (piegap
//! FR-003).
//!
//! The client used to connect with rmcp's no-op `()` handler, which dropped
//! every notification a server pushed. These tests run a python3 stdio
//! fixture that pushes three notifications after the handshake: one the
//! client must ignore (`notifications/progress`, which describes our own
//! calls) and two it must forward (a log message and a custom notification).
//! Fixture scripts live under the git-ignored `target/temp/` tree.

use std::path::PathBuf;
use std::time::Duration;

use codemason_agent::mcp::McpClient;
use codemason_agent::mcp::notify::{NotificationForwarder, notification_channel};
use codemason_agent::trigger::McpNotification;
use codemason_config::{McpServerConfig, McpTransport};
use tokio::sync::mpsc::Receiver;

/// Server id the fixture is registered under.
const SERVER_ID: &str = "pusher";

/// A minimal stdio MCP server that pushes three notifications once the client
/// has sent `notifications/initialized`.
const PUSHER: &str = r#"
import json
import sys

def send(message):
    sys.stdout.write(json.dumps(message) + "\n")
    sys.stdout.flush()

for line in sys.stdin:
    line = line.strip()
    if not line:
        continue
    message = json.loads(line)
    method = message.get("method")
    if "id" not in message:
        if method == "notifications/initialized":
            send({"jsonrpc": "2.0", "method": "notifications/progress",
                  "params": {"progressToken": 1, "progress": 1}})
            send({"jsonrpc": "2.0", "method": "notifications/message",
                  "params": {"level": "warning", "data": "disk almost full"}})
            send({"jsonrpc": "2.0", "method": "notifications/x-build",
                  "params": {"status": "green"}})
        continue
    if method == "initialize":
        result = {
            "protocolVersion": message["params"]["protocolVersion"],
            "capabilities": {"tools": {}, "logging": {}},
            "serverInfo": {"name": "pusher", "version": "1.0.0"},
        }
        send({"jsonrpc": "2.0", "id": message["id"], "result": result})
    elif method == "tools/list":
        send({"jsonrpc": "2.0", "id": message["id"], "result": {"tools": []}})
    else:
        send({"jsonrpc": "2.0", "id": message["id"],
              "error": {"code": -32601, "message": "no such method"}})
"#;

/// Write the fixture into the git-ignored scratch tree; returns its absolute
/// path (the child's cwd is not this crate's).
pub fn pusher_script() -> PathBuf {
    let dir = PathBuf::from(env!("CARGO_MANIFEST_DIR"))
        .join("../../target/temp/mcp-notify")
        .join(std::process::id().to_string());
    std::fs::create_dir_all(&dir).expect("create scratch dir");
    let path = dir.join("pusher.py");
    std::fs::write(&path, PUSHER).expect("write script");
    std::fs::canonicalize(&path).expect("canonicalize script")
}

/// The fixture's stdio config.
pub fn pusher_config() -> McpServerConfig {
    McpServerConfig {
        type_: McpTransport::Stdio,
        command: Some("python3".to_string()),
        args: vec![pusher_script().to_string_lossy().into_owned()],
        ..McpServerConfig::default()
    }
}

/// Receive the next notification, or `None` after `wait`.
async fn next(rx: &mut Receiver<McpNotification>, wait: Duration) -> Option<McpNotification> {
    tokio::time::timeout(wait, rx.recv()).await.ok().flatten()
}

/// Assert the two forwarded notifications arrive, in order, and nothing else.
async fn expect_forwarded(rx: &mut Receiver<McpNotification>) {
    let first = next(rx, Duration::from_secs(5))
        .await
        .expect("the log message is forwarded");
    assert_eq!(first.server_id, SERVER_ID);
    assert_eq!(first.method, "notifications/message");
    assert_eq!(first.params["data"], "disk almost full");
    let second = next(rx, Duration::from_secs(5))
        .await
        .expect("the custom notification is forwarded");
    assert_eq!(second.method, "notifications/x-build");
    assert_eq!(second.params["status"], "green");
    assert!(
        next(rx, Duration::from_millis(300)).await.is_none(),
        "progress is not forwarded"
    );
}

#[tokio::test]
async fn test_mcp_notify_forwards_message_and_custom() {
    let (sink, mut rx) = notification_channel();
    let mut client = McpClient::new();
    client.set_notification_sink(sink);
    Box::pin(client.connect(SERVER_ID, pusher_config()))
        .await
        .expect("connect");

    expect_forwarded(&mut rx).await;
    client.shutdown().await;
}

#[tokio::test]
async fn test_mcp_notify_without_sink_still_connects() {
    let mut client = McpClient::new();
    Box::pin(client.connect(SERVER_ID, pusher_config()))
        .await
        .expect("connect without a sink");
    assert!(client.list_tools_for_server(SERVER_ID).is_empty());
    client.shutdown().await;
}

#[tokio::test]
async fn test_mcp_notify_sink_drops_when_full() {
    let (sink, mut rx) = tokio::sync::mpsc::channel(1);
    let forwarder = NotificationForwarder::new(SERVER_ID, Some(sink));
    for n in 0..5 {
        forwarder.forward("notifications/x-build", serde_json::json!({ "n": n }));
    }
    let kept = tokio::time::timeout(Duration::from_secs(1), rx.recv())
        .await
        .ok()
        .flatten()
        .expect("the first one is queued");
    assert_eq!(kept.params["n"], 0);
    assert!(rx.try_recv().is_err(), "the rest were dropped, not queued");
}

#[tokio::test]
async fn test_mcp_notify_forwarding_survives_reconnect() {
    let (sink, mut rx) = notification_channel();
    let mut client = McpClient::new();
    client.set_notification_sink(sink);
    Box::pin(client.connect(SERVER_ID, pusher_config()))
        .await
        .expect("connect");
    expect_forwarded(&mut rx).await;
    client.disconnect(SERVER_ID).await.expect("disconnect");

    Box::pin(client.connect(SERVER_ID, pusher_config()))
        .await
        .expect("reconnect");
    expect_forwarded(&mut rx).await;
    client.shutdown().await;
}

#[path = "task_support/mod.rs"]
mod task_support;

#[test]
fn test_processor_receiver_taken_once() {
    let processor = task_support::test_processor();
    assert!(processor.take_mcp_notification_receiver().is_some());
    assert!(
        processor.take_mcp_notification_receiver().is_none(),
        "only one consumer may drain the queue"
    );
}

/// A project's own MCP client (spec MULTISESSION M8) forwards into the
/// processor's queue, like the launch project's shared client.
#[tokio::test]
async fn test_project_mcp_client_forwards_to_processor() {
    let processor = task_support::test_processor();
    let mut rx = processor
        .take_mcp_notification_receiver()
        .expect("receiver");
    let root = PathBuf::from(env!("CARGO_MANIFEST_DIR"))
        .join("../../target/temp/mcp-notify-project")
        .join(std::process::id().to_string());
    std::fs::create_dir_all(&root).expect("project root");
    let root = std::fs::canonicalize(root).expect("canonical root");

    let connected = processor
        .open_project_mcp(root.clone(), vec![(SERVER_ID.to_string(), pusher_config())])
        .await;
    assert_eq!(connected, 1);

    let first = next(&mut rx, Duration::from_secs(5))
        .await
        .expect("the project server's notification reaches the processor");
    assert_eq!(first.method, "notifications/message");
    processor.release_project_mcp(&root).await;
}

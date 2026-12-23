//! A job that `cdmn serve` starts as soon as it runs has the tools of the MCP
//! servers in the config, although those are still connecting then.
//!
//! The built binary runs in a folder of its own under `target/temp`. Its model
//! and its MCP server are a small HTTP server in this process.

use std::io::{BufRead, BufReader, Read, Write};
use std::net::{TcpListener, TcpStream};
use std::path::Path;
use std::process::{Child, Stdio};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use codemason_agent::storage::Storage;
use codemason_types::{JobSource, RunOutcome};
use serde_json::{Value, json};

/// Longer than a run takes on a busy machine, and shorter than the limit of the
/// test runner.
const PATIENCE: Duration = Duration::from_secs(90);

/// How long the MCP server takes to list its tools. The run would have asked
/// the model long before.
const MCP_DELAY: Duration = Duration::from_secs(3);

/// Bodies of the requests to the model, oldest first.
type ModelRequests = Arc<Mutex<Vec<Value>>>;

/// Starts the HTTP server for the model and the MCP server.
fn spawn_backend() -> (String, ModelRequests) {
    let listener = TcpListener::bind("127.0.0.1:0").expect("a port");
    let addr = listener.local_addr().expect("address");
    let requests = ModelRequests::default();
    let seen = Arc::clone(&requests);
    std::thread::spawn(move || {
        for stream in listener.incoming().flatten() {
            let seen = Arc::clone(&seen);
            std::thread::spawn(move || answer(stream, &seen));
        }
    });
    (format!("http://{addr}"), requests)
}

/// Answers the one request of a connection. A broken connection is ignored: the
/// client may give up on a probe.
fn answer(stream: TcpStream, seen: &ModelRequests) -> Option<()> {
    let mut reader = BufReader::new(stream.try_clone().ok()?);
    let mut line = String::new();
    reader.read_line(&mut line).ok()?;
    let path = line.split(' ').nth(1)?.to_string();
    let mut length = 0;
    loop {
        line.clear();
        reader.read_line(&mut line).ok()?;
        let header = line.trim().to_ascii_lowercase();
        if header.is_empty() {
            break;
        }
        if let Some(value) = header.strip_prefix("content-length:") {
            length = value.trim().parse().ok()?;
        }
    }
    let mut body = vec![0; length];
    reader.read_exact(&mut body).ok()?;
    let request: Value = serde_json::from_slice(&body).unwrap_or_default();
    let (kind, reply) = match path.as_str() {
        "/mcp" => mcp_reply(&request),
        "/v1/chat/completions" => {
            seen.lock().expect("requests").push(request);
            let chunk = json!({ "choices": [{ "index": 0, "finish_reason": "stop",
                "delta": { "role": "assistant", "content": "job done" } }] });
            (
                "text/event-stream",
                format!("data: {chunk}\n\ndata: [DONE]\n\n"),
            )
        }
        _ => ("application/json", r#"{"models":[]}"#.to_string()),
    };
    let status = if reply.is_empty() {
        "202 Accepted"
    } else {
        "200 OK"
    };
    let head = format!(
        "HTTP/1.1 {status}\r\ncontent-type: {kind}\r\nmcp-session-id: s\r\n\
         content-length: {}\r\nconnection: close\r\n\r\n",
        reply.len()
    );
    let mut stream = stream;
    stream.write_all(head.as_bytes()).ok()?;
    stream.write_all(reply.as_bytes()).ok()
}

/// An MCP server with one tool, `ping`, which it is slow to list.
fn mcp_reply(request: &Value) -> (&'static str, String) {
    let result = match request["method"].as_str().unwrap_or_default() {
        "initialize" => json!({ "protocolVersion": "2024-11-05" }),
        "tools/list" => {
            std::thread::sleep(MCP_DELAY);
            json!({ "tools": [{ "name": "ping", "description": "ping",
                "inputSchema": { "type": "object" } }] })
        }
        _ => return ("text/event-stream", String::new()),
    };
    let frame = json!({ "jsonrpc": "2.0", "id": request["id"], "result": result });
    (
        "text/event-stream",
        format!("event: message\ndata: {frame}\n\n"),
    )
}

/// A running server, killed when the test is done with it or panics.
struct Server(Child);

impl Drop for Server {
    fn drop(&mut self) {
        let _ = self.0.kill();
        let _ = self.0.wait();
    }
}

#[test]
fn a_job_started_with_the_server_has_its_mcp_tools() {
    let (backend, requests) = spawn_backend();
    let parent = Path::new(env!("CARGO_MANIFEST_DIR")).join("target/temp/serve-job-mcp");
    std::fs::create_dir_all(&parent).expect("scratch folder");
    let root = tempfile::tempdir_in(parent).expect("fixture folder");
    let root = root.path();
    for dir in ["home", "config/codemason", "data"] {
        std::fs::create_dir_all(root.join(dir)).expect("fixture folder");
    }
    let config = json!({
        "agent": { "general": { "model": "ollama/test-model" } },
        "mcp": { "slow": { "type": "http", "url": format!("{backend}/mcp") } },
        "automation": { "automations": [{
            "id": "launch",
            "agent": "general",
            "prompt": "p",
            "trigger": { "kind": "schedule", "schedule": "at 2020-01-01T00:00:00Z" }
        }] }
    });
    std::fs::write(
        root.join("config/codemason/codemason.json"),
        config.to_string(),
    )
    .expect("config file");
    let stderr = root.join("stderr.txt");
    let child = crate::bare_cdmn::bare_cdmn(root)
        .env("OLLAMA_HOST", &backend)
        .args(["serve", "--addr", "127.0.0.1:0"])
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(std::fs::File::create(&stderr).expect("stderr file"))
        .spawn()
        .expect("spawn cdmn serve");
    let server = Server(child);

    let storage = Storage::open(&root.join("config/codemason/codemason.db")).expect("database");
    let ended = || {
        let runs = storage
            .list_scheduled_runs(JobSource::Config, "launch", 10)
            .expect("runs");
        runs.into_iter().find(|run| run.is_terminal())
    };
    let deadline = Instant::now() + PATIENCE;
    let mut run = ended();
    while run.is_none() && Instant::now() < deadline {
        std::thread::sleep(Duration::from_millis(50));
        run = ended();
    }
    drop(server);

    let log = std::fs::read_to_string(&stderr).expect("stderr");
    let run = run.unwrap_or_else(|| panic!("the run did not end: {log}"));
    assert_eq!(run.outcome, Some(RunOutcome::Success), "{run:?}: {log}");
    let requests = requests.lock().expect("requests");
    let tools: Vec<&str> = requests[0]["tools"]
        .as_array()
        .expect("tools")
        .iter()
        .filter_map(|tool| tool["function"]["name"].as_str())
        .collect();
    assert!(tools.contains(&"mcp_slow_ping"), "{tools:?}");
}

//! A stdio MCP server's stderr is captured and drained, never inherited.
//!
//! MCP servers write to stderr routinely: a startup banner ("chrome-devtools-mcp
//! exposes content of the browser instance...", "gridcraft-cli: MCP server on
//! stdio"), a usage error, or the Node stack dump a launcher prints when its
//! teardown writes to a client that has already gone. Inherited, that output
//! lands in the middle of codemason's own console output, where it is noise
//! rather than a diagnostic; so `mcp::connect_inner` spawns the child with a
//! *piped* stderr and drains it to the log at `debug`.
//!
//! Four properties are pinned here, because each is a way that change can fail:
//!
//! * **captured** - the bytes reach the log as `MCP server stderr [...]: ...`, so
//!   a server that will not start is still diagnosable with `--log-level debug`.
//!   This fails outright if the child inherits stderr: no pipe, no stderr
//!   handle, no captured line.
//! * **drained** - the server writes 256 KiB to stderr *before* it answers
//!   `initialize`. A pipe holds 64 KiB, so a child spawned with
//!   `Stdio::piped()` and nobody reading blocks in that write and never answers
//!   the handshake; the connect then fails on its bounded timeout. That is the
//!   deadlock a "silence it" fix that only pipes stderr would introduce.
//! * **redacted** - a startup or authentication failure routinely prints a
//!   bearer token, so the captured text goes through `redact_secrets` first.
//!   The token used is longer than one 4 KiB read, so it cannot arrive whole:
//!   it is only redactable if the drain buffers a line to completion (or
//!   carries a tail across a forced flush) instead of logging each read.
//! * **attributed** - the server id is in the rendered message, not only in a
//!   field, because the GUI log panel's visitor keeps only the message.

use std::path::PathBuf;
use std::sync::{Arc, Mutex};

use codemason_agent::mcp::McpClient;
use codemason_config::{McpServerConfig, McpTransport};
use tracing_subscriber::layer::SubscriberExt as _;

/// Server name registered for the fixture, which the log line must name.
const SERVER_ID: &str = "stderr-writer";

/// Text the script writes to stderr, so the capture can be identified.
const MARKER: &str = "CODEMASON-MCP-STDERR-MARKER";

/// The secret the script prints, which must never reach the log verbatim.
///
/// Long enough (7600 bytes, well over the 4 KiB read size and the 4 KiB carried
/// tail) that no single read can contain it.
const BEARER_SECRET_PIECE: &str = "CODEMASONFAKETOKEN";
const BEARER_SECRET_REPEATS: usize = 400;

/// A minimal MCP stdio server that floods stderr before serving.
///
/// The flood is deliberate and comes first: it must be written before the
/// handshake is answered, or it proves nothing about the drain. The secret's
/// piece and repeat count are substituted in so this source and the assertion
/// cannot drift apart.
const STDERR_WRITER: &str = r#"
import json
import sys

sys.stderr.write("CODEMASON-MCP-STDERR-MARKER " + "x" * (256 * 1024) + "\n")
sys.stderr.write("Authorization: Bearer " + "SECRET_PIECE" * SECRET_REPEATS + "\n")
sys.stderr.flush()

for line in sys.stdin:
    line = line.strip()
    if not line:
        continue
    message = json.loads(line)
    if "id" not in message:
        continue  # a notification needs no reply
    method = message.get("method")
    if method == "initialize":
        result = {
            "protocolVersion": message["params"]["protocolVersion"],
            "capabilities": {"tools": {}},
            "serverInfo": {"name": "stderr-writer", "version": "1.0.0"},
        }
        reply = {"jsonrpc": "2.0", "id": message["id"], "result": result}
    elif method == "tools/list":
        reply = {"jsonrpc": "2.0", "id": message["id"], "result": {"tools": []}}
    else:
        reply = {"jsonrpc": "2.0", "id": message["id"],
                 "error": {"code": -32601, "message": "no such method"}}
    sys.stdout.write(json.dumps(reply) + "\n")
    sys.stdout.flush()
"#;

/// The fixture's source with the secret's piece and repeat count filled in.
fn stderr_writer_script() -> String {
    STDERR_WRITER
        .replace("SECRET_PIECE", BEARER_SECRET_PIECE)
        .replace("SECRET_REPEATS", &BEARER_SECRET_REPEATS.to_string())
}

/// Write `body` into the git-ignored scratch tree and return its absolute path.
///
/// The child runs with the session working directory as its cwd, so the script
/// path handed to `python3` must be absolute. Nothing is written inside the
/// repository: `target/temp/` is ignored, the same convention the other MCP
/// script fixtures use.
fn write_script(name: &str, body: &str) -> PathBuf {
    let dir = PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../../target/temp/mcp-stdio-stderr");
    std::fs::create_dir_all(&dir).expect("create scratch dir");
    let path = dir.join(name);
    std::fs::write(&path, body).expect("write script");
    std::fs::canonicalize(&path).expect("canonicalize script")
}

/// Collects the rendered fields of every event emitted while it is installed.
struct CaptureLayer {
    events: Arc<Mutex<Vec<String>>>,
}

impl<S: tracing::Subscriber> tracing_subscriber::Layer<S> for CaptureLayer {
    fn on_event(
        &self,
        event: &tracing::Event<'_>,
        _ctx: tracing_subscriber::layer::Context<'_, S>,
    ) {
        let mut visitor = FieldVisitor { out: String::new() };
        event.record(&mut visitor);
        if let Ok(mut guard) = self.events.lock() {
            guard.push(visitor.out);
        }
    }
}

/// Renders an event's fields, message included, into one line.
struct FieldVisitor {
    out: String,
}

impl tracing::field::Visit for FieldVisitor {
    fn record_str(&mut self, field: &tracing::field::Field, value: &str) {
        self.out.push_str(&format!(" {}={value}", field.name()));
    }

    fn record_debug(&mut self, field: &tracing::field::Field, value: &dyn std::fmt::Debug) {
        self.out.push_str(&format!(" {}={value:?}", field.name()));
    }
}

/// Runs `body` with a scoped subscriber installed, returning its value and the
/// lines every event emitted meanwhile produced.
///
/// `tracing::subscriber::with_default` cannot carry an `.await` (the guard is
/// not `Send`), so the subscriber is installed as the thread default and dropped
/// after the future resolves. `#[tokio::test]` runs a current-thread runtime, so
/// the drain task this test exercises is polled on that same thread and sees the
/// default. The body receives the shared event buffer so it can wait for output
/// the drain produces after the handshake. Only the lines naming the captured
/// stderr are read, so unrelated events are harmless.
async fn with_event_capture<F, Fut, T>(body: F) -> (T, Vec<String>)
where
    F: FnOnce(Arc<Mutex<Vec<String>>>) -> Fut,
    Fut: std::future::Future<Output = T>,
{
    let events: Arc<Mutex<Vec<String>>> = Arc::new(Mutex::new(Vec::new()));
    let subscriber = tracing_subscriber::registry().with(CaptureLayer {
        events: Arc::clone(&events),
    });
    let guard = tracing::subscriber::set_default(subscriber);
    let value = body(Arc::clone(&events)).await;
    drop(guard);
    let lines = events.lock().map(|guard| guard.clone()).unwrap_or_default();
    (value, lines)
}

/// Wait, bounded, until the drain has flushed the redacted secret line.
///
/// The secret is written *after* 256 KiB of marker text, so it is not
/// necessarily read by the time `connect` returns; the child's exit ends its
/// stderr at EOF and the drain then flushes what is left. Polling rather than
/// sleeping a fixed period keeps the test from passing on a slow machine by
/// accident and failing on a fast one.
async fn await_secret_flushed(events: &Arc<Mutex<Vec<String>>>) {
    let deadline = tokio::time::Instant::now() + std::time::Duration::from_secs(10);
    loop {
        let seen = events
            .lock()
            .map(|guard| guard.iter().any(|line| line.contains("[REDACTED]")))
            .unwrap_or(false);
        if seen || tokio::time::Instant::now() >= deadline {
            return;
        }
        tokio::time::sleep(std::time::Duration::from_millis(20)).await;
    }
}

/// A stdio server's stderr is piped, drained, redacted and logged against its
/// server - and its handshake still completes while 256 KiB of it is in flight.
#[tokio::test]
async fn test_mcp_stdio_stderr_is_drained_into_the_log() {
    let script = write_script("stderr_writer.py", &stderr_writer_script());
    let config = McpServerConfig {
        type_: McpTransport::Stdio,
        command: Some("python3".to_string()),
        args: vec![script.to_string_lossy().into_owned()],
        ..McpServerConfig::default()
    };

    // Boxed: `connect` carries the whole client state inline, which clippy
    // flags as a large future in a test that only awaits it once.
    let (outcome, lines) = Box::pin(with_event_capture(|events| async move {
        let mut client = McpClient::new();
        let outcome = client.connect(SERVER_ID, config).await;
        // Dropping the client closes the child's stdin, so it exits and its
        // stderr reaches EOF; whatever the drain had not yet read is flushed.
        drop(client);
        await_secret_flushed(&events).await;
        outcome
    }))
    .await;

    // The handshake completing at all proves the drain: the script writes the
    // whole 256 KiB to stderr *before* it reads stdin, so an undrained 64 KiB
    // pipe would still be blocking it here.
    outcome.expect("a server whose stderr is being drained must still answer `initialize`");

    let captured = lines
        .iter()
        .filter(|line| line.contains("MCP server stderr"))
        .collect::<Vec<_>>();
    assert!(
        !captured.is_empty(),
        "the child's stderr must be captured into the log, not inherited; events seen: {lines:?}"
    );
    assert!(
        captured.iter().any(|line| line.contains(MARKER)),
        "the captured stderr must carry the server's own text; got {captured:?}"
    );

    // The id belongs in the rendered message, not only in a field: the GUI log
    // panel keeps only the message, so a field leaves several servers'
    // diagnostics indistinguishable there. The brackets are what distinguish the
    // message from the `server_id=` field the visitor also renders.
    let attributed = format!("[{SERVER_ID}]");
    assert!(
        captured.iter().all(|line| line.contains(&attributed)),
        "every captured line must name its server in the message; got {captured:?}"
    );

    // A credential is redacted even though it is longer than one read, so it can
    // only have been redacted as one buffered line.
    let secret = BEARER_SECRET_PIECE.repeat(BEARER_SECRET_REPEATS);
    assert!(
        !lines.iter().any(|line| line.contains(&secret)),
        "the server's bearer token must never reach the log verbatim"
    );
    assert!(
        captured.iter().any(|line| line.contains("[REDACTED]")),
        "the captured token must be visibly redacted; got {captured:?}"
    );
}

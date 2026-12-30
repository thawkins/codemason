//! The MCP servers of the launch config connect in the background: when their
//! tools are registered, and how a run of a scheduled job waits for them.
//!
//! The servers are local HTTP mocks, so nothing is spawned and nothing leaves
//! the machine.

#[path = "support/scheduled_fixture.rs"]
mod scheduled_fixture;

use std::net::SocketAddr;
use std::sync::Arc;
use std::time::{Duration, Instant};

use axum::Router;
use axum::response::IntoResponse;
use axum::routing::post;
use chrono::Utc;
use codemason_agent::mcp::McpClient;
use codemason_agent::scheduled::{ConfigSource, EngineTiming, JobEngine, StartError};
use codemason_agent::session::processor::SessionProcessor;
use codemason_agent::storage::Storage;
use codemason_config::{Config, ConfigJob, JobTrigger, McpServerConfig, McpTransport};
use codemason_storage::RunOwner;
use codemason_types::{JobSource, JobWorkflow, RunOutcome, ScheduledRun};
use serde_json::json;
use tokio::sync::{RwLock, Semaphore};

use scheduled_fixture::{
    Process, Script, UserConfig, config_with, definition, process, wait_until,
};

const TOOL: &str = "mcp_launch_ping";

/// Holds back the tool list of a mock server until a permit is added.
type Gate = Arc<Semaphore>;

/// An MCP server with the one tool `ping`. It lists it once `gate` is open.
async fn spawn_server(gate: Gate) -> McpServerConfig {
    let handler = move |body: String| {
        let gate = Arc::clone(&gate);
        async move {
            let request: serde_json::Value = serde_json::from_str(&body).unwrap_or_default();
            let result = match request["method"].as_str().unwrap_or_default() {
                "initialize" => json!({ "protocolVersion": "2024-11-05" }),
                "tools/list" => {
                    let _permit = gate.acquire().await.expect("gate");
                    json!({ "tools": [{ "name": "ping", "description": "ping",
                        "inputSchema": { "type": "object" } }] })
                }
                _ => return axum::http::StatusCode::ACCEPTED.into_response(),
            };
            let frame = json!({ "jsonrpc": "2.0", "id": request["id"], "result": result });
            (
                [
                    ("content-type", "text/event-stream"),
                    ("mcp-session-id", "launch"),
                ],
                format!("event: message\ndata: {frame}\n\n"),
            )
                .into_response()
        }
    };
    let router = Router::new().route("/mcp", post(handler));
    let listener = tokio::net::TcpListener::bind(SocketAddr::from(([127, 0, 0, 1], 0)))
        .await
        .expect("bind mock MCP server");
    let addr = listener.local_addr().expect("addr");
    tokio::spawn(async move {
        let _ = axum::serve(listener, router).await; // INTENTIONAL: test server lifetime
    });
    McpServerConfig {
        type_: McpTransport::Http,
        url: Some(format!("http://{addr}/mcp")),
        ..McpServerConfig::default()
    }
}

/// Connects `servers` as `cdmn` does when it starts.
async fn launch(
    processor: &Arc<SessionProcessor>,
    servers: Vec<(&str, McpServerConfig)>,
) -> Arc<RwLock<McpClient>> {
    let client = Arc::new(RwLock::new(McpClient::new()));
    processor.set_mcp_client(Arc::clone(&client)).await;
    let servers = servers
        .into_iter()
        .map(|(id, config)| (id.to_string(), config))
        .collect();
    processor.connect_launch_mcp_servers(Arc::clone(&client), servers);
    client
}

fn has_tool(processor: &SessionProcessor) -> bool {
    processor.tool_registry.get(TOOL).is_some()
}

/// A process with the job `job` in a folder of its own.
struct Fixture {
    process: Process,
    storage: Arc<Storage>,
    folder: tempfile::TempDir,
}

/// A process whose job is due since 2020.
fn fixture(script: &Script) -> Fixture {
    let mut job = definition("job");
    job.trigger = JobTrigger::Schedule {
        schedule: "at 2020-01-01T00:00:00Z".to_string(),
    };
    fixture_with(job, script)
}

/// A process whose job runs a workflow of one approval.
fn workflow_fixture() -> Fixture {
    let mut job = definition("job");
    job.prompt = String::new();
    job.workflow = Some(JobWorkflow {
        name: "flow".to_string(),
        inputs: std::collections::BTreeMap::new(),
    });
    let f = fixture_with(job, &Script::replying());
    let workflows = f.folder.path().join(".codemason").join("workflows");
    std::fs::create_dir_all(&workflows).expect("folder");
    let workflow = json!({
        "version": 1,
        "name": "flow",
        "steps": { "accept": { "type": "approval", "message": "Go on?" } },
        "links": [],
    });
    std::fs::write(workflows.join("flow.json"), workflow.to_string()).expect("write");
    f
}

fn fixture_with(job: ConfigJob, script: &Script) -> Fixture {
    let storage = Arc::new(Storage::open_in_memory().expect("in-memory storage"));
    let folder = crate::test_temp_dir().expect("tempdir");
    let process = process(
        Arc::clone(&storage),
        ConfigSource::Fixed(config_with(vec![job])),
        folder.path(),
        Some(script),
        Config::default(),
    );
    Fixture {
        process,
        storage,
        folder,
    }
}

impl Fixture {
    fn runs(&self) -> Vec<ScheduledRun> {
        self.storage
            .list_scheduled_runs(JobSource::Config, "job", 10)
            .expect("runs")
    }

    /// An engine that waits `mcp_wait` for the servers, which is longer than a
    /// run without a sign of life is left alone.
    fn impatient_engine(&self, mcp_wait: Duration) -> Arc<JobEngine> {
        let stale = Duration::from_millis(400);
        assert!(mcp_wait > stale);
        JobEngine::with_timing(
            Arc::clone(&self.process.processor),
            ConfigSource::Fixed(self.process.engine.config()),
            self.folder.path().to_path_buf(),
            EngineTiming {
                heartbeat: Duration::from_millis(50),
                stale,
                poll: Duration::from_millis(10),
                mcp_wait,
                ..EngineTiming::default()
            },
        )
    }

    /// Closes every run without a workflow run, also one that is alive.
    fn take_over(&self) -> usize {
        let now_ms = Utc::now().timestamp_millis();
        let owner = RunOwner {
            token: "second-owner",
            now_ms,
            stale_before_ms: now_ms + 60_000,
        };
        let taken = self.storage.interrupt_stale_scheduled_runs(owner);
        taken.expect("interrupt")
    }

    /// Closes the runs that were silent for `stale`, as another engine does.
    fn interrupt_silent_for(&self, stale: Duration) -> usize {
        let now_ms = Utc::now().timestamp_millis();
        let stale_ms = i64::try_from(stale.as_millis()).expect("a short time");
        self.storage
            .interrupt_stale_scheduled_runs(RunOwner {
                token: "second-owner",
                now_ms,
                stale_before_ms: now_ms - stale_ms,
            })
            .expect("interrupt")
    }
}

#[tokio::test]
async fn without_launch_servers_it_is_settled() {
    let f = fixture(&Script::replying());
    let settled = f.process.processor.mcp_launch.settled();
    tokio::time::timeout(Duration::from_secs(5), settled)
        .await
        .expect("settled at once");
}

#[tokio::test]
async fn each_server_has_its_tools_registered_when_it_is_connected() {
    let f = fixture(&Script::replying());
    let processor = &f.process.processor;
    let open = spawn_server(Arc::new(Semaphore::new(100))).await;
    let gate = Arc::new(Semaphore::new(0));
    let slow = spawn_server(Arc::clone(&gate)).await;
    let broken = McpServerConfig::default();
    let disabled = McpServerConfig {
        disabled: true,
        ..slow.clone()
    };

    let servers = vec![
        ("broken", broken),
        ("off", disabled),
        ("launch", open.clone()),
        ("slow", slow),
    ];
    let client = launch(processor, servers).await;

    wait_until("the first tool is registered", || has_tool(processor)).await;
    assert!(processor.tool_registry.get("mcp_slow_ping").is_none());
    let settled = processor.mcp_launch.settled();
    let early = tokio::time::timeout(Duration::from_millis(50), settled).await;
    assert!(early.is_err(), "one server is still connecting");

    gate.add_permits(100);
    processor.mcp_launch.settled().await;
    let tools = || {
        let mut names = processor.tool_registry.list();
        names.retain(|name| name.starts_with("mcp_") && name.ends_with("_ping"));
        names.sort();
        names
    };
    assert_eq!(tools(), [TOOL, "mcp_slow_ping"]);

    // What the app does on its events changes nothing.
    processor.try_register_mcp_tools();
    assert_eq!(tools(), [TOOL, "mcp_slow_ping"]);

    // Switched off, and on again.
    let mut guard = client.write().await;
    guard.disconnect("launch").await.expect("disconnect");
    drop(guard);
    processor.try_register_mcp_tools();
    assert_eq!(tools(), ["mcp_slow_ping"]);
    let mut guard = client.write().await;
    guard.connect("launch", open).await.expect("reconnect");
    drop(guard);
    processor.try_register_mcp_tools();
    assert_eq!(tools(), [TOOL, "mcp_slow_ping"]);
}

#[tokio::test]
async fn a_run_waits_for_the_tools_but_its_tick_does_not() {
    let script = Script::replying();
    let f = fixture(&script);
    let gate = Arc::new(Semaphore::new(0));
    let slow = spawn_server(Arc::clone(&gate)).await;
    launch(&f.process.processor, vec![("launch", slow)]).await;

    // Were the tick to wait, it would do so until the gate is open.
    f.process.engine.tick(Utc::now()).await;
    let by_webhook = f.process.engine.run_webhook("job", f.folder.path(), "");
    by_webhook.await.expect("webhook run");
    assert_eq!(f.runs().len(), 2);
    // Long enough for an agent that does not wait to ask the model.
    tokio::time::sleep(Duration::from_secs(3)).await;
    assert_eq!(script.requests(), [] as [String; 0], "no agent yet");

    gate.add_permits(100);
    wait_until("the runs end", || {
        f.runs().iter().all(ScheduledRun::is_terminal)
    })
    .await;
    for run in f.runs() {
        assert_eq!(run.outcome, Some(RunOutcome::Success), "{run:?}");
    }
    let offered = script.tools.lock().expect("tools").clone();
    assert_eq!(offered.len(), 2);
    for tools in offered {
        let count = tools.iter().filter(|name| *name == TOOL).count();
        assert_eq!(count, 1, "{tools:?}");
    }
}

#[tokio::test]
async fn a_server_that_never_answers_holds_a_run_only_for_the_limit() {
    let script = Script::replying();
    let f = fixture(&script);
    let silent = spawn_server(Arc::new(Semaphore::new(0))).await;
    launch(&f.process.processor, vec![("launch", silent)]).await;
    let limit = Duration::from_millis(1500);
    let engine = f.impatient_engine(limit);

    let since = Instant::now();
    let running = engine.run_by_name_to_end("job", f.folder.path());
    let watching = async {
        // The run shows that it is alive while it waits.
        tokio::time::sleep(Duration::from_millis(1200)).await;
        assert_eq!(f.interrupt_silent_for(Duration::from_secs(1)), 0);
        assert_eq!(script.requests(), [] as [String; 0], "still waiting");
    };
    let (finished, ()) = tokio::join!(running, watching);

    assert!(since.elapsed() >= limit);
    // The connection is given up only after 30 s.
    assert!(since.elapsed() < Duration::from_secs(20));
    let finished = finished.expect("run");
    assert_eq!(finished.run.outcome, Some(RunOutcome::Success));
    assert_eq!(script.requests().len(), 1);
    assert!(!has_tool(&f.process.processor));
}

#[tokio::test]
async fn a_run_lost_while_it_waits_starts_no_agent() {
    let script = Script::replying();
    let f = fixture(&script);
    let silent = spawn_server(Arc::new(Semaphore::new(0))).await;
    launch(&f.process.processor, vec![("launch", silent)]).await;
    let engine = f.impatient_engine(Duration::from_secs(15));

    let running = engine.run_by_name_to_end("job", f.folder.path());
    let taking_over = async {
        wait_until("the run is recorded", || !f.runs().is_empty()).await;
        tokio::time::sleep(Duration::from_millis(100)).await;
        // A negative silence closes a run that is alive.
        let now_ms = Utc::now().timestamp_millis();
        let owner = RunOwner {
            token: "second-owner",
            now_ms,
            stale_before_ms: now_ms + 60_000,
        };
        let taken = f.storage.interrupt_stale_scheduled_runs(owner);
        assert_eq!(taken.expect("interrupt"), 1);
    };
    let since = Instant::now();
    let (finished, ()) = tokio::join!(running, taking_over);

    assert!(
        since.elapsed() < Duration::from_secs(10),
        "it stops at once"
    );
    let run = finished.expect("run").run;
    assert_eq!(run.outcome, Some(RunOutcome::Error));
    assert_eq!(run.session_id, None);
    assert_eq!(script.requests(), [] as [String; 0]);
}

/// The run of a workflow is alive before there is a workflow run, and holds the
/// next webhook back.
#[tokio::test]
async fn a_workflow_waits_for_the_tools_and_holds_the_next_start() {
    let _user = UserConfig::new();
    let f = workflow_fixture();
    let gate = Arc::new(Semaphore::new(0));
    let slow = spawn_server(Arc::clone(&gate)).await;
    launch(&f.process.processor, vec![("launch", slow)]).await;
    let engine = f.impatient_engine(Duration::from_secs(20));
    let started = engine.run_webhook("job", f.folder.path(), "").await;
    let started = started.expect("it starts");

    // Longer than a silent run is left alone.
    tokio::time::sleep(Duration::from_millis(1500)).await;
    assert_eq!(f.interrupt_silent_for(Duration::from_secs(1)), 0);
    assert_eq!(f.storage.workflow_runs(10).expect("runs"), []);
    let second = engine.run_webhook("job", f.folder.path(), "").await;
    assert!(
        matches!(second, Err(StartError::AlreadyRunning(_))),
        "{second:?}"
    );

    gate.add_permits(100);
    wait_until("it waits for the approval", || {
        let runs = f.storage.workflow_runs(10).expect("runs");
        runs.iter().any(|run| run.status.as_str() == "waiting")
    })
    .await;
    let run = f.storage.get_scheduled_run(&started.id).expect("read");
    let run = run.expect("the run");
    assert!(
        run.workflow_run_id.is_some() && !run.is_terminal(),
        "{run:?}"
    );
}

#[tokio::test]
async fn a_workflow_whose_run_is_lost_while_it_waits_never_starts() {
    let _user = UserConfig::new();
    // Found by a heartbeat, and with none in time only by the link.
    for (heartbeat, connects) in [
        (Duration::from_millis(50), false),
        (Duration::from_secs(600), true),
    ] {
        let f = workflow_fixture();
        let gate = Arc::new(Semaphore::new(0));
        let slow = spawn_server(Arc::clone(&gate)).await;
        launch(&f.process.processor, vec![("launch", slow)]).await;
        let engine = JobEngine::with_timing(
            Arc::clone(&f.process.processor),
            ConfigSource::Fixed(f.process.engine.config()),
            f.folder.path().to_path_buf(),
            EngineTiming {
                heartbeat,
                ..EngineTiming::default()
            },
        );

        let running = engine.run_by_name_to_end("job", f.folder.path());
        let taking_over = async {
            wait_until("the run is recorded", || !f.runs().is_empty()).await;
            assert_eq!(f.take_over(), 1);
            if connects {
                gate.add_permits(100);
            }
        };
        let (finished, ()) = tokio::join!(running, taking_over);

        let run = finished.expect("run").run;
        assert_eq!(run.outcome, Some(RunOutcome::Error));
        let detail = run.detail.as_deref().unwrap_or_default();
        assert!(detail.contains("interrupted"), "{detail}");
        assert_eq!((run.workflow_run_id, run.session_id), (None, None));
        assert_eq!(f.storage.workflow_runs(10).expect("runs"), []);
        assert!(f.storage.list_sessions().expect("sessions").is_empty());
    }
}

/// A process that quits before there is a workflow run.
#[test]
fn a_workflow_whose_process_ends_while_it_waits_is_closed() {
    let _user = UserConfig::new();
    let runtime = || tokio::runtime::Runtime::new().expect("runtime");
    let first = runtime();
    let f = workflow_fixture();
    first.block_on(async {
        let silent = spawn_server(Arc::new(Semaphore::new(0))).await;
        launch(&f.process.processor, vec![("launch", silent)]).await;
        let started = f.process.engine.run_manual("job", f.folder.path()).await;
        started.expect("it starts");
    });
    first.shutdown_background();
    assert!(!f.runs()[0].is_terminal());

    runtime().block_on(async {
        let next = process(
            Arc::clone(&f.storage),
            ConfigSource::Fixed(f.process.engine.config()),
            f.folder.path(),
            None,
            Config::default(),
        );
        let mut started = Err(StartError::AlreadyRunning(String::new()));
        for _ in 0..1000 {
            started = next.engine.run_by_name_to_end("job", f.folder.path()).await;
            if !matches!(started, Err(StartError::AlreadyRunning(_))) {
                break;
            }
            tokio::time::sleep(Duration::from_millis(10)).await;
        }
        let run = started.expect("the next one starts").run;
        assert!(run.workflow_run_id.is_some(), "{run:?}");
        let runs = f.runs();
        assert_eq!(runs.len(), 2);
        assert_eq!(runs[1].outcome, Some(RunOutcome::Error));
        let detail = runs[1].detail.as_deref().unwrap_or_default();
        assert!(detail.contains("interrupted"), "{detail}");
    });
}

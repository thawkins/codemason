//! One process that runs workflows with a scripted model, shared by the tests
//! of the runner and of the dry run.

// Each test file includes this module and uses only part of it.
#![allow(dead_code)]

use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use codemason_agent::Config;
use codemason_agent::event::{Event, EventBus};
use codemason_agent::llm::ChatRequest;
use codemason_agent::permission::PermissionChecker;
use codemason_agent::provider::ProviderRegistry;
use codemason_agent::session::SessionManager;
use codemason_agent::session::processor::SessionProcessor;
use codemason_agent::storage::Storage;
use codemason_agent::task::AgentManager;
use codemason_agent::tool::create_default_registry;
use codemason_agent::workflow::steps::PromptMode;
use codemason_agent::workflow::{
    Decided, DisplayStatus, RunHandle, Timing, WorkflowError, WorkflowService,
};
use codemason_storage::{WorkflowRunRow, WorkflowStepRow, WorkflowStepStatus};
use codemason_tools_core::bash::{safe_session_id, state_file_path};
use serde_json::{Value, json};
use std::collections::BTreeMap;
use tokio::sync::broadcast::Receiver;
use tokio::sync::broadcast::error::TryRecvError;

#[path = "processor_fixture.rs"]
mod processor_fixture;
#[path = "scripted_llm.rs"]
mod scripted_llm;
pub use scripted_llm::{BILLED, ScriptedProvider, ScriptedReply};

/// A command that runs until the test creates the file `go`. It also ends when
/// the test's folder is removed, because on Windows it outlives the command step
/// that was stopped. Tests that use it run in [`block_on`].
pub const HOLD: &str = "while test -f .git && ! test -f go; do sleep 0.1; done";

/// Runs a test that can leave a command behind, without waiting for it.
///
/// On Windows the output of a command is read on a blocking thread, and dropping
/// a runtime waits for that thread as long as anything holds the output open. A
/// shell that outlived its step could so hang a test that had passed, or hide
/// why it failed. `main` limits that wait for the same reason.
pub fn block_on(test: impl Future<Output = ()>) {
    struct Abandon(Option<tokio::runtime::Runtime>);
    impl Drop for Abandon {
        fn drop(&mut self) {
            if let Some(runtime) = self.0.take() {
                runtime.shutdown_background();
            }
        }
    }
    let runtime = tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build()
        .unwrap();
    // Dropped after a panic too.
    if let Some(runtime) = &Abandon(Some(runtime)).0 {
        runtime.block_on(test);
    }
}

pub const CONFIRMED: &str = r#"{"verdict":"confirmed","reason":"all good"}"#;

pub const CONTRADICTED: &str = r#"{"verdict":"contradicted","reason":"no tests yet"}"#;

/// One process: a processor and a service working in `dir`.
pub struct World {
    pub service: WorkflowService,
    pub processor: Arc<SessionProcessor>,
    pub storage: Arc<Storage>,
    pub dir: Arc<tempfile::TempDir>,
    pub requests: Arc<Mutex<Vec<ChatRequest>>>,
}

/// `Bash` keeps a state file per session outside the test's folder, and a
/// killed command leaves its script beside it.
impl Drop for World {
    fn drop(&mut self) {
        let runs = self.storage.workflow_runs(usize::MAX).unwrap_or_default();
        let items = runs
            .iter()
            .flat_map(|run| self.storage.workflow_parts(&run.id).unwrap_or_default())
            .filter_map(|part| part.session_id);
        let sessions = runs
            .iter()
            .flat_map(|run| self.storage.workflow_steps(&run.id).unwrap_or_default())
            .filter_map(|step| step.session_id)
            .chain(items);
        for session in sessions {
            let state = PathBuf::from(state_file_path(&session));
            let name = safe_session_id(&session);
            let files = state.parent().and_then(|dir| std::fs::read_dir(dir).ok());
            for file in files.into_iter().flatten().flatten() {
                if file.file_name().to_string_lossy().contains(&name) {
                    let _ = std::fs::remove_file(file.path());
                }
            }
        }
    }
}

/// A folder in which git finds no repository: the `git status` of an agent's
/// prompt could otherwise leave an `index.lock` in the checkout around it.
pub fn folder() -> Arc<tempfile::TempDir> {
    let dir = crate::test_temp_dir().unwrap();
    std::fs::write(dir.path().join(".git"), "gitdir: none\n").unwrap();
    Arc::new(dir)
}

pub fn scripted(replies: Vec<ScriptedReply>) -> ScriptedProvider {
    ScriptedProvider {
        replies: Arc::new(Mutex::new(replies)),
        ..Default::default()
    }
}

pub fn world(replies: Vec<ScriptedReply>) -> World {
    let storage = Arc::new(Storage::open_in_memory().unwrap());
    open(folder(), scripted(replies), storage, 4)
}

pub fn open(
    dir: Arc<tempfile::TempDir>,
    provider: ScriptedProvider,
    storage: Arc<Storage>,
    max_agents: usize,
) -> World {
    with_agents(open_without_agents(dir, provider, storage), max_agents)
}

/// Gives the process of `w` an agent manager.
pub fn with_agents(w: World, max_agents: usize) -> World {
    let event_bus = Arc::clone(&w.processor.event_bus);
    let manager = AgentManager::new(event_bus, Arc::clone(&w.processor), max_agents, 600);
    assert!(w.processor.agent_manager.set(Arc::new(manager)).is_ok());
    w
}

/// A process that has no agent manager.
pub fn open_without_agents(
    dir: Arc<tempfile::TempDir>,
    provider: ScriptedProvider,
    storage: Arc<Storage>,
) -> World {
    open_with_config(dir, provider, storage, Config::default())
}

/// A process with `config` that has no agent manager.
pub fn open_with_config(
    dir: Arc<tempfile::TempDir>,
    provider: ScriptedProvider,
    storage: Arc<Storage>,
    config: Config,
) -> World {
    open_with_approval(dir, provider, storage, config, true)
}

/// [`open_with_config`], with or without `--yes`.
pub fn open_with_approval(
    dir: Arc<tempfile::TempDir>,
    provider: ScriptedProvider,
    storage: Arc<Storage>,
    config: Config,
    auto_approve: bool,
) -> World {
    let requests = Arc::clone(&provider.shared_captured);
    if provider.billed {
        storage.set_provider_auth(BILLED, "no-key").unwrap();
    }
    let mut providers = ProviderRegistry::new();
    providers.register(Box::new(provider));
    let event_bus = Arc::new(EventBus::new(4096));
    let sessions = Arc::new(SessionManager::new(
        Arc::clone(&storage),
        Arc::clone(&event_bus),
    ));
    let mut processor = processor_fixture::processor(
        sessions,
        Arc::new(providers),
        Arc::new(create_default_registry()),
        Arc::new(parking_lot::RwLock::new(PermissionChecker::new(Vec::new()))),
        event_bus,
        Some(config),
    );
    processor.stream_config.retry_backoff_secs = 0;
    processor.auto_approve = auto_approve;
    let processor = Arc::new(processor);
    World {
        service: service(&processor, dir.path()),
        processor,
        storage,
        dir,
        requests,
    }
}

/// A service with a short tick. The stale time stays long: a slow machine must
/// not make a live run look abandoned.
pub fn service(processor: &Arc<SessionProcessor>, dir: &Path) -> WorkflowService {
    service_with_stale_time(processor, dir, 60)
}

pub fn service_with_stale_time(
    processor: &Arc<SessionProcessor>,
    dir: &Path,
    seconds: u64,
) -> WorkflowService {
    WorkflowService::new(Arc::clone(processor), dir.to_path_buf()).with_timing(Timing {
        tick: Duration::from_millis(20),
        stale_after: Duration::from_secs(seconds),
    })
}

/// The workflow `flow` with these steps and links.
pub fn flow(steps: Value, links: Value) -> Value {
    json!({
        "version": 1,
        "name": "flow",
        "roles": { "builder": { "agent": "general", "model": "ollama/qwen3:latest" } },
        "steps": steps,
        "links": links,
    })
}

pub fn agent() -> Value {
    json!({ "type": "agent", "role": "builder", "prompt": "go" })
}

pub fn command(run: &str) -> Value {
    json!({ "type": "command", "run": run })
}

pub fn approval() -> Value {
    json!({ "type": "approval", "message": "Go on?" })
}

pub fn link(from: &str, on: &str, to: &str) -> Value {
    json!({ "from": from, "on": on, "to": to })
}

/// Waits up to a minute for `done`.
pub async fn eventually(what: &str, done: impl Fn() -> bool) {
    let started = Instant::now();
    while !done() {
        assert!(started.elapsed() < Duration::from_secs(60), "never: {what}");
        tokio::time::sleep(Duration::from_millis(5)).await;
    }
}

impl World {
    pub fn path(&self, file: &str) -> PathBuf {
        self.dir.path().join(file)
    }

    pub fn create(&self, file: &str) {
        std::fs::write(self.path(file), "").unwrap();
    }

    /// Writes `workflow` to the project folder.
    pub fn save(&self, workflow: &Value) {
        let dir = self.path(".codemason/workflows");
        std::fs::create_dir_all(&dir).unwrap();
        let name = workflow["name"].as_str().unwrap();
        std::fs::write(dir.join(format!("{name}.json")), workflow.to_string()).unwrap();
    }

    /// Saves `workflow` and starts it.
    pub async fn start(&self, workflow: &Value) -> RunHandle {
        self.start_from(workflow, None).await
    }

    pub async fn start_from(&self, workflow: &Value, starter: Option<&str>) -> RunHandle {
        self.save(workflow);
        let name = workflow["name"].as_str().unwrap();
        let loaded = self.service.load(name).unwrap();
        let inputs: BTreeMap<String, String> = loaded
            .workflow
            .inputs
            .keys()
            .map(|name| (name.clone(), "a parser".to_string()))
            .collect();
        self.service
            .start(&loaded, inputs, starter, PromptMode::Never)
            .await
            .unwrap()
    }

    pub async fn approve(&self, run: &str, step: Option<&str>) -> Result<Decided, WorkflowError> {
        self.service
            .decide(run, step, None, true, "fine", PromptMode::Never)
            .await
    }

    pub async fn resume(&self, run: &str) -> Result<RunHandle, WorkflowError> {
        self.service.resume(run, PromptMode::Never).await
    }

    pub async fn status(&self, run: &str) -> DisplayStatus {
        self.service.status(Some(run)).await.unwrap().status
    }

    pub fn run(&self, id: &str) -> WorkflowRunRow {
        self.storage.workflow_run(id).unwrap().unwrap()
    }

    pub fn steps(&self, run: &str) -> Vec<WorkflowStepRow> {
        self.storage.workflow_steps(run).unwrap()
    }

    pub fn attempts(&self, run: &str, step: &str) -> Vec<WorkflowStepRow> {
        let mut rows = self.steps(run);
        rows.retain(|row| row.step == step);
        rows
    }

    /// Waits until the newest attempt of `step` has `status`.
    pub async fn reaches(&self, run: &str, step: &str, status: WorkflowStepStatus) {
        eventually(&format!("{step} is {}", status.as_str()), || {
            self.attempts(run, step)
                .last()
                .is_some_and(|row| row.status == status)
        })
        .await;
    }

    /// Waits until the runner has reported being alive `count` more times.
    pub async fn beats(&self, run: &str, count: usize) {
        for _ in 0..count {
            let before = self.run(run).heartbeat_ms;
            eventually("a heartbeat", || self.run(run).heartbeat_ms != before).await;
        }
    }

    /// Gives the run to `owner`, last heard of at `heartbeat_ms`.
    pub fn take_over(&self, run: &str, owner: &str, heartbeat_ms: i64) {
        let taken = self
            .storage
            .claim_workflow_run(run, owner, heartbeat_ms, i64::MAX)
            .unwrap();
        assert!(taken.is_some());
    }

    /// Changes the database of a world on a file behind the back of storage.
    pub fn sql(&self, statement: &str) {
        let db = rusqlite::Connection::open(self.path("runs.db")).unwrap();
        db.busy_timeout(Duration::from_secs(10)).unwrap();
        db.execute_batch(statement).unwrap();
    }

    /// Waits until the model was asked `count` times.
    pub async fn asked(&self, count: usize) {
        eventually("the agent asks the model", || self.request_count() == count).await;
    }

    pub fn request_count(&self) -> usize {
        self.requests.lock().unwrap().len()
    }

    /// The text of the `index`th request to the model.
    pub fn request(&self, index: usize) -> String {
        format!("{:?}", self.requests.lock().unwrap()[index].messages)
    }

    pub fn events(&self) -> Receiver<Event> {
        self.processor.event_bus.subscribe()
    }
}

/// Step, status and message of the workflow events so far. The second
/// `running` event of a step, which adds its session, is left out, and so are the
/// items of a For each step.
pub fn updates(events: &mut Receiver<Event>) -> Vec<(Option<String>, String, Option<String>)> {
    let mut updates = Vec::new();
    loop {
        match events.try_recv() {
            Ok(Event::WorkflowRunUpdated {
                step_id,
                step_session_id,
                item: None,
                status,
                message,
                ..
            }) => {
                if status != "running" || step_session_id.is_none() {
                    updates.push((step_id, status, message));
                }
            }
            Ok(_) => {}
            Err(TryRecvError::Empty) => return updates,
            Err(e) => panic!("events lost: {e}"),
        }
    }
}

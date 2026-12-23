//! One run of a scheduled job on the `JobEngine`
//! (`codemason_agent::scheduled`): how it is started, watched and finished.
//!
//! The runs are hermetic: in-memory storage and a scripted provider that can
//! hold its reply behind a gate, so a test can act while the agent is busy.

// `std::env::set_var` is unsafe in Rust 2024.
#![allow(unsafe_code)]

#[path = "support/processor_fixture.rs"]
mod processor_fixture;

use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::pin::Pin;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::{Arc, Mutex};
use std::time::Duration;

use anyhow::Result;
use chrono::Utc;
use codemason_agent::event::EventBus;
use codemason_agent::llm::{ChatRequest, LlmClient, LlmFinishReason, StreamEvent};
use codemason_agent::permission::PermissionChecker;
use codemason_agent::provider::{ModelInfo, Provider, ProviderRegistry};
use codemason_agent::scheduled::backend::session_backend_override;
use codemason_agent::scheduled::{ConfigSource, EngineTiming, Job, JobEngine, StartError};
use codemason_agent::session::SessionManager;
use codemason_agent::session::processor::SessionProcessor;
use codemason_agent::storage::Storage;
use codemason_agent::task::{AgentManager, TaskEntry, TaskStatus};
use codemason_agent::tool;
use codemason_config::{
    AutomationConfig, AutomationDefinition, AutomationTriggerKind, Capabilities, Config, Cost,
    DispatchTarget,
};
use codemason_storage::{RunOwner, SessionKind};
use codemason_types::{JobSource, RunOutcome, RunTrigger, ScheduledRun};
use futures::stream;
use tokio::io::{AsyncReadExt, AsyncWriteExt};
use tokio::net::TcpListener;
use tokio::sync::Semaphore;

// ---------------------------------------------------------------------------
// The scripted provider
// ---------------------------------------------------------------------------

/// What the provider does with a request.
#[derive(Clone)]
struct Script {
    /// The text of the reply.
    reply: String,
    /// The finish reason of the reply.
    finish: LlmFinishReason,
    /// Holds every reply until permits are added.
    gate: Option<Arc<Semaphore>>,
    /// Answer the first request with a tool call, so the agent takes a second
    /// step. It notices a cancel only between steps.
    two_steps: bool,
    /// Panic instead of replying.
    panics: bool,
    /// The messages of the requests received, as text.
    requests: Arc<Mutex<Vec<String>>>,
}

impl Script {
    fn replying() -> Self {
        Self {
            reply: "automation done".to_string(),
            finish: LlmFinishReason::Stop,
            gate: None,
            two_steps: false,
            panics: false,
            requests: Arc::default(),
        }
    }

    fn gated() -> Self {
        Self {
            gate: Some(Arc::new(Semaphore::new(0))),
            ..Self::replying()
        }
    }

    fn gated_two_steps() -> Self {
        Self {
            two_steps: true,
            ..Self::gated()
        }
    }

    /// Lets every reply through from now on.
    fn open_gate(&self) {
        let gate = self.gate.as_ref().expect("a gated script");
        gate.add_permits(1000);
    }

    fn requests(&self) -> Vec<String> {
        self.requests.lock().expect("requests").clone()
    }

    /// Waits until the provider has received `count` requests.
    async fn wait_for_requests(&self, count: usize) {
        wait_until("the provider is asked", || self.requests().len() >= count).await;
    }
}

struct Scripted(Script);

#[async_trait::async_trait]
impl LlmClient for Scripted {
    async fn chat(
        &self,
        request: ChatRequest,
    ) -> Result<Pin<Box<dyn futures::Stream<Item = StreamEvent> + Send>>> {
        let text = format!("{:?}", request.messages);
        let first = {
            let mut requests = self.0.requests.lock().expect("requests");
            requests.push(text);
            requests.len() == 1
        };
        assert!(!self.0.panics, "scripted provider panic");
        if let Some(gate) = &self.0.gate {
            let _permit = gate.acquire().await.expect("gate");
        }
        let events = if first && self.0.two_steps {
            let id = "call-1".to_string();
            vec![
                StreamEvent::ToolCallStart {
                    id: id.clone(),
                    name: "think".to_string(),
                },
                StreamEvent::ToolCallDelta {
                    id: id.clone(),
                    args_json: r#"{"thought":"next"}"#.to_string(),
                },
                StreamEvent::ToolCallEnd { id },
                StreamEvent::Finish {
                    reason: LlmFinishReason::ToolUse,
                },
            ]
        } else {
            vec![
                StreamEvent::TextDelta {
                    text: self.0.reply.clone(),
                },
                StreamEvent::Finish {
                    reason: self.0.finish.clone(),
                },
            ]
        };
        Ok(Box::pin(stream::iter(events)))
    }
}

#[async_trait::async_trait]
impl Provider for Scripted {
    fn id(&self) -> &'static str {
        "ollama"
    }

    fn name(&self) -> &'static str {
        "Scripted Mock Ollama"
    }

    fn default_models(&self) -> Vec<ModelInfo> {
        vec![ModelInfo {
            id: "qwen3:latest".to_string(),
            provider_id: "ollama".to_string(),
            name: "Qwen3".to_string(),
            cost: Cost {
                input: 0.0,
                output: 0.0,
            },
            capabilities: Capabilities {
                vision: false,
                tool_use: true,
                thinking_levels: vec![],
                reasoning: false,
                streaming: true,
            },
            context_window: 128_000,
            max_output: Some(8_192),
            request_multiplier: None,
            thinking_config: None,
            max_context_window: None,
        }]
    }

    fn as_any_static(&self) -> &(dyn std::any::Any + 'static) {
        self
    }

    async fn create_client(
        &self,
        _api_key: &str,
        _base_url: Option<&str>,
        _options: &HashMap<String, serde_json::Value>,
    ) -> Result<Box<dyn LlmClient>> {
        Ok(Box::new(Self(self.0.clone())))
    }
}

// ---------------------------------------------------------------------------
// Fixtures
// ---------------------------------------------------------------------------

/// An engine on its own storage, and the folder its jobs run in.
struct Fixture {
    engine: Arc<JobEngine>,
    manager: Arc<AgentManager>,
    storage: Arc<Storage>,
    folder: tempfile::TempDir,
}

/// An engine with `config`. Without a `script` there is no provider, so every
/// agent fails.
fn fixture(config: AutomationConfig, script: Option<&Script>) -> Fixture {
    fixture_in(config, script, "{}")
}

/// [`fixture`] with `process_config` as the JSON config of the process.
fn fixture_in(config: AutomationConfig, script: Option<&Script>, process_config: &str) -> Fixture {
    let mut registry = ProviderRegistry::new();
    if let Some(script) = script {
        registry.register(Box::new(Scripted(script.clone())));
    }
    let storage = Arc::new(Storage::open_in_memory().expect("in-memory storage"));
    let event_bus = Arc::new(EventBus::new(64));
    let session_manager = Arc::new(SessionManager::new(
        Arc::clone(&storage),
        Arc::clone(&event_bus),
    ));
    let pinned: Config = serde_json::from_str(process_config).expect("config JSON");
    let processor: Arc<SessionProcessor> = Arc::new(processor_fixture::processor(
        session_manager,
        Arc::new(registry),
        Arc::new(tool::create_default_registry()),
        Arc::new(parking_lot::RwLock::new(PermissionChecker::new(vec![]))),
        Arc::clone(&event_bus),
        Some(pinned),
    ));
    let manager = Arc::new(AgentManager::new(event_bus, Arc::clone(&processor), 4, 300));
    assert!(processor.agent_manager.set(Arc::clone(&manager)).is_ok());
    let folder = crate::test_temp_dir().expect("tempdir");
    let engine = JobEngine::with_timing(
        processor,
        ConfigSource::Fixed(config),
        folder.path().to_path_buf(),
        EngineTiming {
            heartbeat: Duration::from_millis(50),
            stale: Duration::from_millis(400),
            poll: Duration::from_millis(10),
        },
    );
    Fixture {
        engine,
        manager,
        storage,
        folder,
    }
}

impl Fixture {
    fn path(&self) -> &Path {
        self.folder.path()
    }

    fn run(&self, id: &str) -> ScheduledRun {
        self.storage
            .get_scheduled_run(id)
            .expect("read run")
            .expect("run exists")
    }

    /// Waits until the run has ended and returns it.
    async fn ended(&self, id: &str) -> ScheduledRun {
        wait_until("the run ends", || self.run(id).is_terminal()).await;
        self.run(id)
    }

    /// Lets a second owner end the one open run, as if its heartbeat were old.
    fn interrupt_all(&self) {
        let now_ms = Utc::now().timestamp_millis();
        let taken = self.storage.interrupt_stale_scheduled_runs(RunOwner {
            token: "second-owner",
            now_ms,
            stale_before_ms: now_ms + 60_000,
        });
        assert_eq!(taken.expect("interrupt"), 1);
    }

    /// The task of the only agent there is.
    fn task(&self) -> TaskEntry {
        let mut tasks = self.manager.tasks_now();
        assert_eq!(tasks.len(), 1);
        tasks.remove(0)
    }

    fn output_file(&self, run_id: &str) -> PathBuf {
        let name = format!("{run_id}.md");
        self.path().join("log").join("automation").join(name)
    }
}

async fn wait_until(what: &str, mut done: impl FnMut() -> bool) {
    for _ in 0..1000 {
        if done() {
            return;
        }
        tokio::time::sleep(Duration::from_millis(10)).await;
    }
    panic!("timed out waiting until {what}");
}

fn definition(id: &str) -> AutomationDefinition {
    AutomationDefinition {
        id: id.to_string(),
        name: None,
        agent: None,
        prompt: "run {{payload}}".to_string(),
        trigger: AutomationTriggerKind::Webhook,
        backend: None,
        dispatch: Vec::new(),
        enabled: true,
        webhook_secret_env: None,
        directory: None,
    }
}

fn config_with(definitions: Vec<AutomationDefinition>) -> AutomationConfig {
    AutomationConfig {
        automations: definitions,
        ..AutomationConfig::default()
    }
}

/// A local endpoint and the notification target that posts to it.
async fn notification_target() -> (TcpListener, DispatchTarget) {
    let listener = TcpListener::bind("127.0.0.1:0").await.expect("bind");
    let address = listener.local_addr().expect("address");
    let target = DispatchTarget {
        kind: "webhook".to_string(),
        url: Some(format!("http://{address}/hook")),
        token_env: None,
        target: None,
    };
    (listener, target)
}

// ---------------------------------------------------------------------------
// How a run ends
// ---------------------------------------------------------------------------

#[tokio::test]
async fn a_successful_run_is_recorded_with_its_output() {
    let script = Script::replying();
    let f = fixture(config_with(vec![definition("writer")]), Some(&script));

    let started = f.engine.run_manual("writer", f.path()).await.expect("run");
    assert_eq!(started.job_id, "writer");
    assert_eq!(started.trigger, RunTrigger::Manual);
    let run = f.ended(&started.id).await;

    assert_eq!(run.outcome, Some(RunOutcome::Success));
    assert_eq!(run.detail, None);
    assert!(run.session_id.is_some());
    assert!(run.ended_at.is_some());
    let output = PathBuf::from(run.output_ref.expect("output"));
    assert!(output.ends_with(Path::new("log/automation").join(format!("{}.md", run.id))));
    assert_eq!(
        std::fs::read_to_string(output).expect("read output"),
        "automation done"
    );
    let stored = f.engine.get_run(&run.id).await.expect("get").expect("run");
    assert_eq!(stored.outcome, Some(RunOutcome::Success));
    assert_eq!(
        f.engine.list_runs("writer", 10).await.expect("list"),
        [stored]
    );
}

#[tokio::test]
async fn a_foreground_run_returns_its_reply() {
    let script = Script::replying();
    let f = fixture(config_with(vec![definition("writer")]), Some(&script));

    let finished = f.engine.run_to_end("writer", f.path()).await.expect("run");

    assert_eq!(finished.reply.as_deref(), Some("automation done"));
    assert_eq!(finished.run.outcome, Some(RunOutcome::Success));
    assert_eq!(f.run(&finished.run.id).outcome, Some(RunOutcome::Success));
    assert!(f.manager.tasks_now().is_empty(), "the task is taken away");
}

#[tokio::test]
async fn a_failed_agent_is_an_error_with_a_reason() {
    let f = fixture(config_with(vec![definition("broken")]), None);

    let finished = f.engine.run_to_end("broken", f.path()).await.expect("run");

    let run = f.run(&finished.run.id);
    assert_eq!(finished.reply, None);
    assert_eq!(run.outcome, Some(RunOutcome::Error));
    assert!(run.detail.is_some_and(|detail| !detail.is_empty()));
    assert!(run.session_id.is_some());
    assert_eq!(run.output_ref, run.session_id);
}

#[tokio::test]
async fn an_unknown_agent_is_an_error() {
    let script = Script::replying();
    let mut job = definition("lost");
    job.agent = Some("no-such-agent".to_string());
    let f = fixture(config_with(vec![job]), Some(&script));

    let finished = f.engine.run_to_end("lost", f.path()).await.expect("run");

    let run = f.run(&finished.run.id);
    assert_eq!(run.outcome, Some(RunOutcome::Error));
    let detail = run.detail.expect("detail");
    assert!(detail.contains("no-such-agent"), "detail: {detail}");
    assert_eq!(run.session_id, None, "no session is made for it");
    assert_eq!(script.requests(), [] as [String; 0]);
}

#[tokio::test]
// The lock keeps the cwd and global config stable for the whole run.
#[allow(clippy::await_holding_lock)]
async fn an_enabled_acp_agent_is_known_by_its_id() {
    let _env = crate::global_env_lock();
    for (enabled, known) in [(true, true), (false, false)] {
        let script = Script::replying();
        let mut job = definition("external");
        job.agent = Some("acp-agent".to_string());
        // The command does not exist, so a turn that reaches it fails.
        let process_config = format!(
            r#"{{"acp":{{"agents":{{"acp-agent":{{"id":"acp-agent",
                "enabled":{enabled},"command":"/nonexistent/acp-agent"}}}}}}}}"#
        );
        let f = fixture_in(config_with(vec![job]), Some(&script), &process_config);
        // The folder's own config does not have the entry; the turn is bound by
        // the config of the process.
        let own = f.path().join(".codemason");
        std::fs::create_dir(&own).expect(".codemason");
        std::fs::write(own.join("codemason.json"), "{}").expect("folder config");

        let finished = f
            .engine
            .run_to_end("external", f.path())
            .await
            .expect("run");

        let run = finished.run;
        assert_eq!(run.outcome, Some(RunOutcome::Error));
        let detail = run.detail.expect("detail");
        assert_eq!(!detail.contains("there is no agent"), known, "{detail}");
        assert_eq!(run.session_id.is_some(), known);
        assert_eq!(script.requests(), [] as [String; 0], "no local agent runs");
    }
}

#[tokio::test]
async fn a_cut_off_reply_is_an_error() {
    let script = Script {
        finish: LlmFinishReason::Length,
        ..Script::replying()
    };
    let f = fixture(config_with(vec![definition("long")]), Some(&script));

    let finished = f.engine.run_to_end("long", f.path()).await.expect("run");

    let run = f.run(&finished.run.id);
    assert_eq!(run.outcome, Some(RunOutcome::Error));
    let detail = run.detail.expect("detail");
    assert!(detail.contains("cut off"), "detail: {detail}");
    assert!(!f.output_file(&run.id).exists());
    assert_eq!(finished.reply, None);
}

#[tokio::test]
async fn a_cancelled_agent_is_cancelled() {
    let script = Script::gated_two_steps();
    let f = fixture(config_with(vec![definition("slow")]), Some(&script));
    let started = f.engine.run_manual("slow", f.path()).await.expect("run");
    script.wait_for_requests(1).await;

    f.manager.cancel_agent(&f.task().id).await.expect("cancel");
    script.open_gate();

    let run = f.ended(&started.id).await;
    assert_eq!(run.outcome, Some(RunOutcome::Cancelled));
    assert!(!f.output_file(&run.id).exists());
}

#[tokio::test]
async fn a_missing_folder_is_an_error_and_the_job_stays() {
    let script = Script::replying();
    let mut relative = definition("relative");
    relative.directory = Some(PathBuf::from("src"));
    let f = fixture(
        config_with(vec![definition("gone"), relative]),
        Some(&script),
    );
    let missing = f.path().join("missing");

    let gone = f.engine.run_to_end("gone", &missing).await.expect("run");
    let relative = f
        .engine
        .run_to_end("relative", f.path())
        .await
        .expect("run");

    let run = f.run(&gone.run.id);
    assert_eq!(run.outcome, Some(RunOutcome::Error));
    assert_eq!(run.directory, missing.display().to_string());
    assert_eq!(
        run.detail,
        Some(format!("folder `{}` does not exist", missing.display()))
    );
    let run = f.run(&relative.run.id);
    assert_eq!(run.outcome, Some(RunOutcome::Error));
    assert_eq!(
        run.detail.as_deref(),
        Some("folder `src` is not an absolute path")
    );
    assert!(f.engine.definition("gone").is_some());
    assert_eq!(script.requests(), [] as [String; 0]);
}

#[test]
fn a_home_relative_folder_is_expanded() {
    let _env = crate::global_env_lock();
    let home = crate::test_temp_dir().expect("tempdir");
    let site = home.path().join("site");
    std::fs::create_dir(&site).expect("site");
    let mut def = definition("site");
    def.directory = Some(PathBuf::from("~/site"));
    let previous = std::env::var_os("HOME");
    // SAFETY: the binary-wide env lock is held for the whole mutation.
    unsafe { std::env::set_var("HOME", home.path()) };

    let job = Job::from_config(&def, Path::new("/elsewhere"));

    // SAFETY: as above.
    match previous {
        Some(value) => unsafe { std::env::set_var("HOME", value) },
        None => unsafe { std::env::remove_var("HOME") },
    }
    assert_eq!(job.directory, site.canonicalize().expect("canonical"));
}

// ---------------------------------------------------------------------------
// What may start
// ---------------------------------------------------------------------------

#[tokio::test]
async fn a_second_manual_run_is_refused() {
    let script = Script::gated();
    let f = fixture(config_with(vec![definition("slow")]), Some(&script));
    let first = f.engine.run_manual("slow", f.path()).await.expect("run");

    let refused = f.engine.run_manual("slow", f.path()).await;
    let Err(error @ StartError::AlreadyRunning(_)) = refused else {
        panic!("expected AlreadyRunning, got {refused:?}");
    };
    assert_eq!(error.to_string(), "`slow` is already running");
    let webhook = f
        .engine
        .run_webhook("slow", f.path(), "go")
        .await
        .expect("a webhook always starts");
    assert_eq!(webhook.trigger, RunTrigger::Webhook);

    script.open_gate();
    for id in [&first.id, &webhook.id] {
        assert_eq!(f.ended(id).await.outcome, Some(RunOutcome::Success));
    }
}

#[tokio::test]
async fn a_disabled_service_and_an_unknown_id_are_refused() {
    let mut off = definition("off");
    off.enabled = false;
    let f = fixture(config_with(vec![off.clone(), definition("on")]), None);
    for id in ["nope", "off"] {
        let refused = f.engine.run_manual(id, f.path()).await;
        let Err(error @ StartError::UnknownJob(_)) = refused else {
            panic!("expected UnknownJob, got {refused:?}");
        };
        assert_eq!(error.to_string(), format!("no enabled job `{id}`"));
        assert!(f.engine.definition(id).is_none());
    }

    let mut config = config_with(vec![definition("on")]);
    config.enabled = false;
    let f = fixture(config, None);
    let refused = f.engine.run_webhook("on", f.path(), "").await;
    let Err(error @ StartError::Disabled) = refused else {
        panic!("expected Disabled, got {refused:?}");
    };
    assert_eq!(error.to_string(), "scheduled jobs are switched off");
    assert_eq!(
        f.engine.list_runs("on", 10).await.expect("list"),
        [] as [ScheduledRun; 0]
    );
}

#[tokio::test]
async fn a_start_ends_the_run_of_a_dead_owner() {
    let script = Script::replying();
    let f = fixture(config_with(vec![definition("job")]), Some(&script));
    let folder = Job::from_config(&definition("job"), f.path()).directory;
    let dead = ScheduledRun::start(
        "dead-run".to_string(),
        JobSource::Config,
        "job".to_string(),
        folder.display().to_string(),
        RunTrigger::Manual,
        "local".to_string(),
    );
    let owner = RunOwner {
        token: "dead-owner",
        now_ms: Utc::now().timestamp_millis() - 10_000,
        stale_before_ms: 0,
    };
    assert!(f.storage.start_scheduled_run(&dead, owner).expect("seed"));

    f.engine.run_to_end("job", f.path()).await.expect("run");

    let run = f.run("dead-run");
    assert_eq!(run.outcome, Some(RunOutcome::Error));
    assert!(
        run.detail
            .is_some_and(|detail| detail.contains("interrupted"))
    );
}

#[tokio::test]
async fn a_suspended_run_does_not_hold_the_job() {
    let script = Script::gated();
    let f = fixture(config_with(vec![definition("slow")]), Some(&script));
    let first = f.engine.run_manual("slow", f.path()).await.expect("run");
    script.wait_for_requests(1).await;
    let task = f.task().id;

    f.manager.suspend_task(&task).await.expect("suspend");
    wait_until("the suspension is stored", || f.run(&first.id).suspended).await;
    let second = f.engine.run_manual("slow", f.path()).await.expect("run");

    f.manager.resume_task(&task).await.expect("resume");
    script.open_gate();
    for id in [&first.id, &second.id] {
        assert_eq!(f.ended(id).await.outcome, Some(RunOutcome::Success));
    }
}

// ---------------------------------------------------------------------------
// Ownership, backend and notifications
// ---------------------------------------------------------------------------

#[tokio::test]
async fn a_run_that_was_taken_over_changes_nothing() {
    // An agent with a step to go notices the cancel. One that is on its last
    // step still ends with a full reply, which must not be used either.
    take_over(Script::gated_two_steps(), TaskStatus::Cancelled).await;
    take_over(Script::gated(), TaskStatus::Completed).await;
}

/// Lets a second owner end a run while its agent waits in `script`'s gate, and
/// checks that the agent then ends as `status` and the run stays as it was.
async fn take_over(script: Script, status: TaskStatus) {
    let (listener, target) = notification_target().await;
    let mut job = definition("slow");
    job.dispatch = vec![target];
    let f = fixture(config_with(vec![job]), Some(&script));
    let foreground = {
        let (engine, folder) = (Arc::clone(&f.engine), f.path().to_path_buf());
        tokio::spawn(async move { engine.run_to_end("slow", &folder).await })
    };
    script.wait_for_requests(1).await;
    let task = f.task();
    let run_id = f.engine.list_runs("slow", 1).await.expect("list")[0]
        .id
        .clone();

    f.interrupt_all();
    let after_takeover = f.run(&run_id);
    let cancel = f.manager.cancel_flag_for_task(&task.id).expect("flag");
    wait_until("the agent is cancelled", || cancel.load(Ordering::Relaxed)).await;
    assert!(
        session_backend_override(&task.child_session_id).is_some(),
        "the agent is still busy"
    );
    script.open_gate();
    let finished = foreground.await.expect("join").expect("run");

    let ended = f.manager.recently_finished();
    assert_eq!(ended.len(), 1);
    assert_eq!(ended[0].status, status);
    assert!(
        after_takeover
            .detail
            .as_ref()
            .is_some_and(|detail| detail.contains("interrupted"))
    );
    assert_eq!(f.run(&run_id), after_takeover);
    assert_eq!(finished.run, after_takeover);
    assert_eq!(finished.reply, None);
    assert!(!f.output_file(&run_id).exists());
    assert!(session_backend_override(&task.child_session_id).is_none());
    let call = tokio::time::timeout(Duration::from_millis(100), listener.accept()).await;
    assert!(call.is_err(), "no notification is sent");
}

#[cfg(unix)]
#[tokio::test]
async fn a_run_lost_while_its_output_is_written_leaves_no_file() {
    // The output file is a pipe: writing a reply larger than its buffer waits
    // until the test reads, and so the run can be taken over in the middle.
    let script = Script {
        reply: "x".repeat(1 << 20),
        ..Script::gated()
    };
    let f = fixture(config_with(vec![definition("big")]), Some(&script));
    let started = f.engine.run_manual("big", f.path()).await.expect("run");
    let output = f.output_file(&started.id);
    std::fs::create_dir_all(output.parent().expect("parent")).expect("output folder");
    let made = std::process::Command::new("mkfifo").arg(&output).status();
    assert!(made.expect("mkfifo").success());
    script.open_gate();
    // Opening the pipe succeeds once the run has opened it for writing.
    let mut pipe = tokio::time::timeout(Duration::from_secs(10), tokio::fs::File::open(&output))
        .await
        .expect("the output is written")
        .expect("open pipe");

    f.interrupt_all();
    let after_takeover = f.run(&started.id);
    let mut written = Vec::new();
    pipe.read_to_end(&mut written).await.expect("read pipe");

    assert_eq!(written.len(), script.reply.len());
    wait_until("the file is deleted", || !output.exists()).await;
    assert_eq!(f.run(&started.id), after_takeover);
}

/// Panics at the first two heartbeats that are logged in the thread it is set
/// for: a panic in the run code, and another one while it recovers. Counts the
/// heartbeats.
#[derive(Clone, Default)]
struct PanicAtHeartbeat(Arc<AtomicUsize>);

impl tracing::Subscriber for PanicAtHeartbeat {
    fn enabled(&self, _: &tracing::Metadata<'_>) -> bool {
        true
    }
    fn new_span(&self, _: &tracing::span::Attributes<'_>) -> tracing::span::Id {
        tracing::span::Id::from_u64(1)
    }
    fn record(&self, _: &tracing::span::Id, _: &tracing::span::Record<'_>) {}
    fn record_follows_from(&self, _: &tracing::span::Id, _: &tracing::span::Id) {}
    fn event(&self, event: &tracing::Event<'_>) {
        struct Message(String);
        impl tracing::field::Visit for Message {
            fn record_debug(&mut self, field: &tracing::field::Field, value: &dyn std::fmt::Debug) {
                if field.name() == "message" {
                    self.0 = format!("{value:?}");
                }
            }
        }
        let mut message = Message(String::new());
        event.record(&mut message);
        if message.0 == "scheduled run: heartbeat" {
            let earlier = self.0.fetch_add(1, Ordering::Relaxed);
            assert!(earlier >= 2, "panic in the run code");
        }
    }
    fn enter(&self, _: &tracing::span::Id) {}
    fn exit(&self, _: &tracing::span::Id) {}
}

#[tokio::test]
async fn a_panic_in_the_run_code_waits_for_the_agent() {
    for lost in [false, true] {
        let script = Script::gated_two_steps();
        let f = fixture(config_with(vec![definition("slow")]), Some(&script));
        let started = f.engine.run_manual("slow", f.path()).await.expect("run");
        script.wait_for_requests(1).await;
        let beats = PanicAtHeartbeat::default();
        let subscriber = tracing::subscriber::set_default(beats.clone());
        wait_until("the watch goes on after the panics", || {
            beats.0.load(Ordering::Relaxed) > 2
        })
        .await;
        drop(subscriber);
        let task = f.task();
        let session = task.child_session_id;

        // Longer than the 400 ms after which a silent run is stale.
        tokio::time::sleep(Duration::from_millis(600)).await;
        assert!(session_backend_override(&session).is_some());
        assert!(!f.run(&started.id).is_terminal());
        let cancel = f.manager.cancel_flag_for_task(&task.id).expect("flag");
        assert!(cancel.load(Ordering::Relaxed), "the agent is cancelled");
        let now_ms = Utc::now().timestamp_millis();
        let stale = f.storage.interrupt_stale_scheduled_runs(RunOwner {
            token: "second-owner",
            now_ms,
            stale_before_ms: now_ms - 400,
        });
        assert_eq!(stale.expect("interrupt"), 0, "the heartbeat goes on");
        if lost {
            f.interrupt_all();
        }
        let before = f.run(&started.id);
        script.open_gate();
        wait_until("the setting is removed", || {
            session_backend_override(&session).is_none()
        })
        .await;

        assert!(
            f.manager.suspend_flag_for_session(&session).is_none(),
            "the agent has ended"
        );
        let run = f.ended(&started.id).await;
        if lost {
            tokio::time::sleep(Duration::from_millis(100)).await;
            assert_eq!(f.run(&started.id), before);
        } else {
            assert_eq!(run.outcome, Some(RunOutcome::Error));
            assert_eq!(run.detail.as_deref(), Some("the run stopped unexpectedly"));
            assert_eq!(run.output_ref, run.session_id);
        }
        assert_eq!(f.manager.tasks_now().len(), 0);
    }
}

#[tokio::test]
async fn a_finished_run_notifies_its_targets() {
    let script = Script::replying();
    let (listener, target) = notification_target().await;
    let mut job = definition("loud");
    job.dispatch = vec![target];
    let f = fixture(config_with(vec![job]), Some(&script));

    let started = f.engine.run_manual("loud", f.path()).await.expect("run");
    let accepted = tokio::time::timeout(Duration::from_secs(10), listener.accept()).await;
    let (mut socket, _) = accepted.expect("a notification is sent").expect("accept");
    let mut request = String::new();
    while !request.ends_with('}') {
        let mut buffer = [0; 1024];
        let read = socket.read(&mut buffer).await.expect("read");
        assert_ne!(read, 0, "request ended early: {request}");
        request.push_str(&String::from_utf8_lossy(&buffer[..read]));
    }
    socket
        .write_all(b"HTTP/1.1 200 OK\r\ncontent-length: 0\r\n\r\n")
        .await
        .expect("answer");

    let (_, body) = request.split_once("\r\n\r\n").expect("body");
    let body: serde_json::Value = serde_json::from_str(body).expect("JSON");
    assert_eq!(body["job_id"], "loud");
    assert_eq!(body["run_id"], started.id);
    assert_eq!(body["outcome"], "success");
    assert!(!body["ended_at"].is_null());
}

#[tokio::test]
async fn the_backend_setting_outlives_a_killed_agent() {
    let script = Script::gated_two_steps();
    let mut job = definition("slow");
    job.backend = Some("local".to_string());
    let f = fixture(config_with(vec![job]), Some(&script));
    let started = f.engine.run_manual("slow", f.path()).await.expect("run");
    script.wait_for_requests(1).await;
    let task = f.task();
    let session = task.child_session_id.clone();

    // What the escalation of `kill_task` does after 10 s to an agent that does
    // not stop: the task reads as failed while the agent is still busy.
    f.manager.kill_task(&task.id).await.expect("kill");
    f.manager.insert_task_for_test(TaskEntry {
        status: TaskStatus::Failed,
        ..task
    });
    // Many polls and several heartbeats.
    tokio::time::sleep(Duration::from_millis(300)).await;
    let backend = session_backend_override(&session).expect("the backend stays");
    assert_eq!(backend.kind, "local");
    assert!(!f.run(&started.id).is_terminal());

    script.open_gate();
    f.ended(&started.id).await;
    assert!(session_backend_override(&session).is_none());
}

#[tokio::test]
async fn the_backend_setting_is_removed_on_every_way_out() {
    let jobs = || config_with(vec![definition("job")]);
    let panicking = Script {
        panics: true,
        ..Script::replying()
    };
    for (script, outcome) in [
        (Some(Script::replying()), RunOutcome::Success),
        (None, RunOutcome::Error),
        (Some(panicking), RunOutcome::Error),
    ] {
        let f = fixture(jobs(), script.as_ref());
        let finished = f.engine.run_to_end("job", f.path()).await.expect("run");
        assert_eq!(finished.run.outcome, Some(outcome));
        let session = finished.run.session_id.expect("session");
        assert!(session_backend_override(&session).is_none());
    }

    let script = Script::gated_two_steps();
    let f = fixture(jobs(), Some(&script));
    let started = f.engine.run_manual("job", f.path()).await.expect("run");
    script.wait_for_requests(1).await;
    let task = f.task();
    assert!(session_backend_override(&task.child_session_id).is_some());
    f.manager.cancel_agent(&task.id).await.expect("cancel");
    script.open_gate();
    let run = f.ended(&started.id).await;
    assert_eq!(run.outcome, Some(RunOutcome::Cancelled));
    assert!(session_backend_override(&task.child_session_id).is_none());
}

// ---------------------------------------------------------------------------
// Session, prompt and history
// ---------------------------------------------------------------------------

#[tokio::test]
async fn a_run_uses_a_session_that_is_not_listed() {
    let script = Script::replying();
    let f = fixture(config_with(vec![definition("job")]), Some(&script));

    let finished = f.engine.run_to_end("job", f.path()).await.expect("run");

    let session = finished.run.session_id.expect("session");
    assert_eq!(
        f.storage.session_kind(&session).expect("kind"),
        Some(SessionKind::ScheduledRun)
    );
    let listed = f.storage.list_sessions_grouped().expect("list");
    assert!(
        listed
            .iter()
            .flat_map(|project| &project.sessions)
            .all(|row| row.id != session)
    );
}

#[tokio::test]
async fn the_payload_reaches_the_prompt() {
    let script = Script::replying();
    let f = fixture(config_with(vec![definition("job")]), Some(&script));

    let started = f
        .engine
        .run_webhook("job", f.path(), "go")
        .await
        .expect("run");
    f.ended(&started.id).await;

    let requests = script.requests();
    assert!(requests[0].contains("run go"), "request: {}", requests[0]);
}

#[tokio::test]
async fn history_is_pruned_to_the_cap() {
    let script = Script::replying();
    let mut config = config_with(vec![definition("job")]);
    config.run_history_cap = 3;
    let f = fixture(config, Some(&script));

    let mut ids = Vec::new();
    for _ in 0..5 {
        let finished = f.engine.run_to_end("job", f.path()).await.expect("run");
        ids.insert(0, finished.run.id);
    }

    let kept = f.engine.list_runs("job", 10).await.expect("list");
    let kept: Vec<_> = kept.into_iter().map(|run| run.id).collect();
    assert_eq!(kept, ids[..3]);
}

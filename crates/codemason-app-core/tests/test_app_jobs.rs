//! The jobs of the app as a person meets them: Run now, `/scheduled log`, and the
//! session a job works in. When jobs start and what a run does is tested with
//! the engine, in `codemason-agent`.
//!
//! Env mutation is `unsafe` in edition 2024 and the workspace denies
//! `unsafe_code`, so this target opts back in for the isolation harness; that
//! harness holds a process-global mutex across the async body, so
//! `clippy::await_holding_lock` is allowed too.
#![allow(unsafe_code)]
#![allow(clippy::await_holding_lock)]

use std::collections::HashMap;
use std::path::Path;
use std::pin::Pin;
use std::sync::Arc;
use std::time::Duration;

use codemason_agent::event::Event;
use codemason_agent::llm::{ChatRequest, LlmClient, LlmFinishReason, StreamEvent};
use codemason_agent::provider::{ModelInfo, Provider};
use codemason_app_core::app::App;
use codemason_app_core::session_map::{Filters, MapSession, Work, snapshot};
use codemason_app_core::sessions_sidebar_state::{SidebarRow, build_rows, refresh_if_dirty};
use codemason_app_core::status_text;
use codemason_config::{Capabilities, Cost};
use codemason_storage::RunOwner;
use codemason_types::{JobSource, RunOutcome, RunTrigger, ScheduledRun};
use tokio::sync::Semaphore;

mod slash_support;
mod support;

/// The model every agent of these tests runs on.
const CONFIG: &str =
    r#"{ "defaultAgent": "general", "agent": { "general": { "model": "ollama/gated" } } }"#;

/// A model that answers each request once the gate has a permit for it.
#[derive(Clone)]
struct Gated(Arc<Semaphore>);

#[async_trait::async_trait]
impl LlmClient for Gated {
    async fn chat(
        &self,
        _request: ChatRequest,
    ) -> anyhow::Result<Pin<Box<dyn futures::Stream<Item = StreamEvent> + Send>>> {
        self.0.acquire().await?.forget();
        Ok(Box::pin(futures::stream::iter([
            StreamEvent::TextDelta {
                text: "the report".to_string(),
            },
            StreamEvent::Finish {
                reason: LlmFinishReason::Stop,
            },
        ])))
    }
}

#[async_trait::async_trait]
impl Provider for Gated {
    fn id(&self) -> &'static str {
        "ollama"
    }

    fn name(&self) -> &'static str {
        "Gated Mock Ollama"
    }

    fn default_models(&self) -> Vec<ModelInfo> {
        vec![ModelInfo {
            id: "gated".to_string(),
            provider_id: "ollama".to_string(),
            name: "Gated".to_string(),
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
    ) -> anyhow::Result<Box<dyn LlmClient>> {
        Ok(Box::new(self.clone()))
    }
}

/// An app that can run agents, in a project of its own.
struct Rig {
    app: App,
    gate: Arc<Semaphore>,
    // Dropped in this order: the lock goes last.
    _env: slash_support::EnvGuard,
    project: tempfile::TempDir,
    _lock: std::sync::MutexGuard<'static, ()>,
}

impl Rig {
    fn new() -> Self {
        let (lock, env, project) = slash_support::enter_project(CONFIG);
        let gate = Arc::new(Semaphore::new(0));
        let mut app = support::make_app_with_provider(Box::new(Gated(Arc::clone(&gate))));
        support::attach_runtime(&mut app, 60);
        Self {
            app,
            gate,
            _env: env,
            project,
            _lock: lock,
        }
    }

    fn add(&mut self, id: &str) {
        let added = self
            .app
            .scheduled_add(id, "general", "every 1h", "write it", true);
        added.expect("add the job");
    }

    /// When the first job is next due.
    fn next_due(&self) -> String {
        let jobs = self.app.scheduled_jobs().expect("read the jobs");
        jobs[0].next_due.expect("a due time").to_string()
    }

    /// The runs of job `id`, newest first.
    fn runs(&self, id: &str) -> Vec<ScheduledRun> {
        let runs = self
            .app
            .storage
            .list_scheduled_runs(JobSource::App, id, 100);
        runs.expect("list the runs")
    }

    /// Lets one request through and waits until no run of `id` is live.
    async fn finish(&self, id: &str) -> Vec<ScheduledRun> {
        self.gate.add_permits(1);
        for _ in 0..1000 {
            if self.runs(id).iter().all(ScheduledRun::is_terminal) {
                return self.runs(id);
            }
            tokio::time::sleep(Duration::from_millis(20)).await;
        }
        panic!("the run of `{id}` did not end: {:?}", self.runs(id));
    }
}

/// The name `folder` is stored under.
fn stored(folder: &Path) -> String {
    let folder = dunce::canonicalize(folder).expect("canonical");
    folder.display().to_string()
}

// ---------------------------------------------------------------------------
// Run now
// ---------------------------------------------------------------------------

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_job_keeps_the_folder_it_was_added_in() {
    let mut rig = Rig::new();
    let a = stored(rig.project.path());
    rig.add("report");
    let b = crate::test_temp_dir().expect("project B");
    rig.app.cwd_path = b.path().to_path_buf();

    rig.app.scheduled_run_now("report").await.expect("run now");
    let runs = rig.finish("report").await;

    assert_eq!(
        runs[0].outcome,
        Some(RunOutcome::Success),
        "{:?}",
        runs[0].detail
    );
    assert_eq!(runs[0].directory, a);
    let session = runs[0].session_id.as_deref().expect("a session");
    let session = rig.app.storage.get_session(session).expect("read");
    assert_eq!(session.expect("the session").directory, a);
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn run_now_answers_before_the_run_ends() {
    let mut rig = Rig::new();
    rig.add("report");
    let due = rig.next_due();

    let line = rig.app.scheduled_run_now("report").await.expect("run now");

    let run = rig.runs("report").remove(0);
    assert!(!run.is_terminal(), "{run:?}");
    assert_eq!(run.trigger, RunTrigger::Manual);
    assert_eq!(
        line,
        format!("Scheduled job `report` started now (run `{}`).", run.id)
    );
    let ended = rig.finish("report").await;
    assert_eq!(ended[0].outcome, Some(RunOutcome::Success));
    assert_eq!(rig.next_due(), due);
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn run_now_refuses_a_running_job() {
    let mut rig = Rig::new();
    rig.add("report");
    rig.app.scheduled_run_now("report").await.expect("run now");

    let refused = rig.app.scheduled_run_now("report").await;

    assert_eq!(refused, Err("`report` is already running".to_string()));
    assert_eq!(rig.finish("report").await.len(), 1);
}

#[tokio::test]
async fn run_now_refuses_what_it_cannot_start() {
    let mut rig = Rig::new();
    let added = rig
        .app
        .scheduled_add("report", "reporter", "every 1h", "write it", true);
    added.expect("add the job");
    let paused = rig.app.scheduled_set_enabled("report", false);
    paused.expect("pause the job");

    let no_agent = rig.app.scheduled_run_now("report").await;
    let no_job = rig.app.scheduled_run_now("nope").await;

    assert_eq!(
        no_agent,
        Err("No agent named `reporter` is available in this project.".to_string())
    );
    assert_eq!(no_job, Err("no scheduled job `nope`".to_string()));
    assert_eq!(rig.runs("report"), []);

    // An agent of the job's own folder will do, whatever project is open.
    let config = CONFIG.replace("\"general\": {", "\"reporter\": {");
    std::fs::write(rig.project.path().join(".codemason/codemason.json"), config).expect("config");
    codemason_config::Config::invalidate_load_cache();
    let b = crate::test_temp_dir().expect("project B");
    rig.app.cwd_path = b.path().to_path_buf();
    rig.app.scheduled_run_now("report").await.expect("run now");
    let runs = rig.finish("report").await;
    assert_eq!(runs.len(), 1);
}

// ---------------------------------------------------------------------------
// The log
// ---------------------------------------------------------------------------

#[tokio::test]
async fn the_log_shows_how_runs_ended() {
    let mut app = support::make_app();
    let owner = RunOwner {
        token: "engine",
        now_ms: chrono::Utc::now().timestamp_millis(),
        stale_before_ms: 0,
    };
    let start = |id: &str, source, job: &str, trigger| {
        let run = ScheduledRun::start(
            id.to_string(),
            source,
            job.to_string(),
            "/work".to_string(),
            trigger,
            "local".to_string(),
        );
        let recorded = app.storage.start_scheduled_run(&run, owner);
        assert!(recorded.expect("record the run"));
    };
    start("run-1", JobSource::App, "nightly", RunTrigger::Schedule);
    let finished = app.storage.finish_scheduled_run(
        "run-1",
        owner.token,
        RunOutcome::Error,
        Some("a | b\nfailed"),
        None,
    );
    assert!(finished.expect("finish the run"));
    start("run-2", JobSource::App, "digest", RunTrigger::Manual);
    start("run-3", JobSource::Config, "hook", RunTrigger::Webhook);
    app.session.session_id = Some("log".to_string());

    app.execute_slash_command("/scheduled log").await;

    assert_eq!(app.status, status_text::SCHEDULED_LOG);
    let text = slash_support::last_message(&app);
    let rows: Vec<&str> = text.lines().filter(|line| line.contains('`')).collect();
    assert_eq!(rows.len(), 3, "{text}");
    assert!(
        rows[0].ends_with("| `hook` | config | webhook | running | local | - |"),
        "{text}"
    );
    assert!(
        rows[1].ends_with("| `digest` | app | manual | running | local | - |"),
        "{text}"
    );
    assert!(
        rows[2].ends_with(r"| `nightly` | app | schedule | error | local | a \| b failed |"),
        "{text}"
    );

    app.execute_slash_command("/scheduled log nightly").await;
    let text = slash_support::last_message(&app);
    assert!(
        text.contains("nightly") && !text.contains("digest"),
        "{text}"
    );
    app.execute_slash_command("/scheduled log hook").await;
    let text = slash_support::last_message(&app);
    assert!(text.contains("hook") && !text.contains("nightly"), "{text}");
    app.execute_slash_command("/scheduled log nope").await;
    assert_eq!(app.status, status_text::SCHEDULED_LOG_EMPTY);
}

// ---------------------------------------------------------------------------
// The session
// ---------------------------------------------------------------------------

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_reset_empties_the_open_view() {
    let mut rig = Rig::new();
    rig.add("report");
    rig.app
        .scheduled_run_now("report")
        .await
        .expect("first run");
    let session = rig.finish("report").await.remove(0).session_id;
    let session = session.expect("a session");
    rig.app.switch_to_session(&session).expect("open the view");
    let shown = |app: &App| -> Vec<String> {
        let messages = app.session.messages.iter();
        messages.map(|message| message.id.clone()).collect()
    };
    let before = shown(&rig.app);
    assert_ne!(before, [] as [String; 0]);
    let mut events = rig.app.event_bus.subscribe();

    rig.app
        .scheduled_run_now("report")
        .await
        .expect("second run");

    // What the window does with the events until the history is reset.
    let deadline = Duration::from_secs(20);
    let emptied = tokio::time::timeout(deadline, async {
        loop {
            let event = events.recv().await.expect("event");
            let reset = matches!(event, Event::SessionHistoryReset { .. });
            rig.app.handle_event(event).await;
            if reset {
                break;
            }
        }
    });
    emptied.await.expect("the history is reset");
    let after = shown(&rig.app);
    assert!(!before.iter().any(|id| after.contains(id)), "{after:?}");
    rig.finish("report").await;
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_job_session_appears_once_with_a_clock() {
    let mut rig = Rig::new();
    rig.app.sidebar.visible = true;
    rig.add("report");
    for _ in 0..2 {
        rig.app.scheduled_run_now("report").await.expect("run now");
        rig.finish("report").await;
    }

    rig.app.sidebar.dirty = true;
    refresh_if_dirty(&mut rig.app);

    let rows = build_rows(&rig.app);
    let clocks: Vec<&String> = rows
        .iter()
        .filter_map(|row| match row {
            SidebarRow::Session {
                title,
                scheduled: true,
                ..
            } => Some(title),
            _ => None,
        })
        .collect();
    assert_eq!(clocks, ["report"], "{rows:?}");
}

/// The card of session `id` on a map with the filters it starts with, and how many
/// sessions work.
fn card(app: &mut App, id: &str) -> (Option<MapSession>, usize) {
    app.sidebar.dirty = true;
    let map = snapshot(app, Filters::default());
    let mut sessions = map.projects.into_iter().flat_map(|p| p.sessions);
    (sessions.find(|s| s.id == id), map.counts.working)
}

/// The session of a job is not open, so no view tells that its run is live.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn the_map_shows_a_running_job_as_working() {
    let mut rig = Rig::new();
    rig.add("report");
    rig.app.scheduled_run_now("report").await.expect("run now");

    let deadline = Duration::from_secs(20);
    let running = tokio::time::timeout(deadline, async {
        while rig.app.active_tasks.is_empty() {
            tokio::time::sleep(Duration::from_millis(20)).await;
            rig.app.poll_active_tasks_reconcile();
        }
    });
    running.await.expect("the app learns of the run");
    let session = rig.runs("report").remove(0).session_id.expect("a session");
    let (shown, working) = card(&mut rig.app, &session);
    let shown = shown.expect("a running job is shown");
    assert_eq!((shown.work, working), (Work::Working, 1));
    assert!(shown.since.is_some(), "the card tells for how long");

    rig.finish("report").await;
    let ended = tokio::time::timeout(deadline, async {
        while !rig.app.active_tasks.is_empty() {
            tokio::time::sleep(Duration::from_millis(20)).await;
            rig.app.poll_active_tasks_reconcile();
        }
    });
    ended.await.expect("the app learns of the end");
    assert_eq!(card(&mut rig.app, &session), (None, 0));
}

//! A turn that failed never completes a task of a `/spec impl` run: the run
//! stays where it is, paused, until the user takes it up again.
//!
//! The turns go through a real processor, whose events the app gets in the
//! order they were published. Specs are written under the git-ignored
//! `target/temp/` tree only.
#![allow(clippy::await_holding_lock, clippy::future_not_send)]

use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::pin::Pin;
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
use std::time::Duration;

use crate::term_events::CrosstermAppExt;
use crate::term_events::{KeyCode, KeyEvent, KeyModifiers};
use codemason_agent::event::{Event, FinishReason};
use codemason_agent::llm::{ChatRequest, LlmClient, LlmFinishReason, StreamEvent};
use codemason_agent::provider::{ModelInfo, Provider};
use codemason_agent::session::processor::CachedConfig;
use codemason_app_core::app::{App, ConfiguredProvider, ProviderSource};
use codemason_app_core::session_map::{SpecRunState, Waiting, Work};
use codemason_config::{
    AcpAgentConfig, AcpConfig, BackendConfig, Capabilities, Config, Cost, ExecutionBackend,
};
use codemason_types::Role;
use tokio::sync::broadcast::Receiver;

use crate::test_session_map::{ALL, fresh, run_spec, session, turn_ends, turn_starts};

#[path = "support/mod.rs"]
mod support;

/// Why a turn fails.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Fault {
    /// The model client cannot be created.
    Client,
    /// The remote backend cannot be reached.
    Remote,
    /// The external ACP agent cannot be started.
    Acp,
    /// The external ACP agent hangs until the user stops it.
    AcpHangs,
    /// Nothing is wrong.
    None,
}

/// The switch and the counter of a [`Scripted`] provider.
#[derive(Default)]
struct Script {
    /// No client can be created while this is set.
    broken: AtomicBool,
    /// How often a client was asked for.
    asked: AtomicUsize,
}

/// A provider that needs no key; its model answers `done`.
struct Scripted(Arc<Script>);

struct Answers;

#[async_trait::async_trait]
impl LlmClient for Answers {
    async fn chat(
        &self,
        _request: ChatRequest,
    ) -> anyhow::Result<Pin<Box<dyn futures::Stream<Item = StreamEvent> + Send>>> {
        Ok(Box::pin(futures::stream::iter([
            StreamEvent::TextDelta {
                text: "done".to_string(),
            },
            StreamEvent::Finish {
                reason: LlmFinishReason::Stop,
            },
        ])))
    }
}

#[async_trait::async_trait]
impl Provider for Scripted {
    fn id(&self) -> &'static str {
        "ollama"
    }

    fn name(&self) -> &'static str {
        "Scripted"
    }

    fn default_models(&self) -> Vec<ModelInfo> {
        vec![ModelInfo {
            id: "scripted".to_string(),
            provider_id: "ollama".to_string(),
            name: "Scripted".to_string(),
            cost: Cost {
                input: 0.0,
                output: 0.0,
            },
            capabilities: Capabilities {
                reasoning: false,
                streaming: true,
                vision: false,
                tool_use: true,
                thinking_levels: vec![],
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
        self.0.asked.fetch_add(1, Ordering::SeqCst);
        anyhow::ensure!(!self.0.broken.load(Ordering::SeqCst), "no client");
        Ok(Box::new(Answers))
    }
}

/// An ACP agent that answers the handshake, starts to reply and then hangs.
const HANGING_AGENT: &str = r#"
import sys, json

def send(obj):
    sys.stdout.write(json.dumps({"jsonrpc": "2.0", **obj}) + "\n")
    sys.stdout.flush()

for line in sys.stdin:
    req = json.loads(line)
    if req["method"] == "session/prompt":
        send({"method": "session/update", "params": {"sessionId": "s-1", "update": {
            "sessionUpdate": "agent_message_chunk",
            "content": {"type": "text", "text": "partial"}}}})
    else:
        send({"id": req["id"], "result": {"protocolVersion": 1, "sessionId": "s-1"}})
"#;

/// The config under which a turn has `fault`.
fn config(fault: Fault) -> Config {
    let mut config = Config::default();
    match fault {
        Fault::Client | Fault::None => {}
        Fault::Remote => {
            // Reserved and released, so nothing listens there.
            let port = std::net::TcpListener::bind("127.0.0.1:0").expect("port");
            let url = format!("http://{}", port.local_addr().expect("address"));
            config.execution_backend = Some(ExecutionBackend::Config(BackendConfig {
                id: "gone".to_string(),
                kind: "remote".to_string(),
                url: Some(url),
                api_key: Some("test-key".to_string()),
                ..BackendConfig::default()
            }));
        }
        Fault::Acp | Fault::AcpHangs => {
            let (command, args) = if fault == Fault::Acp {
                ("/nonexistent/acp-agent", Vec::new())
            } else {
                ("python3", ["-c", HANGING_AGENT].map(String::from).to_vec())
            };
            let agent = |id: &str| AcpAgentConfig {
                id: id.to_string(),
                name: None,
                enabled: true,
                command: command.to_string(),
                args: args.clone(),
                env: HashMap::new(),
                cwd: None,
                turn_timeout_secs: 30,
                system_prompt: None,
            };
            config.acp = Some(AcpConfig {
                agents: ["general", "explore"]
                    .map(|id| (id.to_string(), agent(id)))
                    .into(),
                ..AcpConfig::default()
            });
        }
    }
    config
}

/// An app with a spec run in session `s`, and what its turns publish.
struct Run {
    app: App,
    bus: Receiver<Event>,
    script: Arc<Script>,
    plan: PathBuf,
    /// The first and the last rank of the task or group that is dispatched.
    ranks: (usize, usize),
    _temp: tempfile::TempDir,
    _env: std::sync::MutexGuard<'static, ()>,
}

impl Run {
    /// Session `s` is focused and its run, on task 2 of 3 or on the group of
    /// the first two, has not been dispatched.
    async fn new(fault: Fault, parallel: bool) -> Self {
        let env = crate::global_env_lock();
        let temp = crate::test_temp_dir().expect("scratch dir");
        let script = Arc::new(Script::default());
        let mut app = support::make_app_with_provider(Box::new(Scripted(Arc::clone(&script))));
        let dir = temp.path().display().to_string();
        app.cwd_path = temp.path().to_path_buf();
        app.cwd = dir.clone();
        app.session.session_id = None;
        for id in ["s", "other"] {
            app.storage.create_session(id, &dir).expect("session");
        }
        let specs_root = run_spec(&mut app, "s", temp.path(), parallel).await;
        app.switch_to_session("s").expect("open it");
        app.session.selected_model = Some("ollama/scripted".to_string());
        let bus = app.event_bus.subscribe();
        let run = Self {
            app,
            bus,
            script,
            plan: specs_root.join("sample/PLAN.md"),
            ranks: if parallel { (1, 2) } else { (2, 2) },
            _temp: temp,
            _env: env,
        };
        run.configure(fault);
        run
    }

    /// Makes the turns that follow have `fault`.
    fn configure(&self, fault: Fault) {
        *self.app.session_processor.cached_config.lock() = Some(CachedConfig {
            config: Arc::new(config(fault)),
            file_mtimes: Vec::new(),
            env_overrides_present: false,
            load_error: None,
        });
        let broken = fault == Fault::Client;
        self.script.broken.store(broken, Ordering::SeqCst);
    }

    /// Sends the prompt of the current task, as the driver does.
    fn dispatch(&mut self) {
        let (first, last) = self.ranks;
        let run = self.app.session.spec_impl_state.as_ref().expect("run");
        let prompt = run.runner.task_prompt(first).expect("prompt");
        self.app
            .dispatch_spec_impl_task(prompt, "sample", first, last, 3);
    }

    /// Hands the app every event until no turn of `s` runs and none came for a
    /// while.
    async fn settle(&mut self) {
        let deadline = tokio::time::Instant::now() + Duration::from_secs(60);
        loop {
            assert!(tokio::time::Instant::now() < deadline, "the turn ends");
            match tokio::time::timeout(Duration::from_millis(500), self.bus.recv()).await {
                Ok(event) => self.app.handle_event(event.expect("an event")).await,
                Err(_) if self.view().is_processing || self.view().cancel_flag.is_some() => {}
                Err(_) => return,
            }
        }
    }

    /// Hands the app every event until the turn of `s` has started to reply,
    /// then stops it, and returns the notices that came until it had ended.
    async fn stop_while_it_replies(&mut self) -> Vec<String> {
        let wait = Duration::from_secs(60);
        loop {
            let event = tokio::time::timeout(wait, self.bus.recv()).await;
            let event = event.expect("the agent replies").expect("an event");
            let replies = matches!(event, Event::TextDelta { .. });
            self.app.handle_event(event).await;
            if replies {
                break;
            }
        }
        let mut notices = self.app.event_bus.subscribe();
        let flag = self.view().cancel_flag.as_ref().expect("a turn runs");
        flag.store(true, Ordering::Relaxed);
        self.settle().await;
        std::iter::from_fn(|| notices.try_recv().ok())
            .filter_map(|event| match event {
                Event::AgentNotice { message, .. } => Some(message),
                _ => None,
            })
            .collect()
    }

    /// The view of `s`, focused or not.
    fn view(&self) -> &codemason_app_core::app::SessionView {
        let is_s =
            |view: &&codemason_app_core::app::SessionView| view.session_id.as_deref() == Some("s");
        std::iter::once(&self.app.session)
            .chain(self.app.background.iter())
            .find(is_s)
            .expect("s is open")
    }

    fn plan(&self) -> String {
        read(&self.plan)
    }

    /// How many prompts `s` was sent.
    fn prompts(&self) -> usize {
        let messages = self.view().messages.iter();
        messages.filter(|m| m.role == Role::User).count()
    }

    /// The run is where it was, waits for the user, and has written nothing.
    fn assert_paused(&mut self, plan: &str, case: &str) {
        assert_eq!(self.plan(), plan, "{case}: PLAN.md is as it was");
        assert_eq!(self.prompts(), 1, "{case}: no other task is sent");
        let first = self.ranks.0;
        let view = self.view();
        let rank = view.spec_impl_state.as_ref().map(|run| run.current_rank);
        assert_eq!(rank, Some(first), "{case}: the run stays");
        assert!(view.spec_settled.is_none(), "{case}: it is not settled");
        let map = fresh(&mut self.app, ALL);
        let run = session(&map, "s").spec_run.as_ref().expect("run card");
        assert_eq!(run.state, SpecRunState::Paused, "{case}");
        let wait = Waiting::SpecRun {
            session_id: "s".to_string(),
        };
        assert_eq!(map.waiting, [wait], "{case}");
        let events: Vec<_> = self.app.session_map.events.iter().collect();
        assert!(events.is_empty(), "{case}: nothing is done: {events:?}");
    }
}

fn read(path: &Path) -> String {
    std::fs::read_to_string(path).expect("PLAN.md")
}

/// Runs the current task of a run whose turns have `fault`; it has to pause.
async fn fails(fault: Fault, parallel: bool, in_background: bool) -> Run {
    let mut run = Run::new(fault, parallel).await;
    let plan = run.plan();
    run.dispatch();
    if in_background {
        run.app.switch_to_session("other").expect("leave it");
    }
    run.settle().await;
    let case = format!("{fault:?}, parallel: {parallel}, in background: {in_background}");
    run.assert_paused(&plan, &case);
    run
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_failed_client_never_completes_a_spec_task() {
    let run = Box::pin(fails(Fault::Client, false, false)).await;
    assert_eq!(run.script.asked.load(Ordering::SeqCst), 1);
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_failed_remote_turn_never_completes_a_spec_task() {
    Box::pin(fails(Fault::Remote, false, false)).await;
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_failed_acp_turn_never_completes_a_spec_task() {
    Box::pin(fails(Fault::Acp, false, false)).await;
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_failed_turn_in_the_background_never_completes_a_spec_task() {
    for fault in [Fault::Client, Fault::Remote, Fault::Acp] {
        Box::pin(fails(fault, false, true)).await;
    }
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_failed_turn_never_completes_a_parallel_group() {
    for fault in [Fault::Client, Fault::Remote, Fault::Acp] {
        for in_background in [false, true] {
            Box::pin(fails(fault, true, in_background)).await;
        }
    }
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_failed_spec_run_can_be_continued() {
    for fault in [Fault::Client, Fault::Remote, Fault::Acp] {
        let mut run = Box::pin(fails(fault, false, false)).await;
        run.configure(Fault::None);
        run.app.configured_provider = Some(ConfiguredProvider {
            id: "ollama".to_string(),
            name: "Scripted".to_string(),
            source: ProviderSource::Database,
        });
        run.app.session.input = "go on".to_string();
        run.app.session.input_cursor = 5;
        let enter = KeyEvent::new(KeyCode::Enter, KeyModifiers::NONE);
        run.app.handle_key_event(enter).await;
        run.settle().await;

        let plan = run.plan();
        assert_eq!(
            plan.matches("| completed (").count(),
            2,
            "{fault:?}: {plan}"
        );
        assert!(run.app.session.spec_impl_state.is_none(), "{fault:?}");
        let settled = run.app.session.spec_settled.as_ref().expect("settled");
        assert_eq!((settled.done, settled.total), (3, 3), "{fault:?}");
        assert_eq!(run.prompts(), 3, "{fault:?}: task 2, `go on`, task 3");
    }
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_good_turn_still_completes_a_spec_task() {
    for parallel in [false, true] {
        let mut run = Box::pin(Run::new(Fault::None, parallel)).await;
        run.dispatch();
        run.settle().await;
        let done = if parallel { 3 } else { 2 };
        let plan = run.plan();
        assert_eq!(plan.matches("| completed (").count(), done, "{plan}");
        assert!(run.app.session.spec_impl_state.is_none(), "it finished");
        assert_eq!(run.prompts(), 2, "the task or group, then task 3");
    }
}

/// A tool that hangs is reported as an error of the agent, and the turn goes
/// on.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_good_turn_with_a_reported_error_still_completes_a_spec_task() {
    for focused in [true, false] {
        let mut run = Box::pin(Run::new(Fault::None, false)).await;
        if !focused {
            run.app.switch_to_session("other").expect("leave it");
        }
        turn_starts(&mut run.app, "s").await;
        run.app
            .handle_event(Event::AgentError {
                session_id: "s".to_string(),
                error: "tool watchdog timed out".to_string(),
            })
            .await;
        turn_ends(&mut run.app, "s", FinishReason::Stop).await;
        let plan = run.plan();
        assert_eq!(plan.matches("| completed (").count(), 1, "{plan}");
        let rank = run.view().spec_impl_state.as_ref().map(|r| r.current_rank);
        assert_eq!(rank, Some(3), "focused: {focused}");
    }
}

/// The user pressed Stop, and the turn failed before it saw that.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_failed_turn_that_was_being_stopped_is_paused() {
    let mut run = Box::pin(Run::new(Fault::Client, false)).await;
    let plan = run.plan();
    run.dispatch();
    stop(&mut run.app);
    run.settle().await;
    run.assert_paused(&plan, "stopped");
}

/// Asks the turn of the focused session to stop.
fn stop(app: &mut App) {
    let flag = app.session.cancel_flag.as_ref().expect("a turn runs");
    flag.store(true, Ordering::Relaxed);
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_stopped_acp_turn_pauses_the_spec_run_and_has_not_failed() {
    for parallel in [false, true] {
        for in_background in [false, true] {
            let mut run = Box::pin(Run::new(Fault::AcpHangs, parallel)).await;
            let plan = run.plan();
            run.dispatch();
            if in_background {
                run.app.switch_to_session("other").expect("leave it");
            }
            run.stop_while_it_replies().await;
            let case = format!("parallel: {parallel}, in background: {in_background}");
            let map = fresh(&mut run.app, ALL);
            assert_ne!(session(&map, "s").work, Work::Failed, "{case}");
            run.assert_paused(&plan, &case);
            assert!(run.view().agent_halted, "{case}: halted, as when stopped");
        }
    }
}

/// `/spec add` writes the plan anew in a second turn.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_stopped_spec_add_sends_no_second_turn() {
    let mut run = Box::pin(Run::new(Fault::AcpHangs, false)).await;
    run.app.session.spec_impl_state = None;
    let add = "/spec add sample another feature";
    run.app.execute_slash_command(add).await;
    run.stop_while_it_replies().await;
    let stored = run.app.storage.get_messages("s").expect("messages");
    let prompts = stored.iter().filter(|m| m.role == Role::User).count();
    assert_eq!(prompts, 1, "the user stopped it");
}

/// Sets the GitLab instance of the process, and forgets it when dropped.
struct GitLab;

impl GitLab {
    /// The caller holds the lock of the environment.
    #[allow(unsafe_code)]
    fn at(url: &str) -> Self {
        // SAFETY: the caller's lock keeps every other test off the environment.
        unsafe {
            std::env::set_var("GITLAB_URL", url);
            std::env::set_var("GITLAB_TOKEN", "test-token");
        }
        Self
    }
}

impl Drop for GitLab {
    #[allow(unsafe_code)]
    fn drop(&mut self) {
        // SAFETY: as in `at`; it is dropped before the lock is released.
        unsafe {
            std::env::remove_var("GITLAB_URL");
            std::env::remove_var("GITLAB_TOKEN");
        }
    }
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_stopped_reverse_reports_no_prompt() {
    let mut run = Box::pin(Run::new(Fault::AcpHangs, false)).await;
    run.app.session.spec_impl_state = None;
    // Every request gets an empty project.
    let server = axum::Router::new().fallback(|| async { axum::Json(serde_json::json!({})) });
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await;
    let listener = listener.expect("port");
    let url = format!("http://{}", listener.local_addr().expect("address"));
    let server = tokio::spawn(async move { axum::serve(listener, server).await });
    // env-isolation: `Run` holds the crate's lock.
    let _gitlab = GitLab::at(&url);
    let args = "gitlab:group/project --create copy";
    codemason_app_core::app::reverse_command_for_tests(&mut run.app, args);
    let notices = run.stop_while_it_replies().await;
    server.abort();
    let done: Vec<_> = notices
        .iter()
        .filter(|notice| notice.starts_with("reverse: "))
        .collect();
    assert!(done.is_empty(), "the user stopped it: {done:?}");
}

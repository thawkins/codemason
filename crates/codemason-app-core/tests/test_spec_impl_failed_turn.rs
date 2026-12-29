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

/// Why a turn fails, or what else keeps it from ending well.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Fault {
    /// The model client cannot be created.
    Client,
    /// The remote backend cannot be reached.
    Remote,
    /// The external ACP agent cannot be started.
    Acp,
    /// The external ACP agent hangs until the user stops it.
    AcpHangs,
    /// The model refuses the request.
    Refused,
    /// The stream of the reply breaks in the middle.
    Broken,
    /// The model never comes to an end within the steps it has.
    Steps,
    /// The reply of the model is longer than it may be.
    Length,
    /// The context window of the model is full.
    Window,
    /// The reply of the model stops without a word why.
    Silent,
    /// The content filter of the provider stops the reply.
    Blocked,
    /// As [`Self::Steps`], on a remote server.
    RemoteSteps,
    /// As [`Self::Length`], on a remote server.
    RemoteLength,
    /// As [`Self::Window`], on a remote server.
    RemoteWindow,
    /// As [`Self::Blocked`], on a remote server.
    RemoteBlocked,
    /// As [`Self::Steps`], by an external ACP agent.
    AcpSteps,
    /// As [`Self::Length`], by an external ACP agent.
    AcpLength,
    /// The turn fails on a remote server that can be reached.
    RemoteFails,
    /// The external ACP agent refuses to go on.
    AcpRefuses,
    /// The model says with `agent_complete` that it is done.
    Completes,
    /// Nothing is wrong.
    None,
}

/// The switch and the counter of a [`Scripted`] provider.
#[derive(Default)]
pub struct Script {
    /// No client can be created while this is set.
    broken: AtomicBool,
    /// How often a client was asked for.
    asked: AtomicUsize,
    /// What the model answers: the fault whose reply it is.
    reply: std::sync::Mutex<Option<Fault>>,
}

/// A provider that needs no key; its model answers `done`.
struct Scripted(Arc<Script>);

/// Its client, which is kept from one turn to the next.
struct Answers(Arc<Script>);

#[async_trait::async_trait]
impl LlmClient for Answers {
    async fn chat(
        &self,
        _request: ChatRequest,
    ) -> anyhow::Result<Pin<Box<dyn futures::Stream<Item = StreamEvent> + Send>>> {
        let tool = |name: &str, args: serde_json::Value| {
            let id = "call".to_string();
            vec![
                StreamEvent::ToolCallStart {
                    id: id.clone(),
                    name: name.to_string(),
                },
                StreamEvent::ToolCallDelta {
                    id: id.clone(),
                    args_json: args.to_string(),
                },
                StreamEvent::ToolCallEnd { id },
                StreamEvent::Finish {
                    reason: LlmFinishReason::ToolUse,
                },
            ]
        };
        let text = |text: &str| StreamEvent::TextDelta {
            text: text.to_string(),
        };
        let fault = *self.0.reply.lock().expect("reply");
        let events = match fault {
            Some(Fault::Refused) => anyhow::bail!("HTTP 400: invalid_request_error"),
            Some(Fault::Broken) => vec![
                text("partial"),
                StreamEvent::Error {
                    message: "invalid_request_error: overloaded".to_string(),
                },
            ],
            Some(Fault::Steps) => tool("read", serde_json::json!({"path": "missing.txt"})),
            Some(Fault::Completes) => {
                tool("agent_complete", serde_json::json!({"summary": "done"}))
            }
            Some(Fault::Length) => vec![
                text("partial"),
                StreamEvent::Finish {
                    reason: LlmFinishReason::Length,
                },
            ],
            Some(Fault::Window) => vec![
                text("partial"),
                StreamEvent::Finish {
                    reason: LlmFinishReason::ContextWindow,
                },
            ],
            Some(Fault::Blocked) => vec![
                text("partial"),
                StreamEvent::Finish {
                    reason: LlmFinishReason::ContentFilter,
                },
            ],
            Some(Fault::Silent) => vec![text("partial")],
            _ => vec![
                text("done"),
                StreamEvent::Finish {
                    reason: LlmFinishReason::Stop,
                },
            ],
        };
        Ok(Box::pin(futures::stream::iter(events)))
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
        Ok(Box::new(Answers(Arc::clone(&self.0))))
    }
}

/// An ACP agent that answers the handshake and starts to reply. It then ends
/// the turn with the reason it was started with, or hangs without one.
const ACP_AGENT: &str = r#"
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
        if len(sys.argv) > 1:
            send({"id": req["id"], "result": {"stopReason": sys.argv[1]}})
    else:
        send({"id": req["id"], "result": {"protocolVersion": 1, "sessionId": "s-1"}})
"#;

/// The config under which a turn has `fault`.
fn config(fault: Fault, url: Option<&str>) -> Config {
    let mut config = Config::default();
    match fault {
        Fault::Client
        | Fault::Refused
        | Fault::Broken
        | Fault::Steps
        | Fault::Length
        | Fault::Window
        | Fault::Silent
        | Fault::Blocked
        | Fault::Completes
        | Fault::None => {}
        Fault::Remote
        | Fault::RemoteSteps
        | Fault::RemoteLength
        | Fault::RemoteWindow
        | Fault::RemoteBlocked
        | Fault::RemoteFails => {
            let url = url.map_or_else(
                || {
                    // Reserved and released, so nothing listens there.
                    let port = std::net::TcpListener::bind("127.0.0.1:0").expect("port");
                    format!("http://{}", port.local_addr().expect("address"))
                },
                str::to_string,
            );
            config.execution_backend = Some(ExecutionBackend::Config(BackendConfig {
                id: "gone".to_string(),
                kind: "remote".to_string(),
                url: Some(url),
                api_key: Some("test-key".to_string()),
                ..BackendConfig::default()
            }));
        }
        Fault::Acp | Fault::AcpHangs | Fault::AcpSteps | Fault::AcpLength | Fault::AcpRefuses => {
            let command = if fault == Fault::Acp {
                "/nonexistent/acp-agent"
            } else {
                "python3"
            };
            let mut args = ["-c", ACP_AGENT].map(String::from).to_vec();
            match fault {
                Fault::AcpSteps => args.push("max_turn_requests".to_string()),
                Fault::AcpLength => args.push("max_tokens".to_string()),
                Fault::AcpRefuses => args.push("refusal".to_string()),
                _ => {}
            }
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
                agents: ["general", "explore", "plan"]
                    .map(|id| (id.to_string(), agent(id)))
                    .into(),
                ..AcpConfig::default()
            });
        }
    }
    config
}

/// A remote server whose every turn ends as `fault` says, or `None` when that is
/// not the fault of one.
async fn faulty_server(fault: Fault) -> Option<String> {
    let end = match fault {
        // As the server ends it: with the reason of the last step it took.
        Fault::RemoteSteps => {
            "event: agent_error\ndata: {\"error\":\"Reached maximum steps (2)\"}\n\n\
             event: turn_cut_off\ndata: {\"message_id\":\"m\",\"cause\":\"step_limit\"}\n\n\
             event: message_end\ndata: {\"message_id\":\"m\",\"reason\":\"tool_use\"}\n\n"
        }
        Fault::RemoteLength => {
            "event: text_delta\ndata: {\"text\":\"partial\"}\n\n\
             event: message_end\ndata: {\"message_id\":\"m\",\"reason\":\"length\"}\n\n"
        }
        Fault::RemoteWindow => {
            "event: text_delta\ndata: {\"text\":\"partial\"}\n\n\
             event: message_end\ndata: {\"message_id\":\"m\",\"reason\":\"context_window\"}\n\n"
        }
        Fault::RemoteBlocked => {
            "event: text_delta\ndata: {\"text\":\"partial\"}\n\n\
             event: message_end\ndata: {\"message_id\":\"m\",\"reason\":\"content_filter\"}\n\n"
        }
        Fault::RemoteFails => {
            "event: message_start\ndata: {\"message_id\":\"m\"}\n\n\
             event: turn_failed\ndata: {\"message_id\":\"m\"}\n\n\
             event: agent_error\ndata: {\"error\":\"no client\"}\n\n\
             event: message_end\ndata: {\"message_id\":\"m\",\"reason\":\"stop\"}\n\n"
        }
        _ => return None,
    };
    let sessions = || async { axum::Json(serde_json::json!({"id": "r-1", "directory": "/r"})) };
    let turn = move || async move { ([("content-type", "text/event-stream")], end) };
    let server = axum::Router::new()
        .route("/sessions", axum::routing::post(sessions))
        .route("/sessions/{id}/messages", axum::routing::post(turn));
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await;
    let listener = listener.expect("port");
    let url = format!("http://{}", listener.local_addr().expect("address"));
    tokio::spawn(async move { axum::serve(listener, server).await });
    Some(url)
}

/// An app with a spec run in session `s`, and what its turns publish.
pub struct Run {
    pub app: App,
    pub bus: Receiver<Event>,
    script: Arc<Script>,
    pub plan: PathBuf,
    /// The first and the last rank of the task or group that is dispatched.
    ranks: (usize, usize),
    _temp: tempfile::TempDir,
    _env: std::sync::MutexGuard<'static, ()>,
}

impl Run {
    /// Session `s` is focused and its run, on task 2 of 3 or on the group of
    /// the first two, has not been dispatched.
    pub async fn new(fault: Fault, parallel: bool) -> Self {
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
        app.session.agent_info.max_steps = Some(2);
        let bus = app.event_bus.subscribe();
        let url = faulty_server(fault).await;
        let run = Self {
            app,
            bus,
            script,
            plan: specs_root.join("sample/PLAN.md"),
            ranks: if parallel { (1, 2) } else { (2, 2) },
            _temp: temp,
            _env: env,
        };
        run.configure_at(fault, url.as_deref());
        run
    }

    /// Makes the turns that follow have `fault`.
    pub fn configure(&self, fault: Fault) {
        self.configure_at(fault, None);
    }

    /// [`Self::configure`] with the `url` of the remote server.
    fn configure_at(&self, fault: Fault, url: Option<&str>) {
        *self.app.session_processor.cached_config.lock() = Some(CachedConfig {
            config: Arc::new(config(fault, url)),
            file_mtimes: Vec::new(),
            env_overrides_present: false,
            load_error: None,
        });
        let broken = fault == Fault::Client;
        self.script.broken.store(broken, Ordering::SeqCst);
        *self.script.reply.lock().expect("reply") = Some(fault);
    }

    /// Sends the prompt of the current task, as the driver does.
    pub fn dispatch(&mut self) {
        let (first, last) = self.ranks;
        let run = self.app.session.spec_impl_state.as_ref().expect("run");
        let prompt = run.runner.task_prompt(first).expect("prompt");
        self.app
            .dispatch_spec_impl_task(prompt, "sample", first, last, 3);
    }

    /// Sends `prompt` to the agent of the focused session, with no task.
    pub fn dispatch_prompt(&mut self, prompt: &str) {
        self.app
            .dispatch_spec_impl_task(prompt.to_string(), "sample", 1, 1, 1);
    }

    /// The user types `go on` in the focused session, and all is well again.
    pub async fn go_on(&mut self) {
        self.type_go_on().await;
        self.settle().await;
    }

    /// [`Self::go_on`], but the turn has only been sent.
    pub async fn type_go_on(&mut self) {
        self.configure(Fault::None);
        self.app.configured_provider = Some(ConfiguredProvider {
            id: "ollama".to_string(),
            name: "Scripted".to_string(),
            source: ProviderSource::Database,
        });
        // The first key closes the cost of the last run, if that is shown.
        let escape = KeyEvent::new(KeyCode::Esc, KeyModifiers::NONE);
        self.app.handle_key_event(escape).await;
        self.app.session.input = "go on".to_string();
        self.app.session.input_cursor = 5;
        let enter = KeyEvent::new(KeyCode::Enter, KeyModifiers::NONE);
        self.app.handle_key_event(enter).await;
    }

    /// Hands the app every event until no turn of `s` runs and none came for a
    /// while.
    pub async fn settle(&mut self) {
        let deadline = tokio::time::Instant::now() + Duration::from_secs(60);
        loop {
            assert!(tokio::time::Instant::now() < deadline, "the turn ends");
            match tokio::time::timeout(Duration::from_millis(500), self.bus.recv()).await {
                Ok(event) => self.app.handle_event(event.expect("an event")).await,
                // A turn that breaks off after its error is ended by the
                // housekeeping, once its task is over.
                Err(_) if self.view().is_processing || self.view().cancel_flag.is_some() => {
                    self.app.resume_queue_after_compaction().await;
                    self.app.poll_background_sessions().await;
                }
                Err(_) => return,
            }
        }
    }

    /// Hands the app every event until the turn of `s` has started to reply,
    /// then stops it, and returns the notices that came until it had ended.
    pub async fn stop_while_it_replies(&mut self) -> Vec<String> {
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
    pub fn view(&self) -> &codemason_app_core::app::SessionView {
        let is_s =
            |view: &&codemason_app_core::app::SessionView| view.session_id.as_deref() == Some("s");
        std::iter::once(&self.app.session)
            .chain(self.app.background.iter())
            .find(is_s)
            .expect("s is open")
    }

    pub fn plan(&self) -> String {
        read(&self.plan)
    }

    /// How many prompts `s` was sent.
    pub fn prompts(&self) -> usize {
        let messages = self.view().messages.iter();
        messages.filter(|m| m.role == Role::User).count()
    }

    /// The run is where it was, waits for the user, and has written nothing.
    pub fn assert_paused(&mut self, plan: &str, case: &str) {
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
    let mut run = Box::pin(Run::new(fault, parallel)).await;
    let plan = run.plan();
    run.dispatch();
    if in_background {
        run.app.switch_to_session("other").expect("leave it");
    }
    run.settle().await;
    let case = format!("{fault:?}, parallel: {parallel}, in background: {in_background}");
    run.assert_paused(&plan, &case);
    let open = if parallel { "T-001, T-002" } else { "T-002" };
    let said = paused_lines(&run);
    assert_eq!(said.len(), 1, "{case}: {said:?}");
    let line = format!("Paused at **{open}**: the turn failed. Send a prompt");
    assert!(said[0].contains(&line), "{case}: {said:?}");
    run
}

/// What the transcript of the run says about it being paused.
fn paused_lines(run: &Run) -> Vec<String> {
    let texts = run.view().messages.iter().map(|m| m.text_content());
    texts.filter(|text| text.contains("Paused")).collect()
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_failed_client_never_completes_a_spec_task() {
    let run = Box::pin(fails(Fault::Client, false, false)).await;
    assert_eq!(run.script.asked.load(Ordering::SeqCst), 1);
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_failed_remote_turn_never_completes_a_spec_task() {
    for fault in [Fault::Remote, Fault::RemoteFails] {
        Box::pin(fails(fault, false, false)).await;
    }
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
        run.go_on().await;

        let plan = run.plan();
        assert_eq!(
            plan.matches("| completed (").count(),
            2,
            "{fault:?}: {plan}"
        );
        assert!(run.app.session.spec_impl_state.is_none(), "{fault:?}");
        let settled = run.app.session.spec_settled.as_ref().expect("settled");
        assert_eq!((settled.done, settled.total), (3, 3), "{fault:?}");
        assert_eq!(run.prompts(), 4, "{fault:?}: task 2 twice, task 3");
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
    // As for any turn that was stopped.
    assert_eq!(paused_lines(&run), Vec::<String>::new());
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

/// The turn ends with its error alone: no `MessageEnd` follows.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn an_error_of_the_model_never_completes_a_spec_task() {
    for fault in [Fault::Refused, Fault::Broken] {
        for (parallel, in_background) in
            [(false, false), (false, true), (true, false), (true, true)]
        {
            Box::pin(fails(fault, parallel, in_background)).await;
        }
    }
}

/// The prompt that continues the run fails as well: that is said once more.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn each_error_of_the_model_is_followed_by_the_line() {
    let mut run = Box::pin(fails(Fault::Refused, false, false)).await;
    turn_starts(&mut run.app, "s").await;
    report_error(&mut run).await;
    assert_eq!(paused_lines(&run).len(), 2);
}

/// What the transcript of `s` says, message by message.
fn transcript(run: &Run) -> Vec<String> {
    let messages = run.view().messages.iter();
    messages.map(|m| m.text_content()).collect()
}

/// Where the only message that contains `text` stands.
fn position(texts: &[String], text: &str) -> usize {
    let mut found = (0..texts.len()).filter(|&at| texts[at].contains(text));
    let first = found.next();
    assert_eq!(found.next(), None, "{text} once: {texts:#?}");
    first.unwrap_or_else(|| panic!("no {text}: {texts:#?}"))
}

/// The turn of the task runs, and holds the flag that this returns.
async fn running(run: &mut Run) -> Arc<AtomicBool> {
    let flag = Arc::new(AtomicBool::new(false));
    turn_starts(&mut run.app, "s").await;
    run.app.session.cancel_flag = Some(Arc::clone(&flag));
    flag
}

/// Hands the app the error `gone` of the turn.
async fn report_error(run: &mut Run) {
    let event = Event::AgentError {
        session_id: "s".to_string(),
        error: "the model is gone".to_string(),
    };
    run.app.handle_event(event).await;
}

/// Puts a prompt of the user into the queue.
fn queue_why(run: &mut Run) {
    run.app
        .session
        .input_queue
        .push_back(codemason_app_core::app::QueuedInput {
            text: "why?".to_string(),
            image_paths: Vec::new(),
            origin: codemason_app_core::app::MessageOrigin::User,
        });
    run.app.configured_provider = Some(ConfiguredProvider {
        id: "ollama".to_string(),
        name: "Scripted".to_string(),
        source: ProviderSource::Database,
    });
}

/// The line stands with its error, and the queued prompt comes after it. This
/// holds when the turn is over as its error is looked at, and when it is not.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn the_line_of_an_error_stands_before_the_queued_prompt() {
    for is_over in [true, false] {
        let mut run = Box::pin(Run::new(Fault::None, false)).await;
        let flag = running(&mut run).await;
        queue_why(&mut run);
        let flag = (!is_over).then_some(flag);
        report_error(&mut run).await;
        if flag.is_some() {
            assert_eq!(paused_lines(&run).len(), 0, "the turn can still go on");
            drop(flag);
            run.app.resume_queue_after_compaction().await;
        }
        let texts = transcript(&run);
        let error = position(&texts, "the model is gone");
        let line = position(&texts, "Paused at **T-002**: the turn failed");
        let prompt = position(&texts, "why?");
        assert!(error < line && line < prompt, "over: {is_over}: {texts:#?}");
    }
}

/// The end of the turn was published before the app looked at its error, and
/// comes after it.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_late_end_leaves_one_line_that_is_right() {
    let failed = || Event::TurnFailed {
        session_id: "s".to_string(),
        message_id: "m-1".to_string(),
    };
    let cut_off = || Event::TurnCutOff {
        session_id: "s".to_string(),
        message_id: "m-1".to_string(),
        cause: codemason_agent::event::CutOff::StepLimit,
    };
    let steps = "the turn reached its limit of steps";
    let cases = [
        (Some(failed()), Some("the turn failed")),
        (Some(cut_off()), Some(steps)),
        (None, None),
    ];
    for (before, why) in cases {
        for queued in [false, true] {
            let case = format!("{why:?}, queued: {queued}");
            let mut run = Box::pin(Run::new(Fault::None, false)).await;
            drop(running(&mut run).await);
            if queued {
                queue_why(&mut run);
            }
            report_error(&mut run).await;
            assert_eq!(paused_lines(&run).len(), 1, "{case}: said at once");
            if let Some(before) = before.clone() {
                run.app.handle_event(before).await;
            }
            turn_ends(&mut run.app, "s", FinishReason::Stop).await;
            // Once the queue has gone on, the run stays paused in any case.
            let why = why.or(queued.then_some("the turn failed"));
            let lines = paused_lines(&run);
            assert_eq!(lines.len(), usize::from(why.is_some()), "{case}: {lines:?}");
            if let Some(why) = why {
                assert!(lines[0].contains(why), "{case}: {lines:?}");
            }
            let rank = run.view().spec_impl_state.as_ref().map(|r| r.current_rank);
            let expected = if why.is_some() { 2 } else { 3 };
            assert_eq!(rank, Some(expected), "{case}");
        }
    }
}

/// A turn that the user stopped says nothing of a pause, whether the Stop came
/// before its error or after it.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn an_error_of_a_stopped_turn_has_no_line() {
    for before in [true, false] {
        let mut run = Box::pin(Run::new(Fault::None, false)).await;
        let flag = running(&mut run).await;
        flag.store(before, Ordering::Relaxed);
        report_error(&mut run).await;
        flag.store(true, Ordering::Relaxed);
        drop(flag);
        run.app.resume_queue_after_compaction().await;
        assert!(run.view().cancel_flag.is_none(), "it is over");
        assert_eq!(paused_lines(&run), Vec::<String>::new(), "before: {before}");
    }
}

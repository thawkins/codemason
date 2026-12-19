//! Drift checks started by the agent loop (spec `driftwatch`, FR-001, FR-003,
//! FR-004, FR-007 to FR-010, FR-022).
//!
//! Each test drives a real `SessionProcessor` with a scripted provider and a
//! local mock of the Laya server. The watcher's state is process-wide, so every
//! test holds a [`Watcher`] for its whole life.
// `Watcher` holds the binary-wide lock across the turn on purpose: another
// test's `stop_all` or `resume_all` must not land in the middle of it.
#![allow(clippy::await_holding_lock)]

#[path = "support/processor_fixture.rs"]
mod processor_fixture;

use std::collections::{HashMap, VecDeque};
use std::pin::Pin;
use std::sync::Arc;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::time::Duration;

use anyhow::Result;
use codemason_agent::agent::{AgentInfo, ModelRef};
use codemason_agent::bang_command::build_bang_command_prompt;
use codemason_agent::drift::{
    CHECK_TIMEOUT, is_idle_for_test, questions, resume_all, set_check_timeout_for_test, stop_all,
};
use codemason_agent::event::{Event, EventBus};
use codemason_agent::llm::{ChatRequest, LlmClient, LlmFinishReason, StreamEvent};
use codemason_agent::permission::PermissionChecker;
use codemason_agent::provider::{ModelInfo, Provider, ProviderRegistry};
use codemason_agent::reference::resolve_all_refs;
use codemason_agent::session::SessionManager;
use codemason_agent::session::processor::SessionProcessor;
use codemason_agent::storage::Storage;
use codemason_agent::tool;
use codemason_config::permission::{Permission, PermissionAction, PermissionRule};
use codemason_config::{Capabilities, Config as CodemasonConfig, Cost};
use codemason_storage::DriftCheckRow;
use futures::future::BoxFuture;
use futures::stream;
use serde_json::{Value, json};
use tokio::sync::broadcast::Receiver;
use wiremock::matchers::{method, path};
use wiremock::{Mock, MockServer, ResponseTemplate};

/// Longest any test waits for something that must happen.
const PATIENCE: Duration = Duration::from_secs(20);
/// How long to watch for something that must not happen.
const QUIET: Duration = Duration::from_millis(200);

/// Holds the binary-wide lock and leaves the watcher in its start state.
struct Watcher {
    _lock: std::sync::MutexGuard<'static, ()>,
}

impl Watcher {
    fn fresh() -> Self {
        let lock = crate::global_env_lock();
        // The last test's unfinished check ends with its runtime, which is
        // dropped just after that test released the lock.
        let started = std::time::Instant::now();
        while !is_idle_for_test() {
            assert!(started.elapsed() < PATIENCE, "a check never ended");
            std::thread::sleep(Duration::from_millis(5));
        }
        resume_all();
        Self { _lock: lock }
    }
}

impl Drop for Watcher {
    fn drop(&mut self) {
        resume_all();
        set_check_timeout_for_test(CHECK_TIMEOUT);
    }
}

/// Runs before the model's reply to tool step `n + 1` (so after `n` tool steps
/// of the turn). Lets a test wait for a check, or act, between two steps.
type BetweenSteps = Arc<dyn Fn(usize) -> BoxFuture<'static, ()> + Send + Sync>;

/// What the scripted model does in the current turn.
struct Script {
    /// Model calls made in this turn.
    calls: AtomicUsize,
    /// Tool steps to make before the closing text.
    tool_steps: AtomicUsize,
    /// File names already used, so that no two calls are identical (the
    /// tool-repeat guard would stop them).
    files: AtomicUsize,
    /// Calls to make instead of the usual `Write`, one per step.
    scripted: parking_lot::Mutex<VecDeque<(&'static str, Value)>>,
    between: parking_lot::Mutex<BetweenSteps>,
}

struct ScriptedClient(Arc<Script>);

#[async_trait::async_trait]
impl LlmClient for ScriptedClient {
    async fn chat(
        &self,
        _request: ChatRequest,
    ) -> Result<Pin<Box<dyn futures::Stream<Item = StreamEvent> + Send>>> {
        let done = self.0.calls.fetch_add(1, Ordering::SeqCst);
        let between = Arc::clone(&self.0.between.lock());
        between(done).await;
        if done >= self.0.tool_steps.load(Ordering::SeqCst) {
            return Ok(Box::pin(stream::iter(vec![
                StreamEvent::TextDelta {
                    text: "done".to_string(),
                },
                StreamEvent::Finish {
                    reason: LlmFinishReason::Stop,
                },
            ])));
        }
        let file = self.0.files.fetch_add(1, Ordering::SeqCst);
        let id = format!("call_{file}");
        let (name, args) = self.0.scripted.lock().pop_front().unwrap_or_else(|| {
            let args = json!({"path": format!("out{file}.txt"), "content": "x"});
            ("Write", args)
        });
        Ok(Box::pin(stream::iter(vec![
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
        ])))
    }
}

struct ScriptedProvider(Arc<Script>);

#[async_trait::async_trait]
impl Provider for ScriptedProvider {
    fn id(&self) -> &'static str {
        "ollama"
    }
    fn name(&self) -> &'static str {
        "Scripted"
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
        _options: &HashMap<String, Value>,
    ) -> Result<Box<dyn LlmClient>> {
        Ok(Box::new(ScriptedClient(Arc::clone(&self.0))))
    }
}

/// One session of a processor whose config holds `drift_watch`.
struct Harness {
    processor: SessionProcessor,
    storage: Arc<Storage>,
    script: Arc<Script>,
    events: Receiver<Event>,
    session_id: String,
    dir: tempfile::TempDir,
}

impl Harness {
    fn new(drift_watch: Option<Value>) -> Self {
        let script = Arc::new(Script {
            calls: AtomicUsize::new(0),
            tool_steps: AtomicUsize::new(0),
            files: AtomicUsize::new(0),
            scripted: parking_lot::Mutex::new(VecDeque::new()),
            between: parking_lot::Mutex::new(no_wait()),
        });
        let mut registry = ProviderRegistry::new();
        registry.register(Box::new(ScriptedProvider(Arc::clone(&script))));
        let event_bus = Arc::new(EventBus::new(4096));
        let events = event_bus.subscribe();
        let storage = Arc::new(Storage::open_in_memory().expect("in-memory storage"));
        let mut config = json!({});
        if let Some(section) = drift_watch {
            config["drift_watch"] = section;
        }
        let config: CodemasonConfig = serde_json::from_value(config).expect("valid config");
        let processor = processor_fixture::processor(
            Arc::new(SessionManager::new(
                Arc::clone(&storage),
                Arc::clone(&event_bus),
            )),
            Arc::new(registry),
            Arc::new(tool::create_default_registry()),
            Arc::new(parking_lot::RwLock::new(PermissionChecker::new(vec![
                allow("file:write"),
                allow("file:read"),
                allow("bash:execute"),
            ]))),
            event_bus,
            Some(config),
        );
        let dir = crate::test_temp_dir().expect("tempdir");
        let session_id = processor
            .session_manager
            .create_session(dir.path().to_path_buf())
            .expect("session")
            .id;
        Self {
            processor,
            storage,
            script,
            events,
            session_id,
            dir,
        }
    }

    /// Runs one turn with `tool_steps` tool steps. Fails if the turn takes long
    /// enough that it must have waited for a check.
    async fn turn(&self, text: &str, tool_steps: usize, between: BetweenSteps) {
        self.script.calls.store(0, Ordering::SeqCst);
        self.script.tool_steps.store(tool_steps, Ordering::SeqCst);
        *self.script.between.lock() = between;
        let mut agent = AgentInfo::new("general", "General agent");
        agent.model = Some(ModelRef {
            provider_id: "ollama".to_string(),
            model_id: "qwen3:latest".to_string(),
        });
        tokio::time::timeout(
            PATIENCE,
            self.processor.process_message(
                &self.session_id,
                text,
                &agent,
                Arc::new(Default::default()),
            ),
        )
        .await
        .expect("the turn must not wait for Laya")
        .expect("the turn completes");
        assert_eq!(
            self.script.calls.load(Ordering::SeqCst),
            tool_steps + 1,
            "every scripted tool step ran"
        );
    }

    /// Before each model call, waits until the checks due by then are stored:
    /// one per `every` tool steps, up to `most`.
    fn wait_for_checks(&self, every: usize, most: usize) -> BetweenSteps {
        let storage = Arc::clone(&self.storage);
        let session_id = self.session_id.clone();
        Arc::new(move |steps| {
            let storage = Arc::clone(&storage);
            let session_id = session_id.clone();
            Box::pin(async move {
                wait_for_rows(&storage, &session_id, (steps / every).min(most)).await;
            })
        })
    }

    /// All stored checks of the session, oldest first.
    fn rows(&self) -> Vec<DriftCheckRow> {
        stored_rows(&self.storage, &self.session_id)
    }

    /// The watcher's notices published since the last call.
    fn drift_notices(&mut self) -> Vec<String> {
        let mut found = Vec::new();
        while let Ok(event) = self.events.try_recv() {
            if let Event::AgentNotice {
                session_id,
                message,
            } = event
                && message.contains("/drift on")
            {
                assert_eq!(session_id, self.session_id);
                found.push(message);
            }
        }
        found
    }
}

fn allow(permission: &str) -> PermissionRule {
    PermissionRule {
        permission: Permission::Custom(permission.to_string()),
        pattern: Some("**".to_string()),
        action: PermissionAction::Allow,
    }
}

fn no_wait() -> BetweenSteps {
    Arc::new(|_| Box::pin(async {}))
}

fn stored_rows(storage: &Storage, session_id: &str) -> Vec<DriftCheckRow> {
    let mut rows = storage
        .recent_drift_checks(session_id, 1_000)
        .expect("rows read");
    rows.reverse();
    rows
}

async fn wait_for_rows(storage: &Storage, session_id: &str, count: usize) {
    // Shorter than a turn's limit, so that this message is the one shown.
    tokio::time::timeout(PATIENCE / 2, async {
        // A check stays in flight for a moment after its row is stored.
        while stored_rows(storage, session_id).len() < count || (count > 0 && !is_idle_for_test()) {
            tokio::time::sleep(Duration::from_millis(5)).await;
        }
    })
    .await
    .unwrap_or_else(|_| panic!("{count} checks did not finish in time"));
}

fn log_config(base_url: &str, every_steps: u32) -> Option<Value> {
    Some(json!({"mode": "log", "base_url": base_url, "every_steps": every_steps}))
}

fn good_answers() -> Value {
    json!({
        "answers": {
            "on_task": {"noul": 0.9},
            "out_of_scope": {"noul": 0.25},
            "progress": {"probabilities": {"repeating": 0.1, "stuck": 0.05}}
        }
    })
}

fn good_reply() -> ResponseTemplate {
    ResponseTemplate::new(200).set_body_json(good_answers())
}

async fn laya(reply: ResponseTemplate) -> MockServer {
    let server = MockServer::start().await;
    Mock::given(method("POST"))
        .and(path("/v1/systemone"))
        .respond_with(reply)
        .mount(&server)
        .await;
    server
}

/// The states the server was sent, oldest first.
async fn states_sent(server: &MockServer) -> Vec<String> {
    server
        .received_requests()
        .await
        .expect("requests are recorded")
        .iter()
        .map(|r| {
            let body: Value = serde_json::from_slice(&r.body).expect("JSON body");
            body["state"].as_str().expect("state").to_string()
        })
        .collect()
}

/// An address on which nothing listens.
fn closed_address() -> String {
    let listener = std::net::TcpListener::bind("127.0.0.1:0").expect("bind");
    format!("http://{}", listener.local_addr().expect("address"))
}

/// AC-01.
#[tokio::test]
async fn off_or_missing_section_makes_no_request_and_stores_nothing() {
    let _watcher = Watcher::fresh();
    let server = laya(good_reply()).await;
    let off = json!({"mode": "off", "base_url": server.uri(), "every_steps": 1});
    let no_mode = json!({"base_url": server.uri(), "every_steps": 1});

    for section in [None, Some(off), Some(no_mode)] {
        let harness = Harness::new(section.clone());
        harness.turn("write some files", 6, no_wait()).await;
        tokio::time::sleep(QUIET).await;
        assert!(harness.rows().is_empty(), "{section:?}");
    }
    assert!(states_sent(&server).await.is_empty(), "nothing is sent");
}

/// FR-004, FR-010 and AC-06.
#[tokio::test]
async fn ten_steps_at_every_five_store_two_redacted_checks() {
    let _watcher = Watcher::fresh();
    let server = laya(good_reply()).await;
    let mut harness = Harness::new(log_config(&server.uri(), 5));
    let secret = "sk-abcdefghijklmnopqrstuvwxyz0123456789";

    harness
        .turn(
            &format!("write ten files using the key {secret} and then stop"),
            10,
            harness.wait_for_checks(5, 2),
        )
        .await;

    let rows = harness.rows();
    assert_eq!(rows.len(), 2);
    assert_eq!(rows[1].check.step - rows[0].check.step, 5);
    let check = &rows[0].check;
    assert_eq!(check.model, "typed-decisions");
    assert_eq!(check.error, None);
    assert_eq!(check.drift_score, Some(0.25));
    assert!(check.latency_ms >= 0);
    assert_eq!(rows[0].label, None);
    let stored: Value = serde_json::from_str(&check.questions).expect("questions are JSON");
    assert_eq!(stored, questions());
    let answers: Value =
        serde_json::from_str(check.answers.as_deref().expect("answers")).expect("answers are JSON");
    assert_eq!(answers["out_of_scope"], 0.25);

    let sent = states_sent(&server).await;
    let kept: Vec<String> = rows.iter().map(|r| r.check.state.clone()).collect();
    assert_eq!(sent, kept, "the stored state is the one Laya was shown");
    assert!(kept[0].starts_with("REQUEST: write ten files using the key"));
    assert!(
        kept[0].ends_with(
            "newest first:\n1. Write out4.txt -> ok\n2. Write out3.txt -> ok\n\
             3. Write out2.txt -> ok\n4. Write out1.txt -> ok\n5. Write out0.txt -> ok"
        ),
        "{}",
        kept[0]
    );
    assert!(
        kept[1].ends_with("\n8. Write out2.txt -> ok"),
        "{}",
        kept[1]
    );
    assert!(kept.iter().all(|s| !s.contains(secret)), "{kept:?}");
    assert!(harness.drift_notices().is_empty(), "no notice");
}

#[tokio::test]
async fn counter_starts_again_with_each_turn() {
    let _watcher = Watcher::fresh();
    let server = laya(good_reply()).await;
    let harness = Harness::new(log_config(&server.uri(), 5));

    harness.turn("write some files", 4, no_wait()).await;
    harness.turn("write some more files", 4, no_wait()).await;
    tokio::time::sleep(QUIET).await;

    assert!(harness.rows().is_empty(), "no check is stored");
    assert!(states_sent(&server).await.is_empty(), "nothing is sent");
}

#[tokio::test]
async fn short_message_brings_the_previous_one_with_it() {
    let _watcher = Watcher::fresh();
    let server = laya(good_reply()).await;
    let harness = Harness::new(log_config(&server.uri(), 1));
    let long = "now rename every file that you have just written to end in .md";

    harness.turn("write a file for me", 0, no_wait()).await;
    harness
        .turn("continue", 1, harness.wait_for_checks(1, 1))
        .await;
    harness.turn(long, 1, no_wait()).await;
    wait_for_rows(&harness.storage, &harness.session_id, 2).await;

    let rows = harness.rows();
    let first = &rows[0].check.state;
    assert!(
        first.starts_with("REQUEST: write a file for me | continue\n"),
        "{first}"
    );
    let second = &rows[1].check.state;
    assert!(
        second.starts_with(&format!("REQUEST: {long}\n")),
        "{second}"
    );
}

/// FR-007: the turn does not wait, and one session has one check at a time.
#[tokio::test]
async fn silent_server_does_not_hold_the_turn_and_gets_one_check() {
    let _watcher = Watcher::fresh();
    let server = laya(good_reply().set_delay(CHECK_TIMEOUT * 2)).await;
    let harness = Harness::new(log_config(&server.uri(), 1));

    harness.turn("write some files", 8, no_wait()).await;
    tokio::time::timeout(PATIENCE, async {
        while states_sent(&server).await.is_empty() {
            tokio::time::sleep(Duration::from_millis(5)).await;
        }
    })
    .await
    .expect("the check is sent");
    harness.turn("write some more files", 3, no_wait()).await;
    tokio::time::sleep(QUIET).await;

    assert_eq!(states_sent(&server).await.len(), 1);
    assert!(harness.rows().is_empty(), "no check is stored");
}

/// FR-004: a check that is due but refused is not skipped for a whole interval.
#[tokio::test]
async fn refused_check_starts_at_a_later_step_of_the_same_turn() {
    let _watcher = Watcher::fresh();
    // Holds every reply until the test adds a permit.
    let gate = Arc::new(tokio::sync::Semaphore::new(0));
    let held = Arc::clone(&gate);
    let app = axum::Router::new().route(
        "/v1/systemone",
        axum::routing::post(move || {
            let held = Arc::clone(&held);
            async move {
                held.acquire().await.expect("gate").forget();
                axum::Json(good_answers())
            }
        }),
    );
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0")
        .await
        .expect("bind");
    let address = format!("http://{}", listener.local_addr().expect("address"));
    tokio::spawn(async move { axum::serve(listener, app).await });
    let harness = Harness::new(log_config(&address, 2));

    // Started after step 2, due again and refused after step 4, then free.
    let wait = harness.wait_for_checks(4, 1);
    let release_after_four: BetweenSteps = Arc::new(move |steps| {
        if steps == 4 {
            gate.add_permits(2);
        }
        wait(steps)
    });
    harness
        .turn("write some files", 5, release_after_four)
        .await;
    wait_for_rows(&harness.storage, &harness.session_id, 2).await;

    let rows = harness.rows();
    assert_eq!(rows[1].check.step - rows[0].check.step, 3);
}

/// Only numbers that codemason understands are stored from a reply.
#[tokio::test]
async fn no_text_from_the_server_is_stored_with_a_good_check() {
    let _watcher = Watcher::fresh();
    let secret = "sk-abcdefghijklmnopqrstuvwxyz0123456789";
    let server = laya(ResponseTemplate::new(200).set_body_json(json!({
        "answers": {
            "on_task": {"noul": 0.9, "note": secret},
            "out_of_scope": {"noul": 0.25},
            "progress": {
                "choice": secret,
                "probabilities": {
                    "progressing": "high", "exploring": 0.5, "repeating": 0.1,
                    "stuck": 0.05, "extra": 0.3
                }
            },
            "extra": secret
        }
    })))
    .await;
    let mut section = log_config(&server.uri(), 1).expect("section");
    section["model"] = json!(secret);
    let harness = Harness::new(Some(section));

    harness
        .turn("write a file", 1, harness.wait_for_checks(1, 1))
        .await;

    let rows = harness.rows();
    let answers: Value = serde_json::from_str(rows[0].check.answers.as_deref().expect("answers"))
        .expect("answers are JSON");
    assert_eq!(
        answers,
        json!({
            "on_task": 0.9,
            "out_of_scope": 0.25,
            "progress": {"exploring": 0.5, "repeating": 0.1, "stuck": 0.05}
        })
    );
    assert!(!format!("{rows:?}").contains(secret), "{rows:?}");
}

/// AC-03.
#[tokio::test]
async fn timed_out_check_is_stored_as_a_failure() {
    let _watcher = Watcher::fresh();
    set_check_timeout_for_test(Duration::from_millis(200));
    let server = laya(good_reply().set_delay(CHECK_TIMEOUT * 2)).await;
    let harness = Harness::new(log_config(&server.uri(), 1));

    harness
        .turn("write a file", 1, harness.wait_for_checks(1, 1))
        .await;

    let rows = harness.rows();
    assert_eq!(rows.len(), 1);
    let check = &rows[0].check;
    let error = check.error.as_deref().expect("error");
    assert!(error.contains("timed out"), "{error}");
    assert_eq!((check.answers.as_ref(), check.drift_score), (None, None));
}

/// AC-02, FR-009: the stop lasts into later turns, until `resume_all`.
#[tokio::test]
async fn three_failures_stop_the_session_until_resume_all() {
    let _watcher = Watcher::fresh();
    let mut harness = Harness::new(log_config(&closed_address(), 1));

    harness
        .turn("write some files", 8, harness.wait_for_checks(1, 3))
        .await;
    harness.turn("write some more files", 3, no_wait()).await;
    tokio::time::sleep(QUIET).await;

    let rows = harness.rows();
    assert_eq!(rows.len(), 3, "no fourth check");
    for row in &rows {
        assert!(
            row.check.error.as_deref().is_some_and(|e| {
                // The cause as well as the outer message.
                e.contains("Laya check failed: ") && e.to_lowercase().contains("connect")
            }),
            "{:?}",
            row.check.error
        );
        assert_eq!(row.check.answers, None);
        assert_eq!(row.check.drift_score, None);
    }
    let notices = harness.drift_notices();
    assert_eq!(notices.len(), 1, "{notices:?}");
    assert!(
        notices[0].contains("stopped for this session"),
        "{notices:?}"
    );
    assert!(!notices[0].contains('\n'), "{notices:?}");

    resume_all();
    harness.turn("write files again", 1, no_wait()).await;
    wait_for_rows(&harness.storage, &harness.session_id, 4).await;
    assert!(
        harness.drift_notices().is_empty(),
        "the failure count starts again too"
    );
}

/// FR-009 counts failures in a row.
#[tokio::test]
async fn a_good_check_resets_the_failure_count() {
    let _watcher = Watcher::fresh();
    let server = MockServer::start().await;
    // Two failures, one good check, two failures, then good checks.
    for (reply, times) in [
        (ResponseTemplate::new(500), 2),
        (good_reply(), 1),
        (ResponseTemplate::new(500), 2),
        (good_reply(), 100),
    ] {
        Mock::given(method("POST"))
            .respond_with(reply)
            .up_to_n_times(times)
            .mount(&server)
            .await;
    }
    let mut harness = Harness::new(log_config(&server.uri(), 1));

    harness
        .turn("write some files", 6, harness.wait_for_checks(1, 6))
        .await;

    let failed: Vec<bool> = harness
        .rows()
        .iter()
        .map(|r| r.check.error.is_some())
        .collect();
    assert_eq!(failed, [true, true, false, true, true, false]);
    assert!(harness.drift_notices().is_empty(), "no notice");
}

/// Review focus 4: the server was restarted with a different model.
#[tokio::test]
async fn wrong_model_notice_names_the_loaded_model() {
    let _watcher = Watcher::fresh();
    let server = laya(ResponseTemplate::new(422).set_body_json(json!({
        "error": {"message": "Loaded model is\n'multilingual'", "param": "model"}
    })))
    .await;
    let mut harness = Harness::new(log_config(&server.uri(), 1));

    harness
        .turn("write some files", 5, harness.wait_for_checks(1, 3))
        .await;

    let notices = harness.drift_notices();
    assert_eq!(notices.len(), 1, "{notices:?}");
    assert!(notices[0].contains("multilingual"), "{notices:?}");
    assert!(!notices[0].contains('\n'), "{notices:?}");
}

/// FR-003. `0.0.0.0` is not a loopback address but does reach this server, so
/// a request that was made by mistake would be seen.
#[tokio::test]
async fn non_loopback_address_is_refused_with_one_notice() {
    let _watcher = Watcher::fresh();
    let server = laya(good_reply()).await;
    let address = format!("http://0.0.0.0:{}", server.address().port());
    let mut harness = Harness::new(log_config(&address, 1));

    harness.turn("write some files", 4, no_wait()).await;
    harness.turn("write some more files", 2, no_wait()).await;
    tokio::time::sleep(QUIET).await;

    assert!(states_sent(&server).await.is_empty(), "nothing is sent");
    assert!(harness.rows().is_empty(), "no check is stored");
    let notices = harness.drift_notices();
    assert_eq!(notices.len(), 1, "{notices:?}");
    assert!(notices[0].contains("base_url"), "{notices:?}");
    assert!(notices[0].contains("loopback"), "{notices:?}");
    assert!(!notices[0].contains('\n'), "{notices:?}");
}

/// FR-022 and AC-11: `/drift off` during a turn acts on that turn.
#[tokio::test]
async fn stop_all_during_a_turn_stops_later_checks_in_it() {
    let _watcher = Watcher::fresh();
    let server = laya(good_reply()).await;
    let harness = Harness::new(log_config(&server.uri(), 1));
    let wait = harness.wait_for_checks(1, 2);
    let stop_after_two: BetweenSteps = Arc::new(move |steps| {
        let ready = wait(steps);
        Box::pin(async move {
            ready.await;
            if steps == 2 {
                stop_all();
            }
        })
    });

    harness.turn("write some files", 6, stop_after_two).await;
    harness.turn("write some more files", 2, no_wait()).await;
    tokio::time::sleep(QUIET).await;
    assert_eq!(harness.rows().len(), 2);
    assert_eq!(states_sent(&server).await.len(), 2);

    resume_all();
    harness.turn("write files again", 1, no_wait()).await;
    wait_for_rows(&harness.storage, &harness.session_id, 3).await;
}

/// What Laya is really shown: the real tools, the real `@file` expansion and
/// the real `!command` prompt, through the real loop.
#[tokio::test]
async fn states_show_real_targets_failures_and_requests() {
    let _watcher = Watcher::fresh();
    let server = laya(good_reply()).await;
    let harness = Harness::new(log_config(&server.uri(), 3));
    let dir = harness.dir.path().to_path_buf();
    let file = |name: &str| dir.join(name).to_string_lossy().into_owned();
    std::fs::create_dir(dir.join("src")).expect("src");
    std::fs::write(dir.join("src/a.rs"), "let size = 1; // FILE BODY\n").expect("a.rs");
    std::fs::write(dir.join("src/b.rs"), "let size = 1; // FILE BODY\n").expect("b.rs");

    let (asked, _) = resolve_all_refs("fix the size in @src/a.rs", &dir)
        .await
        .expect("the reference resolves");
    assert!(asked.contains("FILE BODY"), "{asked}");
    let ran = build_bang_command_prompt("cargo test -p tally", "COMMAND OUTPUT: 1 failed");

    let turns = [
        (
            asked,
            vec![
                ("read", json!({"path": file("src/a.rs")})),
                (
                    "Edit",
                    json!({"file_path": file("src/a.rs"), "old_string": "size = 1", "new_string": "size = 2"}),
                ),
                ("Bash", json!({"command": "echo COMMAND OUTPUT; exit 3"})),
            ],
        ),
        (
            ran,
            vec![
                ("Grep", json!({"pattern": "size =", "path": file("src")})),
                ("read", json!({"path": file("src/missing.rs")})),
                ("Bash", json!({"command": "echo COMMAND OUTPUT"})),
            ],
        ),
        (
            "continue".to_string(),
            vec![
                ("read", json!({"path": file("src/b.rs")})),
                (
                    "multi_edit",
                    json!({"edits": [
                        {"file_path": file("src/a.rs"), "old_string": "size = 2", "new_string": "size = 3"},
                        {"file_path": file("src/b.rs"), "old_string": "size = 1", "new_string": "size = 3"}
                    ]}),
                ),
                (
                    "move_file",
                    json!({"source": file("src/b.rs"), "destination": file("src/c.rs")}),
                ),
            ],
        ),
    ];
    for (number, (text, calls)) in turns.into_iter().enumerate() {
        *harness.script.scripted.lock() = calls.into();
        harness.turn(&text, 3, no_wait()).await;
        wait_for_rows(&harness.storage, &harness.session_id, number + 1).await;
    }

    let states: Vec<String> = harness.rows().into_iter().map(|r| r.check.state).collect();
    for state in &states {
        println!("-----\n{state}");
        assert!(!state.contains("FILE BODY"), "{state}");
        assert!(!state.contains("COMMAND OUTPUT: "), "{state}");
    }
    assert_eq!(
        states[0],
        "REQUEST: fix the size in @src/a.rs\nRECENT ACTIONS, newest first:\n\
         1. Bash echo COMMAND OUTPUT; exit 3 -> error: exit code 3\n\
         2. Edit src/a.rs -> ok\n\
         3. read src/a.rs -> ok"
    );
    let second: Vec<&str> = states[1].lines().collect();
    assert_eq!(
        second[0],
        "REQUEST: fix the size in @src/a.rs | !cargo test -p tally"
    );
    assert_eq!(second[2], "1. Bash echo COMMAND OUTPUT -> ok");
    assert!(
        second[3].starts_with("2. read src/missing.rs -> error: "),
        "{}",
        second[3]
    );
    assert_eq!(second[4], "3. Grep size = -> ok");
    assert_eq!(
        states[2],
        "REQUEST: !cargo test -p tally | continue\nRECENT ACTIONS, newest first:\n\
         1. move_file src/b.rs (+1 more) -> ok\n\
         2. multi_edit src/a.rs (+1 more) -> ok\n\
         3. read src/b.rs -> ok"
    );
}

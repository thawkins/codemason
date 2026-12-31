//! Integration tests for T-012: per-run cost summary event.
//!
//! Drives `SessionProcessor::process_message` with a mock provider whose
//! client emits `StreamEvent::Usage`, then asserts that `Event::RunCostSummary`
//! is published and stored with every request of the turn: its steps, the check
//! of a goal, the security check and the compactions.

#[path = "support/processor_fixture.rs"]
mod processor_fixture;

use std::collections::HashMap;
use std::pin::Pin;
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::Duration;

use anyhow::Result;
use codemason_agent::agent::{AgentInfo, ModelRef};
use codemason_agent::event::{Event, EventBus};
use codemason_agent::llm::{ChatRequest, LlmClient, LlmFinishReason, StreamEvent};
use codemason_agent::message::{Message, Role};
use codemason_agent::permission::PermissionChecker;
use codemason_agent::provider::{ModelInfo, Provider, ProviderRegistry};
use codemason_agent::session::loop_state::LoopSpec;
use codemason_agent::session::{SessionManager, processor::SessionProcessor};
use codemason_agent::storage::{RunCostSummaryRow, Storage};
use codemason_agent::tool;
use codemason_config::{Capabilities, Cost};
use codemason_types::cost::{CostDetail, CostPart, CostPurpose, CostState, RequestCost};
use futures::{Stream, StreamExt, stream};
use serde_json::json;

/// The provider of the turns, which is billed.
const PROVIDER: &str = "testprov";

type EventStream = Pin<Box<dyn Stream<Item = StreamEvent> + Send>>;
type Answer = dyn Fn(&ChatRequest) -> Result<EventStream> + Send + Sync;

/// Answers each request with what a function of the test returns.
#[derive(Clone)]
struct Mock {
    answer: Arc<Answer>,
    context_window: usize,
}

#[async_trait::async_trait]
impl LlmClient for Mock {
    async fn chat(&self, request: ChatRequest) -> Result<EventStream> {
        (self.answer)(&request)
    }
}

#[async_trait::async_trait]
impl Provider for Mock {
    fn id(&self) -> &'static str {
        PROVIDER
    }

    fn name(&self) -> &'static str {
        "Mock"
    }

    fn default_models(&self) -> Vec<ModelInfo> {
        vec![ModelInfo {
            id: "gpt-4o".to_string(),
            provider_id: PROVIDER.to_string(),
            name: "Mock model".to_string(),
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
            context_window: self.context_window,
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
        Ok(Box::new(self.clone()))
    }
}

/// A session whose requests a function answers. For a million tokens `gpt-4o`
/// costs $2.50 and $10, and `small` $1 and $2.
struct Rig {
    processor: Arc<SessionProcessor>,
    session_id: String,
    events: tokio::sync::broadcast::Receiver<Event>,
    cancel: Arc<AtomicBool>,
    _dir: tempfile::TempDir,
}

/// What the summary of a turn says.
#[derive(Debug, Clone)]
struct Summary {
    model_id: String,
    tokens: (u64, u64),
    cost: f64,
    duration_ms: u64,
    detail: CostDetail,
}

impl Rig {
    fn new(
        mut config: serde_json::Value,
        context_window: usize,
        answer: impl Fn(&ChatRequest) -> Result<EventStream> + Send + Sync + 'static,
    ) -> Self {
        config["prices"] = json!([
            {"model": "gpt-4o", "input_per_1m": 2.5, "output_per_1m": 10.0},
            {"model": "small", "input_per_1m": 1.0, "output_per_1m": 2.0},
        ]);
        let storage = Arc::new(Storage::open_in_memory().expect("in-memory storage"));
        storage
            .set_provider_auth(PROVIDER, "no-key")
            .expect("a stored key");
        let bus = Arc::new(EventBus::new(1024));
        let events = bus.subscribe();
        let sessions = Arc::new(SessionManager::new(storage, Arc::clone(&bus)));
        let mut providers = ProviderRegistry::new();
        providers.register(Box::new(Mock {
            answer: Arc::new(answer),
            context_window,
        }));
        let mut processor = processor_fixture::processor(
            Arc::clone(&sessions),
            Arc::new(providers),
            Arc::new(tool::create_default_registry()),
            Arc::new(parking_lot::RwLock::new(PermissionChecker::new(vec![]))),
            bus,
            Some(serde_json::from_value(config).expect("a valid config")),
        );
        processor.auto_approve = true;
        let dir = crate::test_temp_dir().expect("tempdir");
        let session = sessions.create_session(dir.path().to_path_buf());
        Self {
            processor: Arc::new(processor),
            session_id: session.expect("session should be created").id,
            events,
            cancel: Arc::new(AtomicBool::new(false)),
            _dir: dir,
        }
    }

    fn storage(&self) -> Arc<Storage> {
        self.processor.session_manager.storage().clone()
    }

    /// Runs a turn.
    async fn send(&self) {
        self.turn().await.expect("process_message should succeed");
    }

    /// A turn, which does not borrow the rig.
    fn turn(&self) -> impl Future<Output = Result<Message>> + Send + use<> {
        let processor = Arc::clone(&self.processor);
        let (session_id, cancel) = (self.session_id.clone(), Arc::clone(&self.cancel));
        async move {
            let mut agent = AgentInfo::new("general", "General");
            agent.model = Some(model());
            processor
                .process_message(&session_id, "hello", &agent, cancel)
                .await
        }
    }

    /// The turns that are stored, as soon as there is one; the background write
    /// of a second one gets time too.
    async fn stored(&self) -> Vec<RunCostSummaryRow> {
        let rows = || {
            let rows = self.storage().list_run_cost_summaries(&self.session_id);
            rows.expect("rows")
        };
        for _ in 0..500 {
            if !rows().is_empty() {
                tokio::time::sleep(Duration::from_millis(100)).await;
                return rows();
            }
            tokio::time::sleep(Duration::from_millis(10)).await;
        }
        Vec::new()
    }

    /// The summaries and the requests that were published since the last call.
    fn published(&mut self) -> (Vec<Summary>, Vec<(String, RequestCost)>) {
        let (mut summaries, mut requests) = (Vec::new(), Vec::new());
        while let Ok(event) = self.events.try_recv() {
            match event {
                Event::RunCostSummary {
                    session_id,
                    model_id,
                    input_tokens,
                    output_tokens,
                    total_cost_usd,
                    duration_ms,
                    detail,
                } => {
                    assert_eq!(session_id, self.session_id);
                    summaries.push(Summary {
                        model_id,
                        tokens: (input_tokens, output_tokens),
                        cost: total_cost_usd,
                        duration_ms,
                        detail,
                    });
                }
                Event::RequestCosted {
                    session_id,
                    run_id,
                    cost,
                } => {
                    assert_eq!(session_id, self.session_id);
                    requests.push((run_id, cost));
                }
                _ => {}
            }
        }
        (summaries, requests)
    }

    /// The summary of the one turn, which agrees with the requests published
    /// before it and with what is stored.
    async fn summary(&mut self) -> (Summary, Vec<CostPart>) {
        let (summaries, requests) = self.published();
        assert_eq!(summaries.len(), 1, "{summaries:?}");
        let summary = summaries[0].clone();
        assert_eq!(summary.detail.requests, requests.len() as u64);
        for (run_id, _) in &requests {
            assert_eq!(*run_id, summary.detail.run_id);
        }
        let rows = self.stored().await;
        assert_eq!(rows.len(), 1, "run-cost summary should be persisted once");
        let row = &rows[0];
        assert_eq!(row.id, summary.detail.run_id);
        assert_eq!(row.model_id, summary.model_id);
        assert_eq!((row.input_tokens, row.output_tokens), summary.tokens);
        assert_eq!(row.duration_ms, summary.duration_ms);
        assert!((row.total_cost_usd - summary.cost).abs() < 1e-9);
        assert_eq!(row.detail, summary.detail);
        (summary, self.parts())
    }

    /// Asserts that the one turn is stored with `parts`, which are requests of
    /// the conversation, but that no summary was published.
    async fn assert_stored_only(&mut self, state: CostState, requests: u64) {
        let rows = self.stored().await;
        assert_eq!(rows.len(), 1, "{rows:?}");
        let (summaries, costed) = self.published();
        assert!(summaries.is_empty(), "{summaries:?}");
        assert_eq!(costed.len() as u64, requests);
        assert!(costed.iter().all(|(run_id, _)| *run_id == rows[0].id));
        assert_eq!((rows[0].input_tokens, rows[0].output_tokens), (200, 10));
        assert_eq!(
            (rows[0].detail.requests, rows[0].detail.state),
            (requests, state)
        );
        let stored: u64 = self.parts().iter().map(|part| part.requests).sum();
        assert_eq!(stored, requests);
    }

    fn parts(&self) -> Vec<CostPart> {
        let parts = self.storage().session_cost_parts(&self.session_id);
        let parts = parts.expect("parts").into_iter();
        parts.map(|stored| stored.part).collect()
    }

    /// Stores a history that is long for a window of 10000 tokens.
    fn seed_long_history(&self) {
        let pad = "x".repeat(4_000);
        for i in 0..10 {
            let mut message = Message::user_text(&self.session_id, format!("message {i} {pad}"));
            if i % 2 == 1 {
                message.role = Role::Assistant;
            }
            self.storage().create_message(&message).expect("seeded");
        }
    }
}

fn model() -> ModelRef {
    ModelRef {
        provider_id: PROVIDER.to_string(),
        model_id: "gpt-4o".to_string(),
    }
}

fn events(events: Vec<StreamEvent>) -> Result<EventStream> {
    Ok(Box::pin(stream::iter(events)))
}

fn text(text: &str) -> StreamEvent {
    StreamEvent::TextDelta {
        text: text.to_string(),
    }
}

fn usage(input_tokens: u64, output_tokens: u64) -> StreamEvent {
    StreamEvent::Usage {
        input_tokens,
        output_tokens,
    }
}

fn finish(reason: LlmFinishReason) -> StreamEvent {
    StreamEvent::Finish { reason }
}

/// A text of 100 and 50 tokens that ends a turn.
fn done() -> Result<EventStream> {
    events(vec![
        text("ok"),
        usage(100, 50),
        finish(LlmFinishReason::Stop),
    ])
}

/// A call of the `think` tool, without a word on usage.
fn think() -> Vec<StreamEvent> {
    let id = "call-1".to_string();
    vec![
        StreamEvent::ToolCallStart {
            id: id.clone(),
            name: "think".to_string(),
        },
        StreamEvent::ToolCallDelta {
            id: id.clone(),
            args_json: r#"{"thought":"a deep thought"}"#.to_string(),
        },
        StreamEvent::ToolCallEnd { id },
        finish(LlmFinishReason::ToolUse),
    ]
}

/// Whether the conversation already has the result of a tool.
fn has_tool_result(request: &ChatRequest) -> bool {
    format!("{:?}", request.messages).contains("ToolResult")
}

fn is_goal_check(request: &ChatRequest) -> bool {
    let system = request.system.as_deref().unwrap_or_default();
    system.starts_with("You check whether an agent")
}

/// The purposes, requests, tokens and costs of `parts`.
fn figures(parts: &[CostPart]) -> Vec<(CostPurpose, u64, u64, u64, CostState)> {
    let figures = |part: &CostPart| {
        assert_eq!(part.provider_id, PROVIDER);
        let tokens = (part.input_tokens, part.output_tokens);
        (part.purpose, part.requests, tokens.0, tokens.1, part.state)
    };
    parts.iter().map(figures).collect()
}

#[tokio::test]
async fn test_process_message_publishes_run_cost_summary() {
    let mut rig = Rig::new(json!({}), 128_000, |_| done());
    rig.send().await;

    // FR-018: `summary` asserts that it is also persisted, so that an explicit
    // `--include-cost` export can retrieve it.
    let (summary, _) = rig.summary().await;
    assert_eq!(summary.model_id, "gpt-4o");
    assert_eq!(summary.tokens, (100, 50));
    let expected = (100.0 * 2.5 / 1_000_000.0) + (50.0 * 10.0 / 1_000_000.0);
    assert!(
        (summary.cost - expected).abs() < 1e-9,
        "cost should match the price table: got {}, expected {expected}",
        summary.cost
    );
    assert_eq!(summary.detail.state, CostState::Estimated);
}

/// A step that only calls a tool is a request like any other.
#[tokio::test]
async fn test_turn_with_a_tool_call_has_two_requests() {
    let mut rig = Rig::new(json!({}), 128_000, |request| {
        if has_tool_result(request) {
            return done();
        }
        let mut call = think();
        let details = StreamEvent::UsageDetails {
            cache_read_tokens: 40,
            cache_write_tokens: 4,
            cost_usd: None,
        };
        call.splice(0..0, [usage(200, 10), details]);
        events(call)
    });
    rig.send().await;
    let (summary, parts) = rig.summary().await;
    assert_eq!(summary.tokens, (300, 60));
    let detail = CostDetail {
        run_id: summary.detail.run_id.clone(),
        state: CostState::Estimated,
        requests: 2,
        cache_read_tokens: 40,
        cache_write_tokens: 4,
    };
    assert_eq!(summary.detail, detail);
    assert_eq!(
        figures(&parts),
        [(CostPurpose::Chat, 2, 300, 60, CostState::Estimated)]
    );
}

/// The check has a price of its own, and counts once.
#[tokio::test]
async fn test_goal_check_is_a_part_of_its_own() {
    let judge = json!({"provider_id": PROVIDER, "model_id": "small"});
    for (settings, model, cost) in [
        (json!({}), "gpt-4o", 0.0035),
        (json!({"judge_model": judge}), "small", 0.0012),
    ] {
        let config = json!({"loop": settings});
        let mut rig = Rig::new(config, 128_000, |request| {
            if !is_goal_check(request) {
                return done();
            }
            events(vec![
                usage(1000, 100),
                text(r#"{"met": true, "reason": "42 passed"}"#),
                finish(LlmFinishReason::Stop),
            ])
        });
        let spec = LoopSpec::new("general", "all tests pass");
        rig.processor.start_loop(&rig.session_id, spec).await;
        rig.send().await;
        let (summary, parts) = rig.summary().await;
        assert_eq!(
            figures(&parts),
            [
                (CostPurpose::Chat, 1, 100, 50, CostState::Estimated),
                (CostPurpose::GoalCheck, 1, 1000, 100, CostState::Estimated),
            ]
        );
        assert_eq!(parts[1].model_id, model);
        assert!((parts[1].cost_usd - cost).abs() < 1e-9, "{parts:?}");
        assert!((summary.cost - cost - 0.000_75).abs() < 1e-9, "{summary:?}");
        // The turn goes by the name of its own model.
        assert_eq!(summary.model_id, "gpt-4o");
    }
}

/// It runs in the task of the tool call, and reads only to the `Finish`.
#[tokio::test]
async fn test_security_check_is_a_part_of_its_own() {
    let config = json!({"security_analyzer": {
        "enabled": true, "model": {"provider_id": PROVIDER, "model_id": "small"},
    }});
    let mut rig = Rig::new(config, 128_000, |request| {
        if request.model == "small" {
            return events(vec![
                text(r#"{"verdict": "allow", "rationale": "safe"}"#),
                finish(LlmFinishReason::Stop),
                usage(1000, 100),
            ]);
        }
        if has_tool_result(request) {
            return done();
        }
        think_with_usage()
    });
    rig.send().await;
    let (_, parts) = rig.summary().await;
    assert_eq!(
        figures(&parts),
        [
            (CostPurpose::Chat, 2, 300, 60, CostState::Estimated),
            (
                CostPurpose::SecurityCheck,
                1,
                1000,
                100,
                CostState::Estimated
            ),
        ]
    );
    assert!((parts[1].cost_usd - 0.0012).abs() < 1e-9, "{parts:?}");
}

/// Answers a compaction with its usage after the `Finish`, where it stops
/// reading, and any other request with `done`.
fn summarize(request: &ChatRequest) -> Result<EventStream> {
    if !request.tools.is_empty() {
        return done();
    }
    events(vec![
        text("## Objective\n- proceed"),
        finish(LlmFinishReason::Stop),
        usage(1000, 100),
    ])
}

#[tokio::test]
async fn test_compaction_in_a_turn_is_a_part_of_its_own() {
    let config = json!({"compaction": {"keep": {"tokens": 0.8}}});
    let mut rig = Rig::new(config, 10_000, summarize);
    rig.seed_long_history();
    rig.send().await;
    let (summary, parts) = rig.summary().await;
    assert_eq!(
        figures(&parts),
        [
            (CostPurpose::Compaction, 1, 1000, 100, CostState::Estimated),
            (CostPurpose::Chat, 1, 100, 50, CostState::Estimated),
        ]
    );
    assert_eq!(summary.tokens, (1100, 150));
}

/// The provider refuses the first request as too long, so that one is free.
#[tokio::test]
async fn test_emergency_compaction_is_a_part_of_its_own() {
    let config = json!({"compaction": {"auto": false, "keep": {"tokens": 0.0}}});
    let refused = AtomicBool::new(false);
    let mut rig = Rig::new(config, 200_000, move |request| {
        if !request.tools.is_empty() && !refused.swap(true, Ordering::SeqCst) {
            anyhow::bail!("HTTP 400: maximum context length is 4096 tokens");
        }
        summarize(request)
    });
    rig.seed_long_history();
    rig.send().await;
    let (_, parts) = rig.summary().await;
    assert_eq!(
        figures(&parts),
        [
            (CostPurpose::Compaction, 1, 1000, 100, CostState::Estimated),
            (CostPurpose::Chat, 1, 100, 50, CostState::Estimated),
        ]
    );
}

/// The user cancels while the first request runs, which reports no usage.
#[tokio::test]
async fn test_cancelled_turn_has_an_unknown_cost() {
    let cancel = Arc::new(AtomicBool::new(false));
    let press = Arc::clone(&cancel);
    let mut rig = Rig::new(json!({}), 128_000, move |_| {
        press.store(true, Ordering::Relaxed);
        events(think())
    });
    rig.cancel = cancel;
    rig.send().await;
    let (summary, parts) = rig.summary().await;
    assert_eq!(
        (summary.detail.requests, summary.detail.state),
        (1, CostState::Unknown)
    );
    assert_eq!(
        figures(&parts),
        [(CostPurpose::Chat, 1, 0, 0, CostState::Unknown)]
    );
}

/// The request that the user gave up is in the summary.
#[tokio::test]
async fn test_cancelled_request_makes_the_cost_partial() {
    let asked = Arc::new(tokio::sync::Notify::new());
    let notify = Arc::clone(&asked);
    let mut rig = Rig::new(json!({}), 128_000, move |request| {
        if !is_goal_check(request) {
            return done();
        }
        notify.notify_one();
        Ok(Box::pin(stream::iter([text("{")]).chain(stream::pending())))
    });
    let spec = LoopSpec::new("general", "all tests pass");
    rig.processor.start_loop(&rig.session_id, spec).await;
    let press = async {
        asked.notified().await;
        assert!(rig.processor.request_loop_interrupt(&rig.session_id));
    };
    Box::pin(async { tokio::join!(press, rig.send()) }).await;
    let (summary, parts) = rig.summary().await;
    assert_eq!(summary.detail.state, CostState::Partial);
    assert!((summary.cost - 0.000_75).abs() < 1e-9, "{summary:?}");
    assert_eq!(
        figures(&parts),
        [
            (CostPurpose::Chat, 1, 100, 50, CostState::Estimated),
            (CostPurpose::GoalCheck, 1, 0, 0, CostState::Unknown),
        ]
    );
}

/// A call of the `think` tool that used 200 and 10 tokens.
fn think_with_usage() -> Result<EventStream> {
    events(think().into_iter().chain([usage(200, 10)]).collect())
}

/// The turn ends with an error, but its first request was billed.
#[tokio::test]
async fn test_failed_turn_stores_its_cost() {
    let mut rig = Rig::new(json!({}), 128_000, |request| {
        if has_tool_result(request) {
            anyhow::bail!("HTTP 401: invalid api key");
        }
        think_with_usage()
    });
    rig.turn().await.expect_err("the second request fails");
    rig.assert_stored_only(CostState::Estimated, 1).await;
}

/// This is how a background agent ends at its time limit.
#[tokio::test]
async fn test_aborted_turn_stores_its_cost() {
    let asked = Arc::new(tokio::sync::Notify::new());
    let notify = Arc::clone(&asked);
    let mut rig = Rig::new(json!({}), 128_000, move |request| {
        if !has_tool_result(request) {
            return think_with_usage();
        }
        notify.notify_one();
        Ok(Box::pin(stream::pending()))
    });
    let turn = tokio::spawn(rig.turn());
    asked.notified().await;
    turn.abort();
    assert!(turn.await.expect_err("aborted").is_cancelled());
    rig.assert_stored_only(CostState::Partial, 2).await;
}

/// The turn is dropped where no task can be started.
#[test]
fn test_turn_dropped_outside_the_runtime_stores_its_cost() {
    let runtime = tokio::runtime::Runtime::new().expect("a runtime");
    let asked = Arc::new(tokio::sync::Notify::new());
    let notify = Arc::clone(&asked);
    let mut rig = Rig::new(json!({}), 128_000, move |request| {
        if !has_tool_result(request) {
            return think_with_usage();
        }
        notify.notify_one();
        Ok(Box::pin(stream::pending()))
    });
    let mut turn = Box::pin(rig.turn());
    runtime.block_on(async {
        tokio::select! {
            _ = &mut turn => panic!("the turn must still run"),
            () = asked.notified() => {}
        }
    });
    drop(turn);
    runtime.block_on(rig.assert_stored_only(CostState::Partial, 2));
}

/// A refused request costs nothing, so there is nothing to store.
#[tokio::test]
async fn test_failed_turn_without_a_request_stores_nothing() {
    let mut rig = Rig::new(json!({}), 128_000, |_| {
        anyhow::bail!("HTTP 401: invalid api key")
    });
    rig.turn().await.expect_err("the request fails");
    tokio::time::sleep(Duration::from_millis(200)).await;
    let rows = rig.storage().list_run_cost_summaries(&rig.session_id);
    assert!(rows.expect("rows").is_empty() && rig.parts().is_empty());
    assert!(rig.published().0.is_empty());
}

/// Both attempts were billed.
#[tokio::test]
async fn test_retry_counts_both_attempts() {
    let failed = AtomicBool::new(false);
    let mut rig = Rig::new(json!({}), 128_000, move |_| {
        if failed.swap(true, Ordering::SeqCst) {
            return done();
        }
        let message = "connection reset by peer".to_string();
        events(vec![usage(200, 10), StreamEvent::Error { message }])
    });
    rig.send().await;
    let (summary, parts) = rig.summary().await;
    assert_eq!(summary.tokens, (300, 60));
    assert_eq!(
        figures(&parts),
        [(CostPurpose::Chat, 2, 300, 60, CostState::Estimated)]
    );
}

/// Such a turn is published as before, but must not make a sum unknown.
#[tokio::test]
async fn test_turn_that_sent_nothing_is_not_billed() {
    let mut rig = Rig::new(json!({}), 128_000, |_| panic!("nothing is to be sent"));
    rig.cancel.store(true, Ordering::Relaxed);
    rig.send().await;
    let (summary, _) = rig.summary().await;
    assert_eq!(summary.tokens, (0, 0));
    assert_eq!(
        (summary.detail.requests, summary.detail.state),
        (0, CostState::NotBilled)
    );
}

/// `/compact` is charged to the session but is not a turn.
#[tokio::test]
async fn test_manual_compaction_stores_its_cost_without_a_turn() {
    // The second answer is of no use, but was billed.
    for summary in ["## Objective\n- proceed", ""] {
        let config = json!({"compaction": {"keep": {"tokens": 0.05}}});
        let mut rig = Rig::new(config, 100_000, move |_| {
            events(vec![
                text(summary),
                finish(LlmFinishReason::Stop),
                usage(1000, 100),
            ])
        });
        rig.seed_long_history();
        let never = AtomicBool::new(false);
        let outcome = rig
            .processor
            .compact_session(&rig.session_id, &model(), "manual", &never)
            .await;
        assert_eq!(outcome.is_ok(), !summary.is_empty());
        assert_eq!(
            figures(&rig.parts()),
            [(CostPurpose::Compaction, 1, 1000, 100, CostState::Estimated)]
        );
        let runs = rig.storage().list_run_cost_summaries(&rig.session_id);
        assert!(runs.expect("runs").is_empty());
        let (summaries, requests) = rig.published();
        assert!(summaries.is_empty() && requests.is_empty());
    }
}

/// The price source accepts the connection and never answers.
#[tokio::test]
#[allow(clippy::await_holding_lock)] // the lock pins the process-wide catalog
async fn a_turn_does_not_wait_for_the_price_refresh() {
    use codemason_agent::cost::{Catalog, RefreshSource, install_catalog, start};

    let (task, connected) = {
        let _lock = crate::global_env_lock();
        install_catalog(Catalog::snapshot());
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await;
        let listener = listener.expect("a port");
        let source = RefreshSource {
            url: format!("http://{}/", listener.local_addr().expect("address")),
            ..RefreshSource::default()
        };
        let dir = crate::test_temp_root().join("no-price-catalog-here");
        let task = start(source, dir.join("price-catalog.json"));
        (task, listener.accept().await.expect("a download"))
    };
    let mut rig = Rig::new(json!({}), 100_000, |_| done());
    let since = std::time::Instant::now();
    rig.send().await;
    assert!(since.elapsed() < Duration::from_secs(2));
    assert!((rig.summary().await.0.cost - 0.000_75).abs() < 1e-9);
    assert!(!task.is_finished(), "the download still hangs");
    task.abort();
    drop(connected);
}

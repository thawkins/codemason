//! Automatic compaction at the default share of the context window.
//!
//! The turns run through a real processor with the built-in tools and the
//! `general` agent. The scripted model reports the size of each request it
//! gets, as a provider does.

use std::collections::HashMap;
use std::pin::Pin;
use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
use std::sync::{Arc, Mutex};

use anyhow::Result;
use codemason_agent::agent::{AgentInfo, ModelRef, builtin_agents};
use codemason_agent::compaction::estimate_chat_request_tokens;
use codemason_agent::event::{Event, EventBus};
use codemason_agent::llm::{ChatRequest, LlmClient, LlmFinishReason, StreamEvent};
use codemason_agent::permission::PermissionChecker;
use codemason_agent::provider::{ModelInfo, Provider, ProviderRegistry};
use codemason_agent::session::SessionManager;
use codemason_agent::session::processor::SessionProcessor;
use codemason_agent::storage::Storage;
use codemason_agent::tool::{Tool, ToolContext, ToolOutput, create_default_registry};
use codemason_config::{Capabilities, Config, Cost};
use codemason_types::message::{
    ImageData, Message, MessagePart, Role, ToolCallState, ToolCallStatus,
};
use futures::stream;

#[path = "support/processor_fixture.rs"]
mod processor_fixture;
#[path = "support/project_fixture.rs"]
mod project_fixture;

/// A model with a chosen context window that reports what each request costs.
#[derive(Clone)]
struct Model {
    window: usize,
    /// The size of every request it got that was not a summary, in order.
    sizes: Arc<Mutex<Vec<usize>>>,
    /// What it reports, in percent of the local estimate.
    count_percent: Arc<AtomicUsize>,
    /// Whether its summaries are cut off.
    cuts_summaries: Arc<AtomicBool>,
}

#[async_trait::async_trait]
impl LlmClient for Model {
    async fn chat(
        &self,
        request: ChatRequest,
    ) -> Result<Pin<Box<dyn futures::Stream<Item = StreamEvent> + Send>>> {
        let percent = self.count_percent.load(Ordering::SeqCst);
        let size = estimate_chat_request_tokens(&request) * percent / 100;
        let summary = request.tools.is_empty();
        if !summary {
            self.sizes.lock().expect("sizes").push(size);
        }
        let cut = summary && self.cuts_summaries.load(Ordering::SeqCst);
        Ok(Box::pin(stream::iter(vec![
            StreamEvent::TextDelta {
                text: "All is well.".to_string(),
            },
            StreamEvent::Usage {
                input_tokens: size as u64,
                output_tokens: 5,
            },
            StreamEvent::Finish {
                reason: if cut {
                    LlmFinishReason::Length
                } else {
                    LlmFinishReason::Stop
                },
            },
        ])))
    }
}

#[async_trait::async_trait]
impl Provider for Model {
    fn id(&self) -> &'static str {
        "ollama"
    }
    fn name(&self) -> &'static str {
        "Sized Mock"
    }
    fn default_models(&self) -> Vec<ModelInfo> {
        vec![ModelInfo {
            id: "sized".to_string(),
            provider_id: "ollama".to_string(),
            name: "Sized".to_string(),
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
            context_window: self.window,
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

/// A session on a model with a chosen context window.
struct Rig {
    processor: SessionProcessor,
    model: Model,
    events: tokio::sync::broadcast::Receiver<Event>,
    session: String,
    agent: AgentInfo,
    dir: tempfile::TempDir,
}

impl Rig {
    fn new(window: usize) -> Self {
        Self::with_config(window, Config::default())
    }

    fn with_config(window: usize, config: Config) -> Self {
        let model = Model {
            window,
            sizes: Arc::default(),
            count_percent: Arc::new(AtomicUsize::new(100)),
            cuts_summaries: Arc::default(),
        };
        let mut providers = ProviderRegistry::new();
        providers.register(Box::new(model.clone()));
        let bus = Arc::new(EventBus::new(4096));
        let storage = Arc::new(Storage::open_in_memory().expect("storage"));
        let processor = processor_fixture::processor(
            Arc::new(SessionManager::new(storage, Arc::clone(&bus))),
            Arc::new(providers),
            Arc::new(create_default_registry()),
            Arc::new(parking_lot::RwLock::new(PermissionChecker::new(vec![]))),
            Arc::clone(&bus),
            Some(config),
        );
        let dir = crate::test_temp_dir().expect("tempdir");
        let session = processor
            .session_manager
            .create_session(dir.path().to_path_buf())
            .expect("session");
        let general = builtin_agents().iter().find(|a| a.name == "general");
        let mut agent = AgentInfo::clone(general.expect("general"));
        agent.model = Some(ModelRef {
            provider_id: "ollama".to_string(),
            model_id: "sized".to_string(),
        });
        Self {
            processor,
            model,
            events: bus.subscribe(),
            session: session.id,
            agent,
            dir,
        }
    }

    /// Stores `tokens` of earlier conversation, in messages of 1,000 tokens.
    fn converse(&self, tokens: usize) {
        for turn in 0..tokens / 2_000 {
            let text = format!("{turn:04} {}", "x".repeat(3_995));
            for message in [
                Message::user_text(&self.session, &text),
                Message::assistant_text(&self.session, &text),
            ] {
                let storage = self.processor.session_manager.storage();
                storage.create_message(&message).expect("seed");
            }
        }
    }

    /// Stores `count` tool calls with results of 12,000 characters, about 3,000
    /// tokens, which is the most that a request carries in full.
    fn call_tools(&self, count: usize) {
        for call in 0..count {
            let part = MessagePart::ToolCall {
                tool: "Read".to_string(),
                call_id: format!("call-{call}"),
                state: Box::new(ToolCallState {
                    status: ToolCallStatus::Completed,
                    input: serde_json::json!({ "path": "notes.txt" }),
                    output: Some("x".repeat(12_000).into()),
                    error: None,
                    duration_ms: None,
                }),
            };
            self.store(Role::Assistant, part);
        }
    }

    /// Stores `count` messages with a picture, which costs about 1,000 tokens.
    fn show_pictures(&self, count: usize) {
        let path = self.dir.path().join("picture.png");
        std::fs::write(&path, b"png").expect("picture");
        for _ in 0..count {
            let image = ImageData {
                mime_type: "image/png".to_string(),
                path: path.clone(),
            };
            self.store(Role::User, MessagePart::Image(Box::new(image)));
        }
    }

    fn store(&self, role: Role, part: MessagePart) {
        let message = Message::new(&self.session, role, vec![part]);
        let storage = self.processor.session_manager.storage();
        storage.create_message(&message).expect("seed");
    }

    /// Makes the system prompt longer, as project instructions do.
    fn with_longer_prompt(mut self, tokens: usize) -> Self {
        let prompt = self.agent.prompt.as_deref().unwrap_or_default();
        self.agent.prompt = Some(format!("{prompt}\n{}", "x".repeat(tokens * 4)).into());
        self
    }

    async fn compact(&self) {
        let model = self.agent.model.clone().expect("model");
        self.processor
            .compact_session(&self.session, &model, "manual", &AtomicBool::new(false))
            .await
            .expect("compacted");
    }

    /// Runs one turn. Returns how often it compacted, and the size of its request.
    async fn turn(&mut self) -> (usize, usize) {
        self.send("go on").await
    }

    /// The same with a prompt.
    async fn send(&mut self, prompt: &str) -> (usize, usize) {
        let cancel = Arc::new(AtomicBool::new(false));
        self.processor
            .process_message(&self.session, prompt, &self.agent, cancel)
            .await
            .expect("the turn ends");
        let compactions = std::iter::from_fn(|| self.events.try_recv().ok())
            .filter(|event| matches!(event, Event::CompressionStarted { .. }))
            .count();
        let size = *self.model.sizes.lock().expect("sizes").last().expect("one");
        (compactions, size)
    }
}

/// Compactions in four turns in a row, and the size of the last request.
async fn four_turns(rig: &mut Rig) -> ([usize; 4], usize) {
    let mut compactions = [0; 4];
    let mut size = 0;
    for turn in &mut compactions {
        (*turn, size) = rig.turn().await;
    }
    (compactions, size)
}

#[tokio::test]
async fn a_window_of_one_million_compacts_at_400k() {
    let mut rig = Rig::new(1_000_000);
    rig.converse(340_000);
    let (compactions, size) = rig.turn().await;
    assert!((390_000..400_000).contains(&size), "just under: {size}");
    assert_eq!(compactions, 0);

    rig.converse(10_000);
    let (compactions, size) = four_turns(&mut rig).await;
    assert_eq!(compactions, [1, 0, 0, 0]);
    assert!(size < 260_000, "a fifth of the window is kept: {size}");
}

/// The tail that is kept leaves room under the limit of 80,000 tokens.
#[tokio::test]
async fn a_window_of_200k_stays_under_its_limit_after_a_compaction() {
    let mut rig = Rig::new(200_000);
    assert_eq!(four_turns(&mut rig).await.0, [0; 4], "nothing to compact");

    rig.converse(40_000);
    let (compactions, size) = four_turns(&mut rig).await;
    assert_eq!(compactions, [1, 0, 0, 0]);
    assert!(size < 70_000, "{size}");
}

/// The system prompt and the tools alone are over 40 % of these windows.
#[tokio::test]
async fn a_small_window_compacts_after_growth_and_not_at_every_turn() {
    for (window, less, more) in [(128_000, 20_000, 8_000), (32_000, 4_000, 4_000)] {
        let mut rig = Rig::new(window);
        let (compactions, size) = four_turns(&mut rig).await;
        assert_eq!(compactions, [0; 4], "{window}: an empty session");
        assert!(size > window * 4 / 10, "{window}: over the limit: {size}");

        rig.converse(less);
        assert_eq!(four_turns(&mut rig).await.0, [0; 4], "{window}: grew a bit");

        rig.converse(more);
        let (compactions, size) = four_turns(&mut rig).await;
        assert_eq!(compactions, [1, 0, 0, 0], "{window}: grew by 20 %");

        rig.converse(less);
        assert_eq!(
            four_turns(&mut rig).await.0,
            [0; 4],
            "{window}: from {size}"
        );
        rig.converse(more);
        assert_eq!(
            four_turns(&mut rig).await.0,
            [1, 0, 0, 0],
            "{window}: again"
        );
    }
}

/// A provider can count more tokens than the local estimate. What it reports
/// after a compaction is what the next one waits for.
#[tokio::test]
async fn a_request_that_stays_over_the_limit_is_not_compacted_at_every_turn() {
    let mut rig = Rig::new(200_000);
    rig.model.count_percent.store(150, Ordering::SeqCst);
    rig.converse(40_000);
    let (compactions, size) = four_turns(&mut rig).await;
    assert_eq!(compactions, [1, 0, 0, 0]);
    assert!(size > 80_000, "still over the limit: {size}");

    // 20 % of the window is 40,000 tokens, as this provider counts them.
    rig.converse(20_000);
    assert_eq!(four_turns(&mut rig).await.0, [0; 4]);
    rig.converse(20_000);
    assert_eq!(four_turns(&mut rig).await.0, [1, 0, 0, 0]);
}

/// The same on a small window, where even the buffer limit is out of reach.
#[tokio::test]
async fn a_request_that_stays_over_the_buffer_limit_is_not_compacted_at_every_turn() {
    let mut rig = Rig::new(128_000);
    rig.model.count_percent.store(160, Ordering::SeqCst);
    rig.converse(50_000);
    let (compactions, size) = four_turns(&mut rig).await;
    assert_eq!(compactions, [1, 0, 0, 0]);
    assert!(size > 115_200, "{size}");
}

/// The app compacts before it sends a prompt, and the turn of that prompt
/// checks again.
#[tokio::test]
async fn a_prompt_is_compacted_once_by_the_two_checks() {
    for window in [32_000, 128_000, 200_000] {
        let mut rig = Rig::new(window);
        rig.converse(window / 2);
        // The longest message goes last, so that it is kept.
        let long = "x".repeat(window * 2);
        let message = Message::user_text(&rig.session, &long);
        let storage = rig.processor.session_manager.storage();
        storage.create_message(&message).expect("seed");
        let model = rig.agent.model.clone().expect("model");
        rig.processor
            .compact_session(&rig.session, &model, "auto", &AtomicBool::new(false))
            .await
            .expect("compacted");
        let (compactions, size) = rig.turn().await;
        assert!(size > window * 4 / 10, "{window}: over the limit: {size}");
        assert_eq!(compactions, 1, "{window}: only the one of the app");
    }
}

/// `/compact` is not held back, also when it cannot help.
#[tokio::test]
async fn a_compaction_by_hand_always_runs() {
    let mut rig = Rig::new(128_000);
    rig.converse(4_000);
    let model = rig.agent.model.clone().expect("model");
    assert_eq!(rig.turn().await.0, 0);
    for _ in 0..2 {
        rig.processor
            .compact_session(&rig.session, &model, "manual", &AtomicBool::new(false))
            .await
            .expect("compacted");
        assert_eq!(rig.turn().await.0, 1, "only the one by hand");
    }
}

/// Compactions in four turns that each add `tokens`, and the size of the last
/// request.
async fn four_growing_turns(rig: &mut Rig, tokens: usize) -> ([usize; 4], usize) {
    let mut compactions = [0; 4];
    let mut size = 0;
    for turn in &mut compactions {
        rig.converse(tokens);
        (*turn, size) = rig.turn().await;
    }
    (compactions, size)
}

/// The system prompt and the tools are just under the limit of 80,000 tokens,
/// so a compaction leaves hardly any room.
#[tokio::test]
async fn a_compaction_that_leaves_little_room_does_not_run_at_every_turn() {
    let mut rig = Rig::new(200_000).with_longer_prompt(22_000);
    rig.converse(42_000);
    let (compactions, size) = four_growing_turns(&mut rig, 4_000).await;
    assert_eq!(compactions, [1, 0, 0, 0]);
    assert!(size > 80_000, "over the limit again: {size}");
}

/// The system prompt and the tools take 88,000 of the 115,200 tokens that fit.
#[tokio::test]
async fn a_large_fixed_part_leaves_room_for_several_turns_on_128k() {
    let mut rig = Rig::new(128_000).with_longer_prompt(36_000);
    rig.converse(26_000);
    let (compactions, size) = four_growing_turns(&mut rig, 2_000).await;
    assert!(size < 115_200, "the reply fits: {size}");
    assert_eq!(compactions, [1, 0, 0, 0]);
}

/// A long prompt after a compaction is not a part of what that one left.
#[tokio::test]
async fn a_long_prompt_after_a_compaction_does_not_hold_back_the_next_one() {
    let mut rig = Rig::new(200_000);
    rig.converse(40_000);
    rig.compact().await;
    let log = "x".repeat(72_000);
    let (compactions, size) = rig.send(&log).await;
    assert_eq!(compactions, 1, "the one by hand");
    assert!(size > 80_000, "the prompt is over the limit: {size}");
    let (compactions, size) = rig.turn().await;
    assert_eq!(compactions, 1);
    assert!(size < 80_000, "it helped: {size}");
}

/// No request was measured since the start of the program.
#[tokio::test]
async fn a_compaction_by_hand_of_a_resumed_session_leaves_room() {
    let mut rig = Rig::new(200_000);
    rig.converse(60_000);
    rig.compact().await;
    let (_, size) = rig.turn().await;
    assert!(size < 70_000, "{size}");
}

/// A bridged tool that is too large for the window.
struct HugeTool;

#[async_trait::async_trait]
impl Tool for HugeTool {
    fn name(&self) -> &'static str {
        "mcp_srv_huge"
    }
    fn description(&self) -> &'static str {
        "huge"
    }
    fn parameters_schema(&self) -> serde_json::Value {
        serde_json::json!({ "type": "object", "description": "x".repeat(400_000) })
    }
    fn permission_category(&self) -> &'static str {
        "mcp"
    }
    async fn execute(&self, _: serde_json::Value, _: &ToolContext) -> Result<ToolOutput> {
        unreachable!("never called")
    }
}

/// Tools that are left out of a request are no part of its size, and the size
/// is known with automatic compaction off, too.
#[tokio::test]
async fn the_fixed_part_is_the_one_of_the_request_that_was_sent() {
    for auto in [true, false] {
        let config = serde_json::json!({ "compaction": { "auto": auto } });
        let config = serde_json::from_value(config).expect("config");
        let mut rig = Rig::with_config(128_000, config);
        rig.processor.tool_registry.register(Arc::new(HugeTool));
        let (_, size) = rig.turn().await;
        assert!(size < 100_000, "the huge tool is not sent: {size}");
        let state = rig
            .processor
            .session_manager
            .session_state_cache(&rig.session);
        let fixed = state.lock().expect("state").fixed_tokens();
        assert!((50_000..size).contains(&fixed), "auto {auto}: {fixed}");
    }
}

/// What is kept is measured as it is sent: a tool result in full, not as the
/// summary shows it, and a picture at the cost of its pixels.
#[tokio::test]
async fn a_tail_of_tool_results_or_pictures_fits_under_the_limit() {
    for pictures in [false, true] {
        let mut rig = Rig::new(200_000);
        if pictures {
            rig.show_pictures(60);
        } else {
            rig.call_tools(30);
        }
        let mut compactions = [0; 4];
        for turn in &mut compactions {
            let size;
            (*turn, size) = rig.turn().await;
            assert!(size < 80_000, "pictures {pictures}: {size}");
        }
        assert_eq!(compactions, [1, 0, 0, 0], "pictures {pictures}");
    }
}

/// The user's 40 % hold for each compaction, not only for the first: 52,000 and
/// 60,000 tokens of system prompt and tools leave room for a conversation.
#[tokio::test]
async fn the_second_compaction_on_200k_comes_near_the_limit_too() {
    for (longer, tools) in [(0, true), (0, false), (8_000, false)] {
        let mut rig = Rig::new(200_000).with_longer_prompt(longer);
        let mut before = 0;
        let mut at = Vec::new();
        while at.len() < 3 {
            if tools {
                rig.call_tools(1);
            } else {
                rig.converse(2_000);
            }
            let (compactions, size) = rig.turn().await;
            if compactions > 0 {
                at.push(before);
            }
            before = size;
            assert!(size < 90_000, "{longer}, {tools}: {size} after {at:?}");
        }
        for size in at {
            assert!(
                (74_000..=80_000).contains(&size),
                "{longer}, {tools}: {size}"
            );
        }
    }
}

/// A summary that was cut off in a window that is nearly full is tried again
/// before nothing fits any more.
#[tokio::test]
async fn a_cut_off_summary_is_tried_again_before_the_window_is_full() {
    let mut rig = Rig::new(200_000);
    rig.model.cuts_summaries.store(true, Ordering::SeqCst);
    // A repository of its own: the system prompt shows the git status, and each
    // changed file of this checkout would make the requests larger.
    project_fixture::git(rig.dir.path(), &["init", "--quiet"]);
    // The system prompt and the tools change with the program, so their size is
    // measured. A message of 1,000 tokens costs 10 more in a request: this fills
    // the window to 183,000 to 185,000 tokens, and the 14 messages below take it
    // past the next try at 98 % of the window, 196,000.
    let (compactions, fixed) = rig.turn().await;
    assert_eq!(compactions, 0, "nothing to compact: {fixed}");
    rig.converse(183_500 - fixed);
    let (compactions, size) = rig.turn().await;
    assert!((181_000..186_000).contains(&size), "{size}");
    assert_eq!(compactions, 1);

    rig.converse(6_000);
    assert_eq!(rig.turn().await.0, 0, "not at each turn");

    rig.converse(8_000);
    let (compactions, size) = rig.turn().await;
    assert!((196_000..200_000).contains(&size), "{size}");
    assert_eq!(compactions, 1);
}

/// Where the system prompt and the tools are over the limit from the start, the
/// next compaction waits for 20 % of the window, also when tool results are kept.
#[tokio::test]
async fn kept_tool_results_do_not_count_as_growth() {
    let mut rig = Rig::new(128_000);
    let mut compactions = Vec::new();
    for calls in [20, 5, 5] {
        rig.call_tools(calls);
        compactions.push(rig.turn().await.0);
    }
    assert_eq!(compactions, [1, 0, 1], "15,000 tokens more, then 30,000");
}

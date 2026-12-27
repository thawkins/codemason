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
use codemason_agent::tool::create_default_registry;
use codemason_config::{Capabilities, Config, Cost};
use codemason_types::message::Message;
use futures::stream;

#[path = "support/processor_fixture.rs"]
mod processor_fixture;

/// A model with a chosen context window that reports what each request costs.
#[derive(Clone)]
struct Model {
    window: usize,
    /// The size of every request it got that was not a summary, in order.
    sizes: Arc<Mutex<Vec<usize>>>,
    /// What it reports, in percent of the local estimate.
    count_percent: Arc<AtomicUsize>,
}

#[async_trait::async_trait]
impl LlmClient for Model {
    async fn chat(
        &self,
        request: ChatRequest,
    ) -> Result<Pin<Box<dyn futures::Stream<Item = StreamEvent> + Send>>> {
        let percent = self.count_percent.load(Ordering::SeqCst);
        let size = estimate_chat_request_tokens(&request) * percent / 100;
        if !request.tools.is_empty() {
            self.sizes.lock().expect("sizes").push(size);
        }
        Ok(Box::pin(stream::iter(vec![
            StreamEvent::TextDelta {
                text: "All is well.".to_string(),
            },
            StreamEvent::Usage {
                input_tokens: size as u64,
                output_tokens: 5,
            },
            StreamEvent::Finish {
                reason: LlmFinishReason::Stop,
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
    _dir: tempfile::TempDir,
}

impl Rig {
    fn new(window: usize) -> Self {
        let model = Model {
            window,
            sizes: Arc::default(),
            count_percent: Arc::new(AtomicUsize::new(100)),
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
            Some(Config::default()),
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
            _dir: dir,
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

    /// Runs one turn. Returns how often it compacted, and the size of its request.
    async fn turn(&mut self) -> (usize, usize) {
        let cancel = Arc::new(AtomicBool::new(false));
        self.processor
            .process_message(&self.session, "go on", &self.agent, cancel)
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

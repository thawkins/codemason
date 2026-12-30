//! Integration test for thinking propagation through the session pipeline.

#[path = "support/processor_fixture.rs"]
mod processor_fixture;

use std::collections::HashMap;
use std::pin::Pin;
use std::sync::Arc;
use std::sync::Mutex;
use std::sync::atomic::AtomicBool;

use anyhow::Result;
use codemason_agent::agent::{AgentInfo, ModelRef};
use codemason_agent::event::EventBus;
use codemason_agent::llm::{ChatRequest, LlmClient, LlmFinishReason, StreamEvent};
use codemason_agent::permission::PermissionChecker;
use codemason_agent::provider::{ModelInfo, Provider, ProviderRegistry};
use codemason_agent::session::SessionManager;
use codemason_agent::storage::Storage;
use codemason_agent::tool;
use codemason_config::{Capabilities, Cost};
use codemason_types::{ThinkingConfig, ThinkingLevel};
use futures::stream;

#[derive(Clone)]
struct MockProvider {
    captured_requests: Arc<Mutex<Vec<ChatRequest>>>,
}

struct MockClient {
    captured_requests: Arc<Mutex<Vec<ChatRequest>>>,
}

#[async_trait::async_trait]
impl LlmClient for MockClient {
    async fn chat(
        &self,
        request: ChatRequest,
    ) -> Result<Pin<Box<dyn futures::Stream<Item = StreamEvent> + Send>>> {
        self.captured_requests
            .lock()
            .expect("captured requests lock")
            .push(request);
        Ok(Box::pin(stream::iter(vec![
            StreamEvent::TextDelta {
                text: "ok".to_string(),
            },
            StreamEvent::Finish {
                reason: LlmFinishReason::Stop,
            },
        ])))
    }
}

#[async_trait::async_trait]
impl Provider for MockProvider {
    fn id(&self) -> &'static str {
        "ollama"
    }

    fn name(&self) -> &'static str {
        "Mock Ollama"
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
                reasoning: true,
                streaming: true,
                vision: false,
                tool_use: true,
                thinking_levels: vec![ThinkingLevel::Auto, ThinkingLevel::Off],
            },
            context_window: 128_000,
            max_output: Some(8_192),
            request_multiplier: None,
            thinking_config: Some(ThinkingConfig::new(ThinkingLevel::Auto)),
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
        Ok(Box::new(MockClient {
            captured_requests: Arc::clone(&self.captured_requests),
        }))
    }
}

#[tokio::test]
async fn test_process_message_forwards_agent_thinking_to_chat_request() {
    let captured_requests = Arc::new(Mutex::new(Vec::new()));
    let mut provider_registry = ProviderRegistry::new();
    provider_registry.register(Box::new(MockProvider {
        captured_requests: Arc::clone(&captured_requests),
    }));

    let event_bus = Arc::new(EventBus::new(32));
    let storage = Arc::new(Storage::open_in_memory().expect("in-memory storage"));
    let session_manager = Arc::new(SessionManager::new(storage.clone(), event_bus.clone()));
    let tool_registry = Arc::new(tool::create_default_registry());
    let permission_checker = Arc::new(parking_lot::RwLock::new(PermissionChecker::new(vec![])));
    let processor = processor_fixture::processor(
        session_manager.clone(),
        Arc::new(provider_registry),
        tool_registry,
        permission_checker,
        event_bus,
        None,
    );
    let working_dir = crate::test_temp_dir().expect("tempdir");
    let session = session_manager
        .create_session(working_dir.path().to_path_buf())
        .expect("session should be created");

    let mut agent = AgentInfo::new("general", "General");
    agent.model = Some(ModelRef {
        provider_id: "ollama".to_string(),
        model_id: "qwen3:latest".to_string(),
    });
    agent.thinking = Some(ThinkingConfig::new(ThinkingLevel::High));

    let reply = processor
        .process_message(
            &session.id,
            "hello",
            &agent,
            Arc::new(AtomicBool::new(false)),
        )
        .await
        .expect("process_message should succeed");

    assert_eq!(reply.text_content(), "ok");
    let captured = captured_requests.lock().expect("captured requests lock");
    assert_eq!(captured.len(), 1);
    assert_eq!(
        captured[0].thinking,
        Some(ThinkingConfig::new(ThinkingLevel::High))
    );
}

/// Runs one turn of `agent` through a processor whose only provider is a mock
/// `ollama` model that carries `ThinkingConfig::new(Auto)` in its metadata, and
/// returns the requests it received.
async fn turn_requests(agent: &AgentInfo, prepare: impl FnOnce(&Storage)) -> Vec<ChatRequest> {
    let captured_requests = Arc::new(Mutex::new(Vec::new()));
    let mut provider_registry = ProviderRegistry::new();
    provider_registry.register(Box::new(MockProvider {
        captured_requests: Arc::clone(&captured_requests),
    }));

    let event_bus = Arc::new(EventBus::new(32));
    let storage = Arc::new(Storage::open_in_memory().expect("in-memory storage"));
    prepare(&storage);
    let session_manager = Arc::new(SessionManager::new(storage.clone(), event_bus.clone()));
    let tool_registry = Arc::new(tool::create_default_registry());
    let permission_checker = Arc::new(parking_lot::RwLock::new(PermissionChecker::new(vec![])));
    let processor = processor_fixture::processor(
        session_manager.clone(),
        Arc::new(provider_registry),
        tool_registry,
        permission_checker,
        event_bus,
        None,
    );
    let working_dir = crate::test_temp_dir().expect("tempdir");
    let session = session_manager
        .create_session(working_dir.path().to_path_buf())
        .expect("session should be created");

    processor
        .process_message(
            &session.id,
            "hello",
            agent,
            Arc::new(AtomicBool::new(false)),
        )
        .await
        .expect("process_message should succeed");

    let captured = captured_requests.lock().expect("captured requests lock");
    captured.clone()
}

fn general_agent_on_the_mock_model() -> AgentInfo {
    let mut agent = AgentInfo::new("general", "General");
    agent.model = Some(ModelRef {
        provider_id: "ollama".to_string(),
        model_id: "qwen3:latest".to_string(),
    });
    agent
}

#[tokio::test]
async fn test_process_message_resolves_thinking_for_an_agent_that_has_none() {
    // A sub-agent, a background agent and a `cdmn serve` turn are resolved
    // without a thinking level. They must still carry one: the provider
    // default is not the user's choice.
    let agent = general_agent_on_the_mock_model();
    assert!(agent.thinking.is_none());

    let captured = turn_requests(&agent, |_| {}).await;

    assert_eq!(captured.len(), 1);
    assert_eq!(
        captured[0].thinking,
        Some(ThinkingConfig::new(ThinkingLevel::Auto)),
        "a turn with no level of its own takes the model's declared thinking config"
    );
}

#[tokio::test]
async fn test_process_message_follows_the_persisted_thinking_level() {
    let agent = general_agent_on_the_mock_model();
    assert!(agent.thinking.is_none());

    let captured = turn_requests(&agent, |storage| {
        storage
            .set_setting("thinking_level", "off")
            .expect("store thinking level");
        storage
            .set_setting("thinking_level_explicit", "1")
            .expect("store the explicit flag");
    })
    .await;

    assert_eq!(captured.len(), 1);
    assert_eq!(
        captured[0].thinking,
        Some(ThinkingConfig::off()),
        "the level the user picked outranks the model's own default"
    );
}

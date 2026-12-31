//! Tests for `RouterClient` prompt routing and provider delegation.
//!
//! These tests verify that the router client classifies prompts into the
//! correct tier (bucket), resolves the primary model for that tier, and
//! delegates the request to a downstream provider's client.

// The Rust 2024 `std::env::set_var` migration: the Bedrock credential-rotation
// test sets `AWS_*` variables while holding `crate::global_env_lock()`.
#![allow(unsafe_code)]

use std::collections::HashMap;
use std::sync::Arc;

use anyhow::Result;
use serde_json::Value;

use codemason_llm::llm::{
    ChatContent, ChatMessage, ChatRequest, ContentPart, LlmClient, StreamEvent,
};
use codemason_llm::provider::{ModelInfo, Provider, ProviderRegistry};
use codemason_llm::providers::mock_llm_client::{MockLlmClient, MockScenario};
use codemason_llm::providers::router_client::RouterClient;
use codemason_llm::providers::router_config::{RouterConfig, Tier, TierConfig, TierEntry};

/// A fake provider that always returns a `MockLlmClient` and records the
/// provider/model it was asked to serve.
struct FakeProvider {
    id: &'static str,
    name: &'static str,
    seen_model: std::sync::Arc<std::sync::Mutex<Option<String>>>,
    models: Vec<ModelInfo>,
}

impl FakeProvider {
    const fn with_models(
        id: &'static str,
        name: &'static str,
        seen_model: std::sync::Arc<std::sync::Mutex<Option<String>>>,
        models: Vec<ModelInfo>,
    ) -> Self {
        Self {
            id,
            name,
            seen_model,
            models,
        }
    }
}

#[async_trait::async_trait]
impl Provider for FakeProvider {
    fn id(&self) -> &str {
        self.id
    }

    fn name(&self) -> &str {
        self.name
    }

    fn default_models(&self) -> Vec<ModelInfo> {
        self.models.clone()
    }

    fn as_any_static(&self) -> &dyn std::any::Any {
        self
    }

    async fn create_client(
        &self,
        _api_key: &str,
        _base_url: Option<&str>,
        options: &HashMap<String, Value>,
    ) -> Result<Box<dyn LlmClient>> {
        if let Some(Value::String(model)) = options.get("model_id") {
            *self.seen_model.lock().unwrap() = Some(model.clone());
        }
        Ok(Box::new(MockLlmClient::with_scenario(
            MockScenario::SimpleTextReply,
        )))
    }
}

fn model_info(id: &str, vision: bool) -> ModelInfo {
    ModelInfo {
        id: id.to_string(),
        provider_id: "fake".to_string(),
        name: id.to_string(),
        cost: codemason_config::Cost {
            input: 0.0,
            output: 0.0,
        },
        capabilities: codemason_config::Capabilities {
            reasoning: false,
            streaming: true,
            vision,
            tool_use: true,
            thinking_levels: Vec::new(),
        },
        context_window: 128_000,
        max_output: None,
        request_multiplier: None,
        thinking_config: None,
        max_context_window: None,
    }
}

/// Build a `RouterConfig` with a single known model per tier so the selected
/// model is deterministic and easy to assert against.
fn config_with_known_models() -> RouterConfig {
    let mut config = RouterConfig {
        enabled: true,
        ..RouterConfig::default()
    };
    let make_tier = |tier: Tier, provider: &str, model: &str| {
        (
            tier.to_string(),
            TierConfig {
                models: vec![TierEntry {
                    provider_id: provider.to_string(),
                    model: model.to_string(),
                }],
                timeout_ms: None,
            },
        )
    };
    config.tiers.insert(
        make_tier(Tier::Simple, "fake", "qwen2.5:1.5b").0,
        make_tier(Tier::Simple, "fake", "qwen2.5:1.5b").1,
    );
    config.tiers.insert(
        make_tier(Tier::Medium, "fake", "gpt-4.1-mini").0,
        make_tier(Tier::Medium, "fake", "gpt-4.1-mini").1,
    );
    config.tiers.insert(
        make_tier(Tier::Complex, "fake", "claude-sonnet-4-20250514").0,
        make_tier(Tier::Complex, "fake", "claude-sonnet-4-20250514").1,
    );
    config.tiers.insert(
        make_tier(Tier::Reasoning, "fake", "claude-opus-4-20250514").0,
        make_tier(Tier::Reasoning, "fake", "claude-opus-4-20250514").1,
    );
    config
}

fn registry_with_fake_provider() -> (Arc<ProviderRegistry>, Arc<std::sync::Mutex<Option<String>>>) {
    let mut registry = ProviderRegistry::new();
    let seen_model = Arc::new(std::sync::Mutex::new(None));
    registry.register(Box::new(FakeProvider::with_models(
        "fake",
        "Fake Provider",
        Arc::clone(&seen_model),
        vec![],
    )));
    (Arc::new(registry), seen_model)
}

fn registry_with_fake_models(
    models: Vec<ModelInfo>,
) -> (Arc<ProviderRegistry>, Arc<std::sync::Mutex<Option<String>>>) {
    let mut registry = ProviderRegistry::new();
    let seen_model = Arc::new(std::sync::Mutex::new(None));
    registry.register(Box::new(FakeProvider::with_models(
        "fake",
        "Fake Provider",
        Arc::clone(&seen_model),
        models,
    )));
    (Arc::new(registry), seen_model)
}

fn request_with_prompt(text: &str) -> ChatRequest {
    ChatRequest {
        model: "router".to_string(),
        messages: Arc::new(vec![ChatMessage {
            role: "user".to_string(),
            content: ChatContent::Text(text.to_string()),
        }]),
        tools: Arc::new(vec![]),
        temperature: None,
        top_p: None,
        max_tokens: None,
        system: None,
        options: HashMap::new(),
        session_id: None,
        request_id: None,
        stream_timeout_secs: None,
        thinking: None,
    }
}

async fn collect_events(
    mut stream: std::pin::Pin<Box<dyn futures::Stream<Item = StreamEvent> + Send>>,
) -> Vec<StreamEvent> {
    use futures::StreamExt;
    let mut collected = Vec::new();
    while let Some(event) = stream.next().await {
        collected.push(event);
    }
    collected
}

/// A trivial prompt should classify into SIMPLE and delegate to the simple-tier
/// model, rewriting the request `model` field to the downstream model id.
#[tokio::test]
async fn test_router_simple_prompt_delegates_to_downstream_model() {
    let (registry, seen_model) = registry_with_fake_provider();
    let client = RouterClient::new(config_with_known_models(), Some(registry), None);
    let result = client.chat(request_with_prompt("hi")).await;
    assert!(
        result.is_ok(),
        "router chat should delegate, got: {:?}",
        result.as_ref().err()
    );
    let events = collect_events(result.unwrap()).await;
    assert!(!events.is_empty(), "downstream mock should emit events");
    assert_eq!(
        seen_model.lock().unwrap().as_deref(),
        Some("qwen2.5:1.5b"),
        "router should rewrite request model to downstream model id"
    );
}

/// A reasoning-heavy prompt should classify into REASONING when the classifier
/// is configured with strong reasoning-weighting boundaries and delegate to the
/// reasoning-tier model.
#[tokio::test]
async fn test_router_reasoning_prompt_delegates_to_reasoning_model() {
    let mut config = config_with_known_models();
    // Lower the reasoning boundary so this proof prompt crosses into REASONING.
    config.boundaries.medium_complex = 0.05;
    config.boundaries.complex_reasoning = 0.10;
    let (registry, seen_model) = registry_with_fake_provider();
    let client = RouterClient::new(config, Some(registry), None);
    let result = client
        .chat(request_with_prompt("prove the infinitude of primes"))
        .await;
    assert!(
        result.is_ok(),
        "router chat should delegate, got: {:?}",
        result.as_ref().err()
    );
    let events = collect_events(result.unwrap()).await;
    assert!(!events.is_empty(), "downstream mock should emit events");
    assert_eq!(
        seen_model.lock().unwrap().as_deref(),
        Some("claude-opus-4-20250514"),
        "router should select the reasoning-tier model"
    );
}

/// When a tier has no models, the router falls back to other tiers before giving
/// up. A SIMPLE prompt with an empty SIMPLE tier should still find the MEDIUM
/// tier's model.
#[tokio::test]
async fn test_router_empty_tier_falls_back_to_other_tiers() {
    let mut config = config_with_known_models();
    // Empty the SIMPLE tier so the router must fall back to MEDIUM.
    config.tiers.insert(
        Tier::Simple.to_string(),
        TierConfig {
            models: vec![],
            timeout_ms: None,
        },
    );
    let (registry, seen_model) = registry_with_fake_provider();
    let client = RouterClient::new(config, Some(registry), None);
    let result = client.chat(request_with_prompt("hi")).await;
    assert!(
        result.is_ok(),
        "router should fall back to another tier, got: {:?}",
        result.as_ref().err()
    );
    let events = collect_events(result.unwrap()).await;
    assert!(!events.is_empty(), "downstream mock should emit events");
    assert_eq!(
        seen_model.lock().unwrap().as_deref(),
        Some("gpt-4.1-mini"),
        "router should fall back to the medium-tier model"
    );
}

/// When every tier is empty, the router reports that no suitable model is
/// configured.
#[tokio::test]
async fn test_router_all_empty_tiers_reports_no_model() {
    let mut config = RouterConfig::default();
    for tier in Tier::all() {
        config.tiers.insert(
            tier.to_string(),
            TierConfig {
                models: vec![],
                timeout_ms: None,
            },
        );
    }
    let (registry, _seen_model) = registry_with_fake_provider();
    let client = RouterClient::new(config, Some(registry), None);
    let result = client.chat(request_with_prompt("hi")).await;
    let msg = match result {
        Ok(_) => panic!("router chat should fail when every tier is empty"),
        Err(e) => e.to_string(),
    };
    assert!(
        msg.contains("no suitable model"),
        "error should indicate no model is configured, got: {msg}"
    );
}

/// A `/reasoning` modifier should force the REASONING tier regardless of the
/// underlying prompt complexity, and the selected model should be the
/// reasoning-tier model.
#[tokio::test]
async fn test_router_reasoning_modifier_delegates_to_reasoning_model() {
    let (registry, seen_model) = registry_with_fake_provider();
    let client = RouterClient::new(config_with_known_models(), Some(registry), None);
    let result = client
        .chat(request_with_prompt("/reasoning explain rust lifetimes"))
        .await;
    assert!(
        result.is_ok(),
        "router chat should delegate, got: {:?}",
        result.as_ref().err()
    );
    let events = collect_events(result.unwrap()).await;
    assert!(!events.is_empty(), "downstream mock should emit events");
    assert_eq!(
        seen_model.lock().unwrap().as_deref(),
        Some("claude-opus-4-20250514"),
        "router should select the reasoning-tier model for /reasoning modifier"
    );
}

/// A request with an image attachment should set `requires_vision` and cause
/// the router to skip non-vision models in the resolved tier.
#[tokio::test]
async fn test_router_image_attachment_requires_vision_model() {
    use codemason_llm::llm::ContentPart;
    use codemason_llm::providers::router_client::extract_attachments;

    let request = ChatRequest {
        model: "router".to_string(),
        messages: Arc::new(vec![ChatMessage {
            role: "user".to_string(),
            content: ChatContent::Parts(vec![
                ContentPart::ImageUrl {
                    url: "data:image/png;base64,iVBORw0KGgo=".to_string(),
                },
                ContentPart::Text {
                    text: "What is in this image?".to_string(),
                },
            ]),
        }]),
        tools: Arc::new(vec![]),
        temperature: None,
        top_p: None,
        max_tokens: None,
        system: None,
        options: HashMap::new(),
        session_id: None,
        request_id: None,
        stream_timeout_secs: None,
        thinking: None,
    };

    let attachments = extract_attachments(&request);
    assert!(
        attachments.has_media(),
        "image attachment should be detected"
    );
    assert_eq!(attachments.image_count, 1);

    let config = config_with_known_models();
    let (registry, seen_model) = registry_with_fake_models(vec![
        model_info("qwen2.5:1.5b", false),
        model_info("gpt-4.1-mini", false),
        model_info("claude-sonnet-4-20250514", true),
        model_info("claude-opus-4-20250514", true),
    ]);

    let client = RouterClient::new(config, Some(registry), None);
    let result = client.chat(request).await;
    assert!(
        result.is_ok(),
        "router chat should delegate to vision model, got: {:?}",
        result.as_ref().err()
    );
    let _ = collect_events(result.unwrap()).await;
    assert_eq!(
        seen_model.lock().unwrap().as_deref(),
        Some("claude-sonnet-4-20250514"),
        "router should select the vision-capable COMPLEX tier model"
    );
}

/// A continuation call (last user message is tool results, not a fresh prompt)
/// should reuse the previously selected model and NOT re-classify.
///
/// The agent loop appends tool results as a "user"-role message after every
/// tool execution. Without the continuation guard, the router would
/// re-classify the tool output and re-log on every iteration.
#[tokio::test]
async fn test_router_continuation_reuses_cached_model_without_reclassifying() {
    use std::sync::atomic::{AtomicUsize, Ordering};

    // Track how many times the downstream provider's create_client is called.
    // The router calls create_client once per chat() invocation.
    let create_count = Arc::new(AtomicUsize::new(0));

    struct CountingProvider {
        id: &'static str,
        name: &'static str,
        seen_model: Arc<std::sync::Mutex<Option<String>>>,
        create_count: Arc<AtomicUsize>,
    }

    #[async_trait::async_trait]
    impl Provider for CountingProvider {
        fn id(&self) -> &str {
            self.id
        }
        fn name(&self) -> &str {
            self.name
        }
        fn default_models(&self) -> Vec<ModelInfo> {
            vec![]
        }
        fn as_any_static(&self) -> &dyn std::any::Any {
            self
        }
        async fn create_client(
            &self,
            _api_key: &str,
            _base_url: Option<&str>,
            options: &HashMap<String, Value>,
        ) -> Result<Box<dyn LlmClient>> {
            self.create_count.fetch_add(1, Ordering::SeqCst);
            if let Some(Value::String(model)) = options.get("model_id") {
                *self.seen_model.lock().unwrap() = Some(model.clone());
            }
            Ok(Box::new(MockLlmClient::with_scenario(
                MockScenario::SimpleTextReply,
            )))
        }
    }

    let mut registry = ProviderRegistry::new();
    let seen_model = Arc::new(std::sync::Mutex::new(None));
    let create_count = Arc::clone(&create_count);
    registry.register(Box::new(CountingProvider {
        id: "fake",
        name: "Fake Provider",
        seen_model: Arc::clone(&seen_model),
        create_count: Arc::clone(&create_count),
    }));
    let registry = Arc::new(registry);

    let client = RouterClient::new(config_with_known_models(), Some(registry), None);

    // First call: a fresh user prompt - should classify into SIMPLE and
    // delegate to the simple-tier model.
    let result = client.chat(request_with_prompt("hi")).await;
    assert!(result.is_ok(), "first call should succeed");
    let _ = collect_events(result.unwrap()).await;
    assert_eq!(
        seen_model.lock().unwrap().as_deref(),
        Some("qwen2.5:1.5b"),
        "first call should select the simple-tier model"
    );

    // Second call: a continuation - last user message is tool results.
    // The router should reuse the cached simple-tier model WITHOUT
    // re-classifying. We verify this by checking the downstream model is
    // still the simple-tier one.
    let tool_result_msg = ChatMessage {
        role: "user".to_string(),
        content: ChatContent::Parts(vec![codemason_llm::llm::ContentPart::ToolResult {
            tool_use_id: "tool-1".to_string(),
            content: "result of the tool".into(),
            is_error: false,
        }]),
    };
    let mut messages = vec![ChatMessage {
        role: "user".to_string(),
        content: ChatContent::Text("hi".to_string()),
    }];
    messages.push(ChatMessage {
        role: "assistant".to_string(),
        content: ChatContent::Text("let me check".to_string()),
    });
    messages.push(tool_result_msg);

    let continuation_request = ChatRequest {
        model: "router".to_string(),
        messages: Arc::new(messages),
        tools: Arc::new(vec![]),
        temperature: None,
        top_p: None,
        max_tokens: None,
        system: None,
        options: HashMap::new(),
        session_id: None,
        request_id: None,
        stream_timeout_secs: None,
        thinking: None,
    };

    let result = client.chat(continuation_request).await;
    assert!(result.is_ok(), "continuation call should succeed");
    let _ = collect_events(result.unwrap()).await;
    assert_eq!(
        seen_model.lock().unwrap().as_deref(),
        Some("qwen2.5:1.5b"),
        "continuation should reuse the cached simple-tier model"
    );

    // If the router re-classified the tool-result "prompt", the classifier
    // would likely pick a different tier (tool output is not a simple "hi").
    // The fact that we still get qwen2.5:1.5b proves the cached decision was
    // reused.
}

/// Regression test: a text-only follow-up in a conversation that previously
/// contained an image should not force the router to keep using a vision model.
///
/// The router's `extract_attachments` used to scan the entire message history,
/// so once an image appeared in the conversation every subsequent request was
/// treated as `requires_vision`, even when the current user prompt had no
/// attachment. The non-vision model is listed first in the MEDIUM tier and
/// should be selected for a plain-text prompt.
#[tokio::test]
async fn test_router_text_followup_after_image_uses_non_vision_model() {
    let mut config = RouterConfig::default();
    config.tiers.insert(
        Tier::Medium.to_string(),
        TierConfig {
            models: vec![
                TierEntry {
                    provider_id: "fake".to_string(),
                    model: "glm-5.2".to_string(),
                },
                TierEntry {
                    provider_id: "fake".to_string(),
                    model: "glm-5.2-vision".to_string(),
                },
            ],
            timeout_ms: None,
        },
    );

    let (registry, seen_model) = registry_with_fake_models(vec![
        model_info("glm-5.2", false),
        model_info("glm-5.2-vision", true),
    ]);
    let client = RouterClient::new(config, Some(registry), None);

    // First turn: image prompt selects the vision model.
    let image_request = ChatRequest {
        model: "router".to_string(),
        messages: Arc::new(vec![ChatMessage {
            role: "user".to_string(),
            content: ChatContent::Parts(vec![
                ContentPart::ImageUrl {
                    url: "data:image/png;base64,iVBORw0KGgo=".to_string(),
                },
                ContentPart::Text {
                    text: "What is in this image?".to_string(),
                },
            ]),
        }]),
        tools: Arc::new(vec![]),
        temperature: None,
        top_p: None,
        max_tokens: None,
        system: None,
        options: HashMap::new(),
        session_id: None,
        request_id: None,
        stream_timeout_secs: None,
        thinking: None,
    };
    let result = client.chat(image_request).await;
    assert!(
        result.is_ok(),
        "image chat should delegate, got: {:?}",
        result.err()
    );
    let _ = collect_events(result.unwrap()).await;
    assert_eq!(
        seen_model.lock().unwrap().as_deref(),
        Some("glm-5.2-vision"),
        "image prompt should select the vision-capable model"
    );

    // Second turn: text-only follow-up in the same conversation history.
    let text_request = ChatRequest {
        model: "router".to_string(),
        messages: Arc::new(vec![
            ChatMessage {
                role: "user".to_string(),
                content: ChatContent::Parts(vec![
                    ContentPart::ImageUrl {
                        url: "data:image/png;base64,iVBORw0KGgo=".to_string(),
                    },
                    ContentPart::Text {
                        text: "What is in this image?".to_string(),
                    },
                ]),
            },
            ChatMessage {
                role: "assistant".to_string(),
                content: ChatContent::Text("It shows a cat.".to_string()),
            },
            ChatMessage {
                role: "user".to_string(),
                content: ChatContent::Text("Summarise Rust ownership.".to_string()),
            },
        ]),
        tools: Arc::new(vec![]),
        temperature: None,
        top_p: None,
        max_tokens: None,
        system: None,
        options: HashMap::new(),
        session_id: None,
        request_id: None,
        stream_timeout_secs: None,
        thinking: None,
    };
    let result = client.chat(text_request).await;
    assert!(
        result.is_ok(),
        "text follow-up chat should delegate, got: {:?}",
        result.err()
    );
    let _ = collect_events(result.unwrap()).await;
    assert_eq!(
        seen_model.lock().unwrap().as_deref(),
        Some("glm-5.2"),
        "text-only follow-up should revert to the non-vision model listed first in the tier"
    );
}

/// A fake provider with an empty static catalog and a dynamic `discover_models`
/// implementation. Used to test the router's vision fallback path for providers
/// such as Ollama Cloud whose capabilities are only known after async discovery.
struct DynamicFakeProvider {
    seen_model: std::sync::Arc<std::sync::Mutex<Option<String>>>,
    models: Vec<ModelInfo>,
}

#[async_trait::async_trait]
impl Provider for DynamicFakeProvider {
    fn id(&self) -> &'static str {
        "dynamic_fake"
    }

    fn name(&self) -> &'static str {
        "Dynamic Fake"
    }

    fn default_models(&self) -> Vec<ModelInfo> {
        Vec::new()
    }

    fn as_any_static(&self) -> &dyn std::any::Any {
        self
    }

    async fn discover_models(&self) -> Result<Vec<ModelInfo>> {
        Ok(self.models.clone())
    }

    async fn create_client(
        &self,
        _api_key: &str,
        _base_url: Option<&str>,
        options: &HashMap<String, Value>,
    ) -> Result<Box<dyn LlmClient>> {
        if let Some(Value::String(model)) = options.get("model_id") {
            *self.seen_model.lock().unwrap() = Some(model.clone());
        }
        Ok(Box::new(MockLlmClient::with_scenario(
            MockScenario::SimpleTextReply,
        )))
    }
}

fn image_request_with_prompt(text: &str) -> ChatRequest {
    ChatRequest {
        model: "router".to_string(),
        messages: Arc::new(vec![ChatMessage {
            role: "user".to_string(),
            content: ChatContent::Parts(vec![
                ContentPart::ImageUrl {
                    url: "data:image/png;base64,iVBORw0KGgo=".to_string(),
                },
                ContentPart::Text {
                    text: text.to_string(),
                },
            ]),
        }]),
        tools: Arc::new(vec![]),
        temperature: None,
        top_p: None,
        max_tokens: None,
        system: None,
        options: HashMap::new(),
        session_id: None,
        request_id: None,
        stream_timeout_secs: None,
        thinking: None,
    }
}

/// Regression: when a vision prompt classifies into a tier that has no
/// vision-capable models, the router must fall back to another tier whose
/// model is provided by a dynamic-discovery provider. Before this fix the
/// router only warmed the resolved tier, so the fallback tier's model could
/// not be resolved and the request failed with "no suitable model is
/// configured".
#[tokio::test]
async fn test_router_vision_fallback_warms_all_tiers_for_dynamic_providers() {
    let mut config = RouterConfig {
        enabled: true,
        ..RouterConfig::default()
    };
    // Force the prompt into MEDIUM so the router has to fall back to SIMPLE.
    config.boundaries.simple_medium = 0.99;
    config.tiers.insert(
        Tier::Simple.to_string(),
        TierConfig {
            models: vec![TierEntry {
                provider_id: "dynamic_fake".to_string(),
                model: "kimi-k2.7-code".to_string(),
            }],
            timeout_ms: None,
        },
    );
    // MEDIUM is intentionally empty - this is where classification lands.
    config.tiers.insert(
        Tier::Medium.to_string(),
        TierConfig {
            models: vec![],
            timeout_ms: None,
        },
    );

    let mut registry = ProviderRegistry::new();
    let seen_model = Arc::new(std::sync::Mutex::new(None));
    registry.register(Box::new(DynamicFakeProvider {
        seen_model: Arc::clone(&seen_model),
        models: vec![model_info("kimi-k2.7-code", true)],
    }));
    let registry = Arc::new(registry);

    let client = RouterClient::new(config, Some(registry), None);
    let result = client
        .chat(image_request_with_prompt("describe this"))
        .await;
    assert!(
        result.is_ok(),
        "router should fall back to the SIMPLE tier's discovered vision model, got: {:?}",
        result.as_ref().err()
    );
    let _ = collect_events(result.unwrap()).await;
    assert_eq!(
        seen_model.lock().unwrap().as_deref(),
        Some("kimi-k2.7-code"),
        "fallback should select the dynamic provider's vision model"
    );
}

/// The fallback search tries every higher tier before any lower one. A MEDIUM
/// prompt with MEDIUM and COMPLEX empty must reach REASONING, not SIMPLE.
#[tokio::test]
async fn test_router_fallback_prefers_higher_tiers_over_lower() {
    let mut config = config_with_known_models();
    for tier in [Tier::Medium, Tier::Complex] {
        config.tiers.insert(
            tier.to_string(),
            TierConfig {
                models: vec![],
                timeout_ms: None,
            },
        );
    }
    // Any composite score lands in MEDIUM.
    config.boundaries.simple_medium = 0.0;
    config.boundaries.medium_complex = 2.0;
    config.boundaries.complex_reasoning = 3.0;
    let (registry, seen_model) = registry_with_fake_provider();
    let client = RouterClient::new(config, Some(registry), None);
    let stream = client
        .chat(request_with_prompt("hi"))
        .await
        .expect("router should fall back to another tier");
    collect_events(stream).await;
    assert_eq!(
        seen_model.lock().unwrap().as_deref(),
        Some("claude-opus-4-20250514"),
        "router should fall back to the higher REASONING tier before SIMPLE"
    );
}

/// Classify one request and return the dimension names the router reported.
async fn reported_dimensions(messages: Vec<ChatMessage>) -> Vec<String> {
    let bus = Arc::new(codemason_types::event::EventBus::new(8));
    let mut rx = bus.subscribe();
    let (registry, _seen_model) = registry_with_fake_provider();
    let client = RouterClient::new(config_with_known_models(), Some(registry), None)
        .with_event_bus(Some(Arc::clone(&bus)));
    let mut request = request_with_prompt("unused");
    request.messages = Arc::new(messages);
    request.session_id = Some("s1".to_string());
    let stream = client.chat(request).await.expect("router chat");
    collect_events(stream).await;
    loop {
        match rx.try_recv().expect("classification event") {
            codemason_types::event::Event::RouterClassification { dimensions, .. } => {
                return dimensions.into_iter().map(|(name, _)| name).collect();
            }
            _ => continue,
        }
    }
}

/// The current prompt is not "history": a fresh conversation must not light
/// up the context-dependency dimension, while one with prior turns does.
#[tokio::test]
async fn test_router_history_excludes_current_prompt() {
    let user = |text: &str| ChatMessage {
        role: "user".to_string(),
        content: ChatContent::Text(text.to_string()),
    };
    let fresh = reported_dimensions(vec![user("hi")]).await;
    assert!(
        !fresh.iter().any(|d| d == "context_dependency"),
        "a fresh prompt has no history, got dimensions {fresh:?}"
    );

    let assistant = ChatMessage {
        role: "assistant".to_string(),
        content: ChatContent::Text("hello".to_string()),
    };
    let followup = reported_dimensions(vec![user("hey"), assistant, user("hi")]).await;
    assert!(
        followup.iter().any(|d| d == "context_dependency"),
        "prior turns are history, got dimensions {followup:?}"
    );
}

/// A stored key the test can rotate between calls.
struct RotatingAuth(std::sync::Mutex<String>);

impl codemason_types::provider_auth::ProviderAuthSource for RotatingAuth {
    fn get_provider_auth(&self, _provider_id: &str) -> Result<Option<String>> {
        Ok(Some(self.0.lock().unwrap().clone()))
    }
}

/// Records the API key each downstream client was created with.
struct KeyRecordingProvider(Arc<std::sync::Mutex<Vec<String>>>);

#[async_trait::async_trait]
impl Provider for KeyRecordingProvider {
    fn id(&self) -> &'static str {
        "fake"
    }
    fn name(&self) -> &'static str {
        "Fake Provider"
    }
    fn default_models(&self) -> Vec<ModelInfo> {
        vec![]
    }
    fn as_any_static(&self) -> &dyn std::any::Any {
        self
    }
    async fn create_client(
        &self,
        api_key: &str,
        _base_url: Option<&str>,
        _options: &HashMap<String, Value>,
    ) -> Result<Box<dyn LlmClient>> {
        self.0.lock().unwrap().push(api_key.to_string());
        Ok(Box::new(MockLlmClient::with_scenario(
            MockScenario::SimpleTextReply,
        )))
    }
}

/// A rotated stored key must reach the downstream client: the warm-client
/// cache is reused only while the resolved key is unchanged.
#[tokio::test]
async fn test_router_rebuilds_downstream_client_after_key_rotation() {
    let keys = Arc::new(std::sync::Mutex::new(Vec::new()));
    let mut registry = ProviderRegistry::new();
    registry.register(Box::new(KeyRecordingProvider(Arc::clone(&keys))));
    let auth = Arc::new(RotatingAuth(std::sync::Mutex::new("old-key".to_string())));
    let client = RouterClient::new(
        config_with_known_models(),
        Some(Arc::new(registry)),
        Some(Arc::clone(&auth)
            as Arc<
                dyn codemason_types::provider_auth::ProviderAuthSource,
            >),
    );

    for _ in 0..2 {
        let stream = client.chat(request_with_prompt("hi")).await.expect("chat");
        collect_events(stream).await;
    }
    *auth.0.lock().unwrap() = "new-key".to_string();
    let stream = client.chat(request_with_prompt("hi")).await.expect("chat");
    collect_events(stream).await;

    assert_eq!(
        *keys.lock().unwrap(),
        vec!["old-key".to_string(), "new-key".to_string()],
        "the client is reused for an unchanged key and rebuilt after rotation"
    );
}

/// Bedrock resolves AWS credentials inside `create_client` and ignores the
/// API key and base URL, so a router cache keyed on those two kept reusing a
/// downstream client signed with a rotated AWS secret. A changed secret must
/// make the router build a fresh downstream client.
// The env lock is held across both awaited calls on purpose: the credentials
// each call resolves must not change under it.
#[allow(clippy::await_holding_lock)]
#[tokio::test]
async fn test_router_rotated_aws_secret_rebuilds_bedrock_downstream_client() {
    use std::sync::atomic::{AtomicUsize, Ordering};

    struct CountingBedrock {
        create_count: Arc<AtomicUsize>,
    }

    #[async_trait::async_trait]
    impl Provider for CountingBedrock {
        fn id(&self) -> &'static str {
            "bedrock"
        }
        fn name(&self) -> &'static str {
            "Counting Bedrock"
        }
        fn default_models(&self) -> Vec<ModelInfo> {
            vec![]
        }
        fn as_any_static(&self) -> &dyn std::any::Any {
            self
        }
        async fn create_client(
            &self,
            _api_key: &str,
            _base_url: Option<&str>,
            _options: &HashMap<String, Value>,
        ) -> Result<Box<dyn LlmClient>> {
            self.create_count.fetch_add(1, Ordering::SeqCst);
            Ok(Box::new(MockLlmClient::with_scenario(
                MockScenario::SimpleTextReply,
            )))
        }
    }

    let _env = crate::global_env_lock();
    const VARS: &[&str] = &[
        "AWS_ACCESS_KEY_ID",
        "AWS_SECRET_ACCESS_KEY",
        "AWS_SESSION_TOKEN",
        "AWS_REGION",
        "AWS_BEDROCK_REGION",
        "AWS_PROFILE",
        "AWS_SHARED_CREDENTIALS_FILE",
    ];
    let saved: Vec<(&str, Option<String>)> =
        VARS.iter().map(|v| (*v, std::env::var(v).ok())).collect();
    for var in VARS {
        // SAFETY: the binary-wide env lock is held for the whole test.
        unsafe { std::env::remove_var(var) };
    }

    let create_count = Arc::new(AtomicUsize::new(0));
    let mut registry = ProviderRegistry::new();
    registry.register(Box::new(CountingBedrock {
        create_count: Arc::clone(&create_count),
    }));
    let mut config = RouterConfig::default();
    for tier in [Tier::Simple, Tier::Medium, Tier::Complex, Tier::Reasoning] {
        config.tiers.insert(
            tier.to_string(),
            TierConfig {
                models: vec![TierEntry {
                    provider_id: "bedrock".to_string(),
                    model: "nova-lite".to_string(),
                }],
                timeout_ms: None,
            },
        );
    }
    let client = RouterClient::new(config, Some(Arc::new(registry)), None);

    for secret in ["first-secret", "second-secret"] {
        // SAFETY: the binary-wide env lock is held for the whole test.
        unsafe {
            std::env::set_var("AWS_ACCESS_KEY_ID", "AKIDEXAMPLE");
            std::env::set_var("AWS_SECRET_ACCESS_KEY", secret);
        }
        let stream = client
            .chat(request_with_prompt("hi"))
            .await
            .expect("router call succeeds");
        collect_events(stream).await;
    }
    for (var, value) in saved {
        // SAFETY: the binary-wide env lock is still held.
        match value {
            Some(v) => unsafe { std::env::set_var(var, v) },
            None => unsafe { std::env::remove_var(var) },
        }
    }

    assert_eq!(
        create_count.load(Ordering::SeqCst),
        2,
        "a rotated AWS secret must rebuild the Bedrock downstream client"
    );
}

// -- Continuation cache, event redaction and RouterConfig knobs -------------

/// A user-role message carrying only a tool result, as the agent loop sends
/// after every tool execution.
fn tool_results_message() -> ChatMessage {
    ChatMessage {
        role: "user".to_string(),
        content: ChatContent::Parts(vec![ContentPart::ToolResult {
            tool_use_id: "call-1".to_string(),
            content: "tool output".into(),
            is_error: false,
        }]),
    }
}

fn text_message(role: &str, text: &str) -> ChatMessage {
    ChatMessage {
        role: role.to_string(),
        content: ChatContent::Text(text.to_string()),
    }
}

/// A continuation whose decision cache is empty (client evicted or rebuilt
/// mid-turn) must classify the real user prompt, not the empty tool-results
/// message - which would route to SIMPLE and cache that for every later step.
#[tokio::test]
async fn test_router_continuation_with_empty_cache_keeps_classified_tier() {
    let (registry, seen_model) = registry_with_fake_provider();
    let client = RouterClient::new(config_with_known_models(), Some(registry), None);
    for step in 0..2 {
        let mut req = request_with_prompt("unused");
        req.messages = Arc::new(vec![
            text_message("user", "/reasoning prove the lemma"),
            tool_results_message(),
        ]);
        let stream = client
            .chat(req)
            .await
            .unwrap_or_else(|e| panic!("router chat step {step} failed: {e}"));
        collect_events(stream).await;
        assert_eq!(
            seen_model.lock().unwrap().as_deref(),
            Some("claude-opus-4-20250514"),
            "step {step}: a continuation with an empty cache must keep the real prompt's tier"
        );
    }
}

/// A continuation with no user text anywhere falls back to the MEDIUM tier and
/// is not cached, so the next real prompt is still classified.
#[tokio::test]
async fn test_router_continuation_without_user_text_uses_medium_and_does_not_cache() {
    let (registry, seen_model) = registry_with_fake_provider();
    let client = RouterClient::new(config_with_known_models(), Some(registry), None);
    let mut req = request_with_prompt("unused");
    req.messages = Arc::new(vec![tool_results_message()]);
    let stream = client.chat(req).await.expect("router chat");
    collect_events(stream).await;
    assert_eq!(
        seen_model.lock().unwrap().as_deref(),
        Some("gpt-4.1-mini"),
        "a continuation with no user text routes to the MEDIUM tier"
    );

    let stream = client
        .chat(request_with_prompt("/reasoning prove the lemma"))
        .await
        .expect("router chat");
    collect_events(stream).await;
    assert_eq!(
        seen_model.lock().unwrap().as_deref(),
        Some("claude-opus-4-20250514"),
        "the uncached MEDIUM fallback must not decide the next real prompt"
    );
}

/// The published classification event must not carry the raw prompt: it can
/// hold secrets and reaches the log panel and SSE stream.
#[tokio::test]
async fn test_router_classification_event_does_not_carry_the_prompt() {
    let bus = Arc::new(codemason_types::event::EventBus::new(8));
    let mut rx = bus.subscribe();
    let (registry, _seen_model) = registry_with_fake_provider();
    let client = RouterClient::new(config_with_known_models(), Some(registry), None)
        .with_event_bus(Some(Arc::clone(&bus)));
    let secret = "sk-ant-api03-TOPSECRET";
    let mut req = request_with_prompt(&format!("my key is {secret} please explain"));
    req.session_id = Some("s1".to_string());
    let stream = client.chat(req).await.expect("router chat");
    collect_events(stream).await;
    let published = rx.try_recv().expect("classification event");
    let codemason_types::event::Event::RouterClassification { prompt, .. } = published else {
        panic!("expected RouterClassification event");
    };
    assert!(
        !prompt.contains(secret),
        "event leaked prompt text: {prompt}"
    );
    assert!(
        !prompt.contains("please explain"),
        "event carried prompt text: {prompt}"
    );
    assert!(
        prompt.contains("chars"),
        "event should name only the prompt length, got {prompt}"
    );
}

/// `enabled: false` passes the request through to the MEDIUM tier without
/// classifying it or publishing a classification event (FR-026).
#[tokio::test]
async fn test_router_disabled_passes_through_to_medium_without_classification() {
    let mut config = config_with_known_models();
    config.enabled = false;
    let bus = Arc::new(codemason_types::event::EventBus::new(8));
    let mut rx = bus.subscribe();
    let (registry, seen_model) = registry_with_fake_provider();
    let client =
        RouterClient::new(config, Some(registry), None).with_event_bus(Some(Arc::clone(&bus)));
    // The modifier would route to REASONING if the router classified.
    let mut req = request_with_prompt("/reasoning prove the lemma");
    req.session_id = Some("s1".to_string());
    let stream = client.chat(req).await.expect("router chat");
    collect_events(stream).await;
    assert_eq!(
        seen_model.lock().unwrap().as_deref(),
        Some("gpt-4.1-mini"),
        "a disabled router passes through to the MEDIUM tier"
    );
    assert!(
        rx.try_recv().is_err(),
        "a disabled router must not publish a classification event"
    );
}

/// `context_messages` bounds the history handed to the classifier.
#[tokio::test]
async fn test_router_context_messages_limits_classification_history() {
    let bus = Arc::new(codemason_types::event::EventBus::new(8));
    let mut rx = bus.subscribe();
    let mut config = config_with_known_models();
    config.context_messages = 0;
    let (registry, _seen_model) = registry_with_fake_provider();
    let client =
        RouterClient::new(config, Some(registry), None).with_event_bus(Some(Arc::clone(&bus)));
    let mut req = request_with_prompt("unused");
    req.messages = Arc::new(vec![
        text_message("user", "hey"),
        text_message("assistant", "hello"),
        text_message("user", "hi"),
    ]);
    req.session_id = Some("s1".to_string());
    let stream = client.chat(req).await.expect("router chat");
    collect_events(stream).await;
    let published = rx.try_recv().expect("classification event");
    let codemason_types::event::Event::RouterClassification { dimensions, .. } = published else {
        panic!("expected RouterClassification event");
    };
    assert!(
        !dimensions
            .iter()
            .any(|(name, _)| name == "context_dependency"),
        "context_messages = 0 must pass no history, got dimensions {dimensions:?}"
    );
}

/// A slow downstream call is bounded by the selected tier's `timeout_ms`, or
/// by `default_timeout_ms` when the tier sets none.
#[tokio::test]
async fn test_router_timeout_bounds_downstream_chat() {
    use std::pin::Pin;

    struct SlowClient;

    #[async_trait::async_trait]
    impl LlmClient for SlowClient {
        async fn chat(
            &self,
            _request: ChatRequest,
        ) -> Result<Pin<Box<dyn futures::Stream<Item = StreamEvent> + Send>>> {
            tokio::time::sleep(std::time::Duration::from_millis(2_000)).await;
            Ok(Box::pin(futures::stream::empty()))
        }
    }

    struct SlowProvider;

    #[async_trait::async_trait]
    impl Provider for SlowProvider {
        fn id(&self) -> &'static str {
            "slow"
        }
        fn name(&self) -> &'static str {
            "Slow Provider"
        }
        fn default_models(&self) -> Vec<ModelInfo> {
            Vec::new()
        }
        fn as_any_static(&self) -> &dyn std::any::Any {
            self
        }
        async fn create_client(
            &self,
            _api_key: &str,
            _base_url: Option<&str>,
            _options: &HashMap<String, Value>,
        ) -> Result<Box<dyn LlmClient>> {
            Ok(Box::new(SlowClient))
        }
    }

    let mut registry = ProviderRegistry::new();
    registry.register(Box::new(SlowProvider));
    let slow_simple_tier = || TierConfig {
        models: vec![TierEntry {
            provider_id: "slow".to_string(),
            model: "slow-model".to_string(),
        }],
        timeout_ms: None,
    };

    // Tier timeout: 50 ms on the SIMPLE tier, which "hi" classifies into.
    let mut config = config_with_known_models();
    let mut simple = slow_simple_tier();
    simple.timeout_ms = Some(50);
    config.tiers.insert(Tier::Simple.to_string(), simple);
    let client = RouterClient::new(config, Some(Arc::new(registry)), None);
    let started = std::time::Instant::now();
    let err = match client.chat(request_with_prompt("hi")).await {
        Ok(_) => panic!("a downstream chat slower than the tier timeout must fail"),
        Err(e) => {
            assert!(codemason_llm::providers::http_client::is_answer_timeout(&e));
            e.to_string()
        }
    };
    assert!(
        err.contains("timed out"),
        "expected a timeout error, got: {err}"
    );
    assert!(
        started.elapsed() < std::time::Duration::from_millis(1_000),
        "the tier timeout must fire before the slow call returns"
    );

    // Router-wide default_timeout_ms when the tier sets no timeout.
    let mut registry = ProviderRegistry::new();
    registry.register(Box::new(SlowProvider));
    let mut config = config_with_known_models();
    config.default_timeout_ms = 50;
    config
        .tiers
        .insert(Tier::Simple.to_string(), slow_simple_tier());
    let client = RouterClient::new(config, Some(Arc::new(registry)), None);
    let started = std::time::Instant::now();
    let err = match client.chat(request_with_prompt("hi")).await {
        Ok(_) => panic!("a downstream chat slower than default_timeout_ms must fail"),
        Err(e) => {
            assert!(codemason_llm::providers::http_client::is_answer_timeout(&e));
            e.to_string()
        }
    };
    assert!(
        err.contains("timed out"),
        "expected a timeout error, got: {err}"
    );
    assert!(
        started.elapsed() < std::time::Duration::from_millis(1_000),
        "default_timeout_ms must fire before the slow call returns"
    );
}

/// The router names the model that answers once, before everything that model
/// sends, and changes nothing else.
#[tokio::test]
async fn test_router_stream_starts_with_the_model_that_answers() {
    let (registry, _seen_model) = registry_with_fake_provider();
    let client = RouterClient::new(config_with_known_models(), Some(registry), None);
    let stream = client.chat(request_with_prompt("hi")).await.expect("chat");
    let events = collect_events(stream).await;

    let StreamEvent::ServedBy {
        provider_id,
        model_id,
    } = &events[0]
    else {
        panic!("the first event names the model: {events:?}");
    };
    assert_eq!(
        (provider_id.as_str(), model_id.as_str()),
        ("fake", "qwen2.5:1.5b")
    );

    let direct = MockLlmClient::with_scenario(MockScenario::SimpleTextReply);
    let direct = direct.chat(request_with_prompt("hi")).await.expect("chat");
    let direct = collect_events(direct).await;
    assert_eq!(format!("{:?}", &events[1..]), format!("{direct:?}"));
}

/// The events a test sends to a [`ChannelProvider`], which answers one request.
type EventReceiver = futures::channel::mpsc::UnboundedReceiver<StreamEvent>;

/// A provider whose reply is what the test sends, when it sends it.
struct ChannelProvider(Arc<std::sync::Mutex<Option<EventReceiver>>>);

#[async_trait::async_trait]
impl Provider for ChannelProvider {
    fn id(&self) -> &'static str {
        "fake"
    }

    fn name(&self) -> &'static str {
        "Channel Provider"
    }

    fn default_models(&self) -> Vec<ModelInfo> {
        Vec::new()
    }

    fn as_any_static(&self) -> &dyn std::any::Any {
        self
    }

    async fn create_client(
        &self,
        _api_key: &str,
        _base_url: Option<&str>,
        _options: &HashMap<String, Value>,
    ) -> Result<Box<dyn LlmClient>> {
        Ok(Box::new(Self(Arc::clone(&self.0))))
    }
}

#[async_trait::async_trait]
impl LlmClient for ChannelProvider {
    async fn chat(
        &self,
        _request: ChatRequest,
    ) -> Result<std::pin::Pin<Box<dyn futures::Stream<Item = StreamEvent> + Send>>> {
        let events = self.0.lock().unwrap().take().expect("one request");
        Ok(Box::pin(events))
    }
}

/// While the model that was chosen is silent, so is the router: the agent loop
/// has a timeout for the first event, and an early one would satisfy it.
#[tokio::test]
async fn test_router_stream_is_silent_until_the_model_answers() {
    use futures::{FutureExt, StreamExt};

    let (sender, receiver) = futures::channel::mpsc::unbounded();
    let mut registry = ProviderRegistry::new();
    let receiver = Arc::new(std::sync::Mutex::new(Some(receiver)));
    registry.register(Box::new(ChannelProvider(receiver)));
    let client = RouterClient::new(config_with_known_models(), Some(Arc::new(registry)), None);
    let mut stream = client.chat(request_with_prompt("hi")).await.expect("chat");

    let early = stream.next().now_or_never();
    assert!(early.is_none(), "sent before the model answered: {early:?}");

    sender
        .unbounded_send(StreamEvent::ReasoningStart)
        .expect("send");
    let first = stream.next().now_or_never().flatten();
    assert!(
        matches!(first, Some(StreamEvent::ServedBy { .. })),
        "{first:?}"
    );
    let second = stream.next().now_or_never().flatten();
    assert!(
        matches!(second, Some(StreamEvent::ReasoningStart)),
        "{second:?}"
    );
}

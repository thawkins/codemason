//! The router and the pictures of tool results.

use std::collections::HashMap;
use std::pin::Pin;
use std::sync::{Arc, Mutex};

use anyhow::Result;
use codemason_llm::llm::{
    ChatContent, ChatMessage, ChatRequest, ContentPart, LlmClient, StreamEvent,
};
use codemason_llm::provider::{ModelInfo, Provider, ProviderRegistry};
use codemason_llm::providers::router_client::RouterClient;
use codemason_llm::providers::router_config::{RouterConfig, Tier, TierConfig, TierEntry};
use serde_json::Value;

/// The requests that the models behind the router got.
type Requests = Arc<Mutex<Vec<ChatRequest>>>;

struct Recorder {
    requests: Requests,
    models: Vec<ModelInfo>,
}

struct RecordingClient(Requests);

#[async_trait::async_trait]
impl LlmClient for RecordingClient {
    async fn chat(
        &self,
        request: ChatRequest,
    ) -> Result<Pin<Box<dyn futures::Stream<Item = StreamEvent> + Send>>> {
        self.0.lock().unwrap().push(request);
        Ok(Box::pin(futures::stream::empty()))
    }
}

#[async_trait::async_trait]
impl Provider for Recorder {
    fn id(&self) -> &'static str {
        "ollama"
    }

    fn name(&self) -> &'static str {
        "Fake"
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
        _options: &HashMap<String, Value>,
    ) -> Result<Box<dyn LlmClient>> {
        Ok(Box::new(RecordingClient(Arc::clone(&self.requests))))
    }
}

/// A router with the model `simple` for simple prompts and `deep` for those that
/// need reasoning. The arguments say which of them sees pictures.
fn router(simple_sees: bool, deep_sees: bool) -> (RouterClient, Requests) {
    let model = |id: &str, vision: bool| -> ModelInfo {
        ModelInfo {
            id: id.to_string(),
            provider_id: "ollama".to_string(),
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
    };
    let requests = Requests::default();
    let mut registry = ProviderRegistry::new();
    registry.register(Box::new(Recorder {
        requests: Arc::clone(&requests),
        models: vec![model("simple", simple_sees), model("deep", deep_sees)],
    }));
    let mut config = RouterConfig {
        enabled: true,
        ..RouterConfig::default()
    };
    for (tier, model) in [
        (Tier::Simple, "simple"),
        (Tier::Medium, "simple"),
        (Tier::Complex, "deep"),
        (Tier::Reasoning, "deep"),
    ] {
        let models = vec![TierEntry {
            provider_id: "ollama".to_string(),
            model: model.to_string(),
        }];
        let timeout_ms = None;
        config
            .tiers
            .insert(tier.to_string(), TierConfig { models, timeout_ms });
    }
    let client = RouterClient::new(config, Some(Arc::new(registry)), None);
    (client, requests)
}

fn text(role: &str, text: &str) -> ChatMessage {
    ChatMessage {
        role: role.to_string(),
        content: ChatContent::Text(text.to_string()),
    }
}

/// What the loop sends after a tool call, with a picture or without one.
fn result(picture: bool) -> ChatMessage {
    let mut parts = vec![ContentPart::ToolResult {
        tool_use_id: "call-1".to_string(),
        content: "tool output".into(),
        is_error: false,
    }];
    if picture {
        parts.push(ContentPart::Text {
            text: "a picture".to_string(),
        });
        parts.push(ContentPart::ImageUrl {
            url: "data:image/png;base64,PIXELS".to_string(),
        });
    }
    ChatMessage {
        role: "user".to_string(),
        content: ChatContent::Parts(parts),
    }
}

/// Sends `messages`. Returns the model that got them, and what it got.
async fn send(
    (client, requests): &(RouterClient, Requests),
    messages: Vec<ChatMessage>,
) -> (String, String) {
    let request = ChatRequest {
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
    drop(client.chat(request).await.unwrap());
    let request = requests.lock().unwrap().pop().unwrap();
    let got = format!("{:?}", request.messages);
    (request.model, got)
}

#[tokio::test]
async fn results_with_a_picture_are_no_new_prompt() {
    let router = router(true, true);
    let prompt = text("user", "/reasoning prove the lemma");
    let (model, _) = send(&router, vec![prompt.clone()]).await;
    assert_eq!(model, "deep");
    let (model, got) = send(&router, vec![prompt, result(true)]).await;
    assert_eq!(model, "deep");
    assert!(got.contains("PIXELS"));
}

#[tokio::test]
async fn a_continued_turn_with_a_picture_goes_to_a_model_with_vision() {
    let router = router(false, true);
    let prompt = text("user", "hello");
    let (model, _) = send(&router, vec![prompt.clone()]).await;
    assert_eq!(model, "simple");
    let (model, got) = send(&router, vec![prompt.clone(), result(true)]).await;
    assert_eq!(model, "deep");
    assert!(got.contains("PIXELS"));
    // The turn stays there: the picture is still part of it.
    let messages = vec![prompt, result(true), result(false)];
    let (model, got) = send(&router, messages).await;
    assert_eq!(model, "deep");
    assert!(got.contains("PIXELS"));
}

#[tokio::test]
async fn without_a_model_that_sees_the_turn_goes_on_with_text() {
    let router = router(false, false);
    let prompt = text("user", "hello");
    send(&router, vec![prompt.clone()]).await;
    let (model, got) = send(&router, vec![prompt, result(true)]).await;
    assert_eq!(model, "simple");
    assert!(got.contains("tool output"));
    assert!(!got.contains("PIXELS"), "{got}");
    assert!(got.contains("takes no pictures"), "{got}");
}

#[tokio::test]
async fn a_later_prompt_for_a_model_without_vision_has_no_old_picture() {
    let router = router(false, true);
    let messages = vec![text("user", "look"), result(true), text("user", "hello")];
    let (model, got) = send(&router, messages).await;
    assert_eq!(model, "simple");
    assert!(!got.contains("PIXELS"), "{got}");
}

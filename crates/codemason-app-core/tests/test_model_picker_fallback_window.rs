//! The model picker's selected-model fallback row carries the provider's
//! advertised maximum window when the provider's catalog knows the model.

mod support;

use std::collections::HashMap;

use codemason_agent::llm::LlmClient;
use codemason_agent::provider::{ModelInfo, Provider};
use codemason_config::{Capabilities, Cost};

/// An Ollama provider whose empty model cache forces the selected-model
/// fallback row, while its catalog still knows the model's advertised maximum.
struct CatalogOllama;

#[async_trait::async_trait]
impl Provider for CatalogOllama {
    fn id(&self) -> &'static str {
        "ollama"
    }

    fn name(&self) -> &'static str {
        "Catalog Ollama"
    }

    fn default_models(&self) -> Vec<ModelInfo> {
        vec![ModelInfo {
            id: "qwen3:32b".to_string(),
            provider_id: "ollama".to_string(),
            name: "Qwen3 32B".to_string(),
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
            context_window: 272_000,
            max_output: Some(8_192),
            request_multiplier: None,
            thinking_config: None,
            max_context_window: Some(872_000),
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
        anyhow::bail!("this test never chats")
    }
}

#[test]
fn fallback_picker_row_carries_the_advertised_max_context_window() {
    let mut app = support::make_app_with_provider(Box::new(CatalogOllama));
    app.session.selected_model = Some("ollama/qwen3:32b".to_string());
    app.session.selected_model_ctx_window = Some(272_000);

    let models = app.models_for_provider("ollama");
    assert_eq!(
        models.len(),
        1,
        "the selected-model fallback row is returned"
    );
    assert_eq!(
        models[0].max_context_window,
        Some(872_000),
        "the advertised maximum comes from the provider catalog"
    );
    assert_eq!(models[0].display_context_window(), 872_000);
}

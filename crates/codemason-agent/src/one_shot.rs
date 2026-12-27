//! One-shot LLM dispatch helper.
//!
//! Provides a lightweight, provider-agnostic way to send a single user prompt
//! to the active LLM without spinning up a full agent loop. Used by the
//! `/research cluster` concept-extraction flow (FR-005, NFR-001).

use std::collections::HashMap;
use std::sync::Arc;

use anyhow::{Result, bail};
use codemason_llm::ProviderRegistry;
use codemason_llm::llm::{ChatContent, ChatMessage, ChatRequest, StreamEvent};
use codemason_storage::Storage;
use futures::StreamExt;
use tracing::warn;
use uuid::Uuid;

use crate::agent::ModelRef;

/// Resolve an API key for `provider_id` from the environment and (optionally)
/// persistent storage.
///
/// This is a lightweight standalone version of the resolver used by
/// [`SessionProcessor`](crate::session::SessionProcessor); it covers the
/// standard environment-variable providers, the `openai_account` credential
/// document (stored first, then the Codex CLI sign-in, refreshed when expiring)
/// and falls back to the database.
async fn resolve_api_key(provider_id: &str, storage: Option<&Arc<Storage>>) -> Result<String> {
    if provider_id == "router" {
        return Ok(String::new());
    }
    if provider_id == "ollama" {
        return Ok(
            codemason_config::credential_env::read_credential_env("OLLAMA_API_KEY")
                .unwrap_or_default(),
        );
    }

    if provider_id == crate::provider::openai_account::OPENAI_ACCOUNT_PROVIDER_ID {
        let stored = match storage {
            Some(storage) => storage.get_provider_auth(provider_id)?,
            None => None,
        };
        let credential = crate::provider::openai_account::resolve_credential_for_request(
            stored.as_deref(),
            crate::provider::openai_account::now_unix_secs(),
        )
        .await?;
        let document = credential.to_json()?;
        // ANTIPAT 3.6: register the credential material for redaction.
        crate::sanitize::register_secret(&credential.access_token);
        crate::sanitize::register_secret(&credential.refresh_token);
        crate::sanitize::register_secret(&credential.id_token);
        crate::sanitize::register_secret(&document);
        return Ok(document);
    }

    if let Some(key) = crate::provider::env_key::provider_env_key(provider_id) {
        return Ok(key);
    }

    if let Some(storage) = storage {
        if let Ok(Some(key)) = storage.get_provider_auth(provider_id)
            && !key.is_empty()
        {
            return Ok(key);
        }
    }

    bail!(
        "No API key found for provider '{provider_id}'. Set the appropriate environment variable \
         or run `codemason auth {provider_id} <key>` to store one."
    )
}

/// Send a single user prompt to the model described by `model_ref` and return
/// the complete response text.
///
/// The call is bounded by a hard 5-minute wall-clock timeout to satisfy
/// NFR-001. Streaming responses are collected into a single string; only
/// [`StreamEvent::TextDelta`] contributes to the output, and provider errors
/// abort the call.
///
/// # Arguments
///
/// * `provider_registry` - registry of available providers.
/// * `storage` - optional storage used to look up stored API keys.
/// * `model_ref` - provider/model binding.
/// * `system` - optional system prompt.
/// * `prompt` - the user prompt (e.g. the output of [`codemason_research::build_concept_extraction_prompt`]).
/// * `max_tokens` - optional cap on the model's output tokens.
///
/// # Errors
///
/// Returns an error if the provider/model is unknown, no API key is found, the
/// client cannot be created, or the stream emits an error / times out.
pub async fn send_one_shot(
    provider_registry: Arc<ProviderRegistry>,
    storage: Option<Arc<Storage>>,
    model_ref: ModelRef,
    system: Option<String>,
    prompt: String,
    max_tokens: Option<u32>,
) -> Result<String> {
    let provider = provider_registry
        .get(&model_ref.provider_id)
        .ok_or_else(|| anyhow::anyhow!("Provider '{}' not found", model_ref.provider_id))?;

    let api_key = resolve_api_key(&model_ref.provider_id, storage.as_ref()).await?;
    let loaded_config = codemason_config::Config::load().ok();
    // Without a loadable config only the model is passed.
    let options = loaded_config
        .as_ref()
        .map(|cfg| cfg.provider_client_options(&model_ref.provider_id, &model_ref.model_id))
        .unwrap_or_else(|| {
            HashMap::from([(
                "model_id".to_string(),
                serde_json::Value::String(model_ref.model_id.clone()),
            )])
        });
    // NFR-003: the OpenAI account inference base URL is overridable through
    // the provider's `api.base_url` configuration.
    let base_url =
        if model_ref.provider_id == crate::provider::openai_account::OPENAI_ACCOUNT_PROVIDER_ID {
            loaded_config
                .as_ref()
                .and_then(|cfg| cfg.provider.get(&model_ref.provider_id))
                .and_then(|provider| provider.api.as_ref())
                .and_then(|api| api.base_url.clone())
                .filter(|url| !url.trim().is_empty())
        } else {
            None
        };
    let client = provider
        .create_client(&api_key, base_url.as_deref(), &options)
        .await
        .map_err(|e| anyhow::anyhow!("failed to create LLM client: {e}"))?;

    let request = ChatRequest {
        model: model_ref.model_id.clone(),
        messages: Arc::new(vec![ChatMessage {
            role: "user".to_string(),
            content: ChatContent::Text(prompt),
        }]),
        tools: Arc::new(Vec::new()),
        temperature: None,
        top_p: None,
        max_tokens,
        system: system.map(|s| Arc::from(s.into_boxed_str())),
        options: HashMap::new(),
        thinking: None,
        session_id: None,
        request_id: Some(Uuid::new_v4().to_string()),
        stream_timeout_secs: None,
    };

    let overall_timeout = std::time::Duration::from_mins(5);
    let response_fut = async {
        let mut stream = client.chat(request).await?;
        let mut chunks = Vec::new();
        while let Some(event) = stream.next().await {
            match event {
                StreamEvent::TextDelta { text } => chunks.push(text),
                StreamEvent::Error { message } => {
                    bail!("LLM stream error: {message}")
                }
                // For the summary of a research run, whose asks come through
                // here.
                StreamEvent::Usage {
                    input_tokens,
                    output_tokens,
                } => {
                    codemason_research::run_counters::record_llm_usage(input_tokens, output_tokens);
                }
                // Normal from a thinking model, thousands of times in a call.
                StreamEvent::ReasoningStart
                | StreamEvent::ReasoningDelta { .. }
                | StreamEvent::ReasoningEnd
                | StreamEvent::ReasoningSignature { .. } => {}
                StreamEvent::Finish { reason } => {
                    if reason.cut_off().is_some() {
                        warn!(reason = %reason, "the reply of a one-shot call was cut off");
                    }
                    break;
                }
                other => {
                    // Only the variant name is logged: `StreamEvent` carries
                    // model output (a tool-call argument fragment), and a
                    // `?event` dump would put it on the warn path.
                    let variant = match &other {
                        StreamEvent::TextDelta { .. } => "TextDelta",
                        StreamEvent::ToolCallStart { .. } => "ToolCallStart",
                        StreamEvent::ToolCallDelta { .. } => "ToolCallDelta",
                        StreamEvent::ToolCallEnd { .. } => "ToolCallEnd",
                        StreamEvent::Usage { .. } => "Usage",
                        StreamEvent::RateLimit { .. } => "RateLimit",
                        _ => "unexpected",
                    };
                    warn!(event = variant, "unexpected stream event in one-shot call");
                }
            }
        }
        Ok(chunks.join(""))
    };

    match tokio::time::timeout(overall_timeout, response_fut).await {
        Ok(result) => result,
        Err(_) => bail!("LLM one-shot request timed out after 300s"),
    }
}

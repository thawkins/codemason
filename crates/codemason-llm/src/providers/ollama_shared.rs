//! Helpers shared by the `ollama` and `ollama_cloud` providers (T-307).
//!
//! Both providers derive a model's context window from its parameter size when
//! the server does not return explicit metadata. That heuristic previously
//! lived as a byte-identical copy in each provider; it now has a single
//! definition here. The request for the details of one model (`/api/show`) is
//! shared as well.

use std::collections::HashMap;

use serde::Deserialize;
use serde_json::{Value, json};

/// Estimate a model's context window from its parameter-size string.
///
/// Ollama reports sizes like `"7B"` or `"0.5B"`. Early builds assumed a small
/// window for anything under 70B, which starved capable mid-size models and
/// caused the context panel to display nonsensical ">100% full" percentages.
/// This defaults to 128k for any model with at least 1B parameters and falls
/// back to 32k only for sub-1B models. An explicit `context_length`/`num_ctx`
/// returned by the server takes precedence over this heuristic at the call
/// site.
#[must_use]
pub fn estimate_context_window(parameter_size: &str) -> usize {
    let size = parameter_size
        .trim_end_matches('B')
        .trim_end_matches('b')
        .parse::<f64>()
        .unwrap_or_else(|_| {
            tracing::warn!(
                parameter_size,
                "failed to parse Ollama parameter size; defaulting context window to 128k"
            );
            7.0
        });

    if size >= 1.0 { 131_072 } else { 32_768 }
}

/// Fetches detailed model information via /api/show endpoint.
/// Returns context_length and vision capability if available.
/// The endpoint is public for listing model metadata, so the Authorization
/// header is omitted when no API key is available. A server that does not answer
/// within five seconds gives `None`.
pub(super) async fn show_model(
    base_url: &str,
    api_key: &str,
    model_name: &str,
) -> Option<OllamaShowResponse> {
    let url = format!("{}/api/show", base_url);
    let mut request = crate::provider::http_client::create_http_client()
        .post(&url)
        .json(&json!({ "model": model_name }))
        .timeout(std::time::Duration::from_secs(5));
    if !api_key.is_empty() {
        request = request.header(
            "Authorization",
            codemason_types::strutil::bearer_auth_header(&api_key),
        );
    }
    let response = match request.send().await {
        Ok(response) => response,
        Err(e) => {
            tracing::warn!(url = %url, model = %model_name, error = %e, "/api/show request failed");
            return None;
        }
    };

    if !response.status().is_success() {
        tracing::warn!(
            url = %url,
            model = %model_name,
            status = %response.status(),
            "/api/show returned non-success status"
        );
        return None;
    }

    match response.json().await {
        Ok(v) => Some(v),
        Err(e) => {
            tracing::warn!(url = %url, model = %model_name, error = %e, "/api/show response parse failed");
            None
        }
    }
}

/// Response from /api/show endpoint containing model details including context length.
#[derive(Debug, Deserialize)]
pub(super) struct OllamaShowResponse {
    #[serde(default)]
    model_info: HashMap<String, Value>,
    #[serde(default)]
    capabilities: Vec<String>,
    #[serde(flatten)]
    extra: HashMap<String, Value>,
}

impl OllamaShowResponse {
    /// Extracts the context length from model_info.
    /// Looks for common top-level fields first, then `<architecture>.*` model_info keys.
    pub(super) fn context_length(&self) -> Option<usize> {
        for key in [
            "context_length",
            "context_window",
            "num_ctx",
            "max_position_embeddings",
            "max_sequence_length",
        ] {
            if let Some(value) = self.extra.get(key).and_then(parse_usize_value) {
                return Some(value);
            }
        }

        for (key, value) in &self.model_info {
            if (key.ends_with(".context_length")
                || key.ends_with(".context_window")
                || key.ends_with(".num_ctx")
                || key.ends_with(".n_ctx")
                || key.ends_with(".max_position_embeddings")
                || key.ends_with(".max_sequence_length"))
                && let Some(len) = parse_usize_value(value)
            {
                return Some(len);
            }
        }
        None
    }

    /// Checks if the model has vision capability.
    pub(super) fn has_vision(&self) -> bool {
        self.capabilities.iter().any(|c| c == "vision")
    }

    /// Checks if the model supports thinking/reasoning.
    ///
    /// Detects thinking support from two sources:
    /// 1. The `capabilities` array - Ollama may include a "thinking" capability
    ///    for models whose template contains `{{--think}}` tags.
    /// 2. The `template` field - models with `<!-- think -->` markers in their
    ///    Modelfile template support the `think` parameter.
    pub(super) fn has_thinking(&self) -> bool {
        // Check the capabilities array first (structured detection).
        if self.capabilities.iter().any(|c| c == "thinking") {
            return true;
        }
        // Fallback: inspect the template for thinking markers.
        if let Some(template) = self.extra.get("template").and_then(|v| v.as_str())
            && (template.contains("<!-- think -->") || template.contains("{{--think}}"))
        {
            return true;
        }
        false
    }
}

pub(super) fn parse_usize_value(value: &Value) -> Option<usize> {
    value
        .as_u64()
        .and_then(|n| usize::try_from(n).ok())
        .or_else(|| {
            value
                .as_str()
                .map(str::trim)
                .filter(|s| !s.is_empty())
                .and_then(|s| s.parse::<usize>().ok())
        })
}

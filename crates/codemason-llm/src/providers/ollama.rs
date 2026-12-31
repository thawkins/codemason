//! Ollama provider implementation.
//!
//! Connects to a local or remote [Ollama](https://ollama.com) server using
//! its OpenAI-compatible `/v1/chat/completions` endpoint. Supports streaming
//! responses, tool calls, and dynamic model discovery via `/api/tags`.
//!
//! # Configuration
//!
//! Set the `OLLAMA_HOST` environment variable to override the default base URL
//! (`http://localhost:11434`). No API key is required for local servers.

use anyhow::{Context, Result, bail};
// The inline tests reach `StreamExt` through `use super::*`; production code
// polls the stream via `http_client::next_chunk_or_stall`.
#[cfg(test)]
use futures::StreamExt;
use serde::Deserialize;
use serde_json::{Value, json};
use std::collections::HashMap;
use std::pin::Pin;

use super::thinking::{
    binary_thinking_levels_for_model, model_supports_binary_thinking, think_flag_from_request,
};
use crate::llm::{ChatRequest, LlmClient, StreamEvent, ToolDefinition};
use crate::provider::http_client::{MAX_ERROR_BODY_BYTES, read_body_capped};
use crate::{ModelInfo, Provider};
use codemason_config::{Capabilities, Cost};
use codemason_types::ThinkingConfig;
use codemason_types::event::FinishReason;

use super::ollama_shared::{estimate_context_window, show_model};
use super::wire::decode::{StreamKey, ToolCallAccumulator};
use super::wire::profile_table::OPENAI_CHAT;
use super::wire::trace;

/// Default Ollama server address.
const DEFAULT_OLLAMA_HOST: &str = "http://localhost:11434";

/// Provider implementation for Ollama servers.
///
/// Ollama exposes an OpenAI-compatible chat completions API at `/v1/chat/completions`
/// and a model listing API at `/api/tags`. This provider works with both local
/// and remote Ollama instances.
pub struct OllamaProvider {
    /// Base URL of the Ollama server (without trailing slash).
    base_url: String,
}

impl OllamaProvider {
    /// Creates a new Ollama provider with the default or environment-configured host.
    ///
    /// Checks `OLLAMA_HOST` environment variable first, then falls back to
    /// `http://localhost:11434`.
    ///
    /// # Errors
    ///
    /// This function is infallible.
    ///
    /// # Examples
    ///
    /// ```no_run
    /// use codemason_llm::provider::ollama::OllamaProvider;
    ///
    /// let provider = OllamaProvider::new();
    /// ```
    #[must_use]
    pub fn new() -> Self {
        // SEC-codemason-llm-021: an `OLLAMA_HOST` read from the environment is an
        // exfiltration vector; validate its scheme/host before use, warning and
        // falling back to the default on an invalid value.
        let base_url = match codemason_config::credential_env::read_credential_env("OLLAMA_HOST") {
            Some(raw) => match super::base_url::validate_base_url("ollama", &raw) {
                Ok(valid) => valid,
                Err(e) => {
                    tracing::warn!(
                        env = "OLLAMA_HOST",
                        error = %e,
                        "ignoring invalid Ollama base URL from environment"
                    );
                    DEFAULT_OLLAMA_HOST.to_string()
                }
            },
            None => DEFAULT_OLLAMA_HOST.to_string(),
        };
        Self { base_url }
    }

    /// Creates a provider pointing at a specific Ollama server URL.
    ///
    /// # Examples
    ///
    /// ```no_run
    /// use codemason_llm::provider::ollama::OllamaProvider;
    ///
    /// let provider = OllamaProvider::with_url("http://gpu-server:11434");
    /// ```
    #[must_use]
    pub fn with_url(base_url: &str) -> Self {
        Self {
            base_url: base_url.trim_end_matches('/').to_string(),
        }
    }

    /// Queries the Ollama `/api/tags` endpoint to discover locally available models.
    async fn discover_models(&self) -> Result<Vec<OllamaModelEntry>> {
        let url = format!("{}/api/tags", self.base_url);
        let http = crate::provider::http_client::create_http_client();

        let response = http
            .get(&url)
            .timeout(std::time::Duration::from_secs(5))
            .send()
            .await
            .inspect_err(|e| {
                tracing::warn!(url = %url, error = %e, "Ollama model discovery failed");
            })
            .with_context(|| format!("Failed to connect to Ollama server at {url}"))?;
        if !response.status().is_success() {
            bail!(
                "Ollama API returned status {} from {}",
                response.status(),
                url
            );
        }

        let body: OllamaTagsResponse = response
            .json()
            .await
            .context("Failed to parse Ollama tags response")?;

        Ok(body.models)
    }
}

impl Default for OllamaProvider {
    fn default() -> Self {
        Self::new()
    }
}

/// Response from the Ollama `/api/tags` endpoint.
#[derive(Debug, Deserialize)]
struct OllamaTagsResponse {
    #[serde(default)]
    models: Vec<OllamaModelEntry>,
}

/// A single model entry returned by Ollama's `/api/tags`.
#[derive(Debug, Deserialize)]
struct OllamaModelEntry {
    /// Model name (e.g. `"llama3.3:latest"`).
    name: String,
    /// Details about the model.
    #[serde(default)]
    details: OllamaModelDetails,
}

/// Model details from the Ollama tags response.
#[derive(Debug, Default, Deserialize)]
struct OllamaModelDetails {
    /// Parameter size string (e.g. `"70B"`, `"8B"`).
    #[serde(default)]
    parameter_size: String,
    /// Model family (e.g. `"llama"`, `"qwen"`).
    ///
    /// Currently parsed but not used for context-window estimation, which relies
    /// on `parameter_size`. Kept as a documented field so future routing or
    /// display logic can use it without changing the API response schema.
    #[serde(default)]
    #[allow(dead_code)]
    family: String,
}

#[async_trait::async_trait]
impl Provider for OllamaProvider {
    /// Returns `"ollama"`.
    fn id(&self) -> &'static str {
        "ollama"
    }

    /// Returns `"Ollama"`.
    fn name(&self) -> &'static str {
        "Ollama"
    }

    fn as_any_static(&self) -> &dyn std::any::Any {
        self
    }

    /// Returns an empty catalog.
    ///
    /// Ollama model availability depends entirely on the running server, so
    /// codemason does not ship a hard-coded default list. Use
    /// `OllamaProvider::discover_models` or the `codemason models` CLI to query
    /// available models at runtime.
    fn default_models(&self) -> Vec<ModelInfo> {
        Vec::new()
    }

    /// Queries the Ollama `/api/tags` endpoint for live model discovery.
    async fn discover_models(&self) -> Result<Vec<ModelInfo>> {
        let models = list_ollama_models(Some(&self.base_url))
            .await
            .with_context(|| format!("Ollama model discovery failed for {}", self.base_url))?;
        Ok(models)
    }

    /// Creates an `OllamaClient` configured with the given base URL.
    ///
    /// The `api_key` parameter is accepted but ignored for local Ollama servers.
    /// For remote servers behind authentication, it will be sent as a Bearer token.
    ///
    /// # Errors
    ///
    /// Returns an error if the HTTP client cannot be constructed.
    async fn create_client(
        &self,
        api_key: &str,
        base_url: Option<&str>,
        _options: &HashMap<String, Value>,
    ) -> Result<Box<dyn LlmClient>> {
        // ANTIPAT 3.6: register a remote/authenticated server key with the
        // shared redaction registry (empty keys are ignored by register_secret).
        codemason_types::sanitize::register_secret(api_key);
        // SEC-codemason-llm-005: a config-sourced `base_url` is validated with the
        // same scheme/host check as the env value, falling back to the
        // (already-validated) provider base URL on an invalid value.
        let url = super::base_url::resolve_validated_base_url("ollama", base_url, &self.base_url);
        let client = OllamaClient {
            api_key: if api_key.is_empty() {
                None
            } else {
                Some(api_key.to_string())
            },
            base_url: url.clone(),
            http: crate::provider::http_client::create_streaming_http_client(),
        };
        tracing::info!(chat_endpoint = %format!("{}/v1/chat/completions", url), models_endpoint = %format!("{}/api/tags", url), "Ollama provider connected");
        Ok(Box::new(client))
    }
}

/// HTTP client for the Ollama OpenAI-compatible API with streaming SSE support.
///
/// Communicates with Ollama's `/v1/chat/completions` endpoint, which mirrors
/// the `OpenAI` API format. Supports text streaming, tool calls, and
/// optional Bearer token authentication for remote servers.
struct OllamaClient {
    /// Optional API key for remote/authenticated Ollama servers.
    api_key: Option<String>,
    /// Base URL of the Ollama server.
    base_url: String,
    /// Reusable HTTP client.
    http: reqwest::Client,
}

impl OllamaClient {
    /// Builds the JSON request body in `OpenAI` chat completions format.
    ///
    /// Message packing and the base body come from the shared [`OpenAiCompat`]
    /// builder (audit T-401) with the Ollama dialect: tool results carry both
    /// `tool_call_id` (OpenAI-compat) and `tool_name` (native Ollama format),
    /// `stream_options` is set after the tools block, and Ollama adds
    /// `tool_choice: "auto"` plus the native `think` flag.
    fn build_request_body(&self, request: &ChatRequest, tools: &[ToolDefinition]) -> Value {
        let mut compat = super::openai_compat::OpenAiCompat::base_body(
            request,
            super::openai_compat::OpenAiCompatSpec::ollama(),
            tools,
        );
        {
            let body = compat.body_mut();
            if !tools.is_empty() {
                // Explicitly tell Ollama-compatible models they may use tools.
                //
                // F3 note (capability gating): the Ollama `/api/tags` catalog does
                // not report tool capability and discovered models are declared
                // `tool_use: true` by default, so per-model gating is not possible
                // here. A local model without tool support narrates the invocation
                // as text; the agent loop's text-format recovery pass is the
                // fallback for those models.
                //
                // Some models (e.g. Ornith) narrate their reasoning as text
                // unless tool_choice is set.
                body["tool_choice"] = json!("auto");
            }
            // Request usage in the final stream frame like OpenAI.
            body["stream_options"] = json!({ "include_usage": true });

            // Always name the flag: a reasoning model thinks by default when
            // it is absent, and a request with no thinking configuration (the
            // compaction summariser, a one-shot call) asks for a plain reply.
            // The built-in default is `ThinkingConfig::off`, so an absent
            // configuration means the same as `Off`.
            body["think"] = json!(think_flag_from_request(request).unwrap_or(false));
        }
        compat.finish()
    }
}

#[async_trait::async_trait]
impl LlmClient for OllamaClient {
    /// Sends a streaming chat completion request to Ollama.
    ///
    /// Uses the OpenAI-compatible `/v1/chat/completions` endpoint with SSE streaming.
    /// Handles text deltas, tool calls, usage reporting, and finish reasons.
    async fn chat(
        &self,
        request: ChatRequest,
    ) -> Result<Pin<Box<dyn futures::Stream<Item = StreamEvent> + Send>>> {
        let url = format!("{}/v1/chat/completions", self.base_url);
        let body = self.build_request_body(&request, &request.tools);
        trace::record_body(&request, &body);

        let mut req_builder = self
            .http
            .post(&url)
            .header("content-type", "application/json");

        // Only send auth header if we have a key (remote servers)
        if let Some(ref key) = self.api_key {
            req_builder = req_builder.header(
                "Authorization",
                codemason_types::strutil::bearer_auth_header(&key),
            );
        }

        let timeout_secs = request
            .stream_timeout_secs
            .unwrap_or(super::http_client::DEFAULT_STREAM_TIMEOUT_SECS);
        let body_bytes = serde_json::to_vec(&body).context("serialise Ollama request body")?;
        let response = super::http_client::send_within_first_byte_timeout(
            req_builder.body(body_bytes).send(),
            timeout_secs,
            "ollama",
            &url,
            || format!("Ollama: initial response timed out after {timeout_secs}s"),
            || format!("Failed to connect to Ollama server at {url} - is it running?"),
        )
        .await?;
        if !response.status().is_success() {
            let status = response.status();
            // ANTIPAT 3.1/3.2: capped error-body read.
            let error_body = read_body_capped(response, MAX_ERROR_BODY_BYTES).await;
            // SEC: redact the provider error body before logging or surfacing it.
            let error_body = codemason_types::sanitize::redact_secrets(&error_body);
            tracing::warn!(
                provider = "ollama",
                url = %url,
                model = %request.model,
                status = %status,
                error = %error_body,
                "API error"
            );
            bail!("Ollama API error ({status}): {error_body}");
        }

        let status = response.status();
        let content_type = response
            .headers()
            .get("content-type")
            .and_then(|v| v.to_str().ok())
            .unwrap_or("unknown")
            .to_string();
        let stream = response.bytes_stream();
        let event_stream = async_stream::stream! {
            // PERF-063: pre-size the SSE accumulation buffer so a long stream does
            // not repeatedly realloc/copy as it grows.
            let mut buffer = String::with_capacity(8 * 1024);
            // FUNC-033: hold an incomplete trailing multibyte character from the
            // previous chunk so a UTF-8 sequence split across TCP chunks is not
            // corrupted.
            let mut pending_utf8: Vec<u8> = Vec::new();
            // F6: set once any tool call is seen in the stream; later content
            // deltas are suppressed as duplicate narration.
            let mut tool_calls_seen = false;
            // FR-004: the `/v1/chat/completions` shape keys tool calls by
            // `tool_calls[].index`; the shared accumulator owns the open calls.
            let mut acc = ToolCallAccumulator::new(OPENAI_CHAT, "ollama");
            // #19: which accumulator key each tool-call index / id belongs to.
            let mut tool_keys = ToolKeyResolver::default();
            let mut stream_done = false;
            let mut yielded_event = false;

            futures::pin_mut!(stream);

            while !stream_done {
                let chunk_result = match super::http_client::next_chunk_or_stall(&mut stream, "Ollama").await {
                    Ok(Some(r)) => r,
                    Ok(None) => break,
                    Err(message) => {
                        yield StreamEvent::Error { message };
                        break;
                    }
                };
                let chunk = match chunk_result {
                    Ok(c) => c,
                    Err(e) => {
                        let err_text = e.to_string();
                        let is_decode_failure = err_text.to_lowercase().contains("error decoding response body");
                        let message = if is_decode_failure && !yielded_event && status.is_success() {
                            format!(
                                "Ollama returned an empty/malformed event stream (status {}, content-type {}). \
                                 This usually means the requested model is not loaded.",
                                status, content_type
                            )
                        } else {
                            err_text
                        };
                        yield StreamEvent::Error { message };
                        break;
                    }
                };

                // SEC-codemason-llm-004 (SECTASKS T-028): fail the stream when a
                // peer dribbles bytes without ever emitting a newline instead
                // of letting the accumulation buffer grow without bound.
                if let Err(e) = super::http_client::append_chunk_guarded(
                    &mut buffer,
                    &mut pending_utf8,
                    &chunk,
                    "Ollama",
                ) {
                    yield StreamEvent::Error {
                        message: e.to_string(),
                    };
                    return;
                }

                while let Some(line) = super::http_client::take_sse_line(&mut buffer) {
                    let line = line.trim();
                    if line.is_empty() {
                        continue;
                    }

                    let data = match line.strip_prefix("data: ") {
                        Some(d) => d.trim(),
                        None => continue,
                    };

                    if data == "[DONE]" {
                        stream_done = true;
                        break;
                    }

                    let parsed: Value = match serde_json::from_str(data) {
                        Ok(v) => v,
                        Err(e) => {
                            // SEC: the raw SSE frame carries streamed model output;
                            // redact before logging.
                            tracing::warn!(
                                provider = "ollama",
                                line = %crate::provider::http_client::redact_frame(data),
                                error = %e,
                                "failed to parse SSE line"
                            );
                            continue;
                        }
                    };

                    // Usage info
                    if let Some(usage) = parsed.get("usage")
                        && !usage.is_null()
                    {
                        let input_tokens = usage["prompt_tokens"].as_u64().unwrap_or(0);
                        let output_tokens = usage["completion_tokens"].as_u64().unwrap_or(0);
                        if input_tokens > 0 || output_tokens > 0 {
                            yield StreamEvent::Usage { input_tokens, output_tokens };
                        }
                    }

                    let choices = match parsed["choices"].as_array() {
                        Some(c) => c,
                        None => continue,
                    };

                    for choice in choices {
                        let delta = &choice["delta"];

                        // Detect whether this delta also carries tool calls.
                        // Some Ollama models (e.g. Ornith) narrate the invocation
                        // as text/code in `content` while emitting the real tool
                        // call in `tool_calls`.  Suppress that duplicate narration
                        // so the TUI only renders the executed tool, not the raw
                        // `tool_name(args)` text.
                        let has_tool_calls = delta["tool_calls"]
                            .as_array()
                            .is_some_and(|a| !a.is_empty());
                        // F6: the suppression is stream-scoped. Once the model
                        // has emitted real tool calls, any LATER content text
                        // in the same response is duplicate narration too and
                        // is suppressed. (Narration streamed BEFORE the first
                        // tool-call frame cannot be retracted retroactively.)
                        if has_tool_calls {
                            tool_calls_seen = true;
                        }

                        // Text content
                        if !has_tool_calls
                            && !tool_calls_seen
                            && let Some(content) = delta["content"].as_str()
                            && !content.is_empty()
                        {
                            yield StreamEvent::TextDelta {
                                text: content.to_string(),
                            };
                            yielded_event = true;
                        }

                        // Reasoning / thinking content (Ollama emits this in the
                        // OpenAI-compatible stream under `delta.reasoning`).
                        // We treat it as reasoning so it does not pollute the
                        // assistant text buffer and the model's subsequent
                        // tool_calls are still parsed and executed.
                        if let Some(reasoning) = delta["reasoning"].as_str() {
                            yield StreamEvent::ReasoningDelta {
                                text: reasoning.to_string(),
                            };
                            yielded_event = true;
                        }

                        // Tool calls
                        if has_tool_calls
                            && let Some(tool_calls) = delta["tool_calls"].as_array()
                        {
                            for tc in tool_calls {
                                // #19: key by `index`, else by the call `id`, so
                                // parallel calls from a server that omits the
                                // index stay separate (an `unwrap_or(0)` merged
                                // them); see `ToolKeyResolver` for continuations.
                                let Some(key) = tool_keys.resolve(
                                    tc["index"].as_u64(),
                                    tc["id"].as_str(),
                                    tc.get("function").and_then(|f| f["name"].as_str()),
                                ) else {
                                    tracing::warn!(
                                        provider = "ollama",
                                        frame = %crate::provider::http_client::redact_frame(&tc.to_string()),
                                        "tool_call frame cannot be attributed to one call; skipping it"
                                    );
                                    continue;
                                };

                                if let Some(id) = tc["id"].as_str() {
                                    acc.set_id(&key, id);
                                }

                                if let Some(function) = tc.get("function") {
                                    if let Some(name) = function["name"].as_str()
                                        && let Some(event) = acc.open(key.clone(), None, name)
                                    {
                                        yield event;
                                        yielded_event = true;
                                    }

                                    // F4: accept both argument forms (string
                                    // deltas and a whole JSON object, as some
                                    // Ollama-compatible servers emit).
                                    let args_json = super::tool_cache::tool_arguments_json(function);
                                    if let Some(args) =
                                        args_json.filter(|args| !args.is_empty())
                                        && let Some(event) = acc.delta(&key, &args)
                                    {
                                        yield event;
                                        yielded_event = true;
                                    }
                                }
                            }
                        }

                        // Finish reason
                        if let Some(finish_reason) = choice["finish_reason"].as_str() {
                            // End the open calls in index order (see the shared
                            // accumulator for the rationale).
                            for event in acc.end_all() {
                                yield event;
                            }
                            tool_keys = ToolKeyResolver::default();

                            let reason = match finish_reason {
                                "tool_calls" => FinishReason::ToolUse,
                                "length" => FinishReason::Length,
                                "content_filter" => FinishReason::ContentFilter,
                                _ => FinishReason::Stop,
                            };
                            yield StreamEvent::Finish { reason };
                        }
                    }
                }
            }
        };

        Ok(Box::pin(event_stream))
    }
}

/// Maps the `index` / `id` labels of Ollama tool-call frames to accumulator
/// keys (#19).
///
/// - An explicit `index` names a call: a new index is a new call, even when
///   it repeats an id another call already used (the accumulator then gives
///   the second call a fresh output id). An id seen on two calls is ambiguous,
///   and an id-only frame naming it cannot be attributed.
/// - A frame with no index is keyed by its `id`.
/// - A label not seen before is inferred onto the single open call only when
///   that call has no label of that kind yet and the frame names no other
///   tool (an indexed start followed by an id-only delta, or the reverse).
/// - A frame with neither label continues the single open call when it names
///   no tool or repeats that call's name; with several calls open it cannot be
///   attributed.
#[derive(Debug, Default)]
struct ToolKeyResolver {
    by_index: HashMap<u64, StreamKey>,
    by_id: HashMap<String, StreamKey>,
    ambiguous_ids: std::collections::HashSet<String>,
    open: Vec<OpenToolCall>,
}

/// One call the resolver has keyed, with the labels and name it has carried.
#[derive(Debug)]
struct OpenToolCall {
    key: StreamKey,
    name: Option<String>,
    has_index: bool,
    has_id: bool,
}

impl ToolKeyResolver {
    /// The key for a frame with this `index`, `id` and tool `name`, or `None`
    /// when the frame cannot be attributed to exactly one call.
    fn resolve(
        &mut self,
        index: Option<u64>,
        id: Option<&str>,
        name: Option<&str>,
    ) -> Option<StreamKey> {
        let id = id.filter(|id| !id.is_empty());
        let name = name.filter(|name| !name.is_empty());
        let key = match (index, id) {
            (Some(index), _) => match self.by_index.get(&index) {
                Some(key) => key.clone(),
                None => self
                    .call_with_id_and_no_index(id)
                    .or_else(|| self.infer_onto_sole_call(name, |call| !call.has_index))
                    .unwrap_or(StreamKey::Index(index)),
            },
            (None, Some(id)) => {
                if self.ambiguous_ids.contains(id) {
                    return None;
                }
                match self.by_id.get(id) {
                    Some(key) => key.clone(),
                    None => self
                        .infer_onto_sole_call(name, |call| !call.has_id)
                        .unwrap_or_else(|| StreamKey::CallId(id.to_string())),
                }
            }
            (None, None) => match self.open.as_slice() {
                [] => StreamKey::Index(0),
                [call] if name.is_none() || name == call.name.as_deref() => call.key.clone(),
                _ => return None,
            },
        };
        self.record(&key, index, id, name);
        Some(key)
    }

    /// The key of the call `id` names, when that call has carried no index
    /// yet (an id-keyed call whose later frames add the index). A call that
    /// already has a different index is another call reusing the id.
    fn call_with_id_and_no_index(&self, id: Option<&str>) -> Option<StreamKey> {
        let key = self.by_id.get(id?)?;
        self.open
            .iter()
            .find(|call| &call.key == key && !call.has_index)
            .map(|call| call.key.clone())
    }

    /// The single open call's key, if exactly one call is open, `accepts` it,
    /// and the frame names no tool other than that call's.
    fn infer_onto_sole_call(
        &self,
        name: Option<&str>,
        accepts: impl Fn(&OpenToolCall) -> bool,
    ) -> Option<StreamKey> {
        match self.open.as_slice() {
            [call] if accepts(call) && (name.is_none() || name == call.name.as_deref()) => {
                Some(call.key.clone())
            }
            _ => None,
        }
    }

    /// Remember the labels and name a frame carried for `key`.
    fn record(
        &mut self,
        key: &StreamKey,
        index: Option<u64>,
        id: Option<&str>,
        name: Option<&str>,
    ) {
        if let Some(index) = index {
            self.by_index.entry(index).or_insert_with(|| key.clone());
        }
        if let Some(id) = id {
            match self.by_id.get(id) {
                Some(existing) if existing != key => {
                    self.by_id.remove(id);
                    self.ambiguous_ids.insert(id.to_string());
                }
                Some(_) => {}
                None if !self.ambiguous_ids.contains(id) => {
                    self.by_id.insert(id.to_string(), key.clone());
                }
                None => {}
            }
        }
        let position = match self.open.iter().position(|call| &call.key == key) {
            Some(position) => position,
            None => {
                self.open.push(OpenToolCall {
                    key: key.clone(),
                    name: None,
                    has_index: false,
                    has_id: false,
                });
                self.open.len() - 1
            }
        };
        let call = &mut self.open[position];
        call.has_index |= index.is_some();
        call.has_id |= id.is_some();
        if call.name.is_none() {
            call.name = name.map(str::to_string);
        }
    }
}

/// Whether an Ollama server answers at the given base URL.
///
/// # Arguments
///
/// * `base_url` - the server, or `None` for the default one.
pub async fn is_ollama_up(base_url: Option<&str>) -> bool {
    let provider = base_url.map_or_else(OllamaProvider::new, OllamaProvider::with_url);
    provider.discover_models().await.is_ok()
}

/// How many models of a local server are asked for their details at once.
const MODELS_ASKED_AT_ONCE: usize = 8;

/// Queries the Ollama server at the given base URL for available models.
///
/// Returns model metadata suitable for display, including estimated context
/// window sizes and parameter counts. This is called by the CLI `models` command.
///
/// # Errors
///
/// Returns an error if the server is unreachable or returns an invalid response.
///
/// # Examples
///
/// ```no_run
/// use codemason_llm::provider::ollama::list_ollama_models;
///
/// # async fn example() -> anyhow::Result<()> {
/// // Use the default Ollama host.
/// let models = list_ollama_models(None).await?;
/// for m in &models {
///     println!("{}: {}", m.id, m.name);
/// }
///
/// // Use a custom Ollama host.
/// let models = list_ollama_models(Some("http://gpu-server:11434")).await?;
/// # Ok(())
/// # }
/// ```
pub async fn list_ollama_models(base_url: Option<&str>) -> Result<Vec<ModelInfo>> {
    use futures::StreamExt as _;

    let provider = match base_url {
        Some(url) => OllamaProvider::with_url(url),
        None => OllamaProvider::new(),
    };

    let entries = provider
        .discover_models()
        .await
        .context("Could not discover Ollama models")?;

    // The list does not say which models see, so each is asked for. One that does
    // not answer counts as blind.
    let url = provider.base_url.as_str();
    let names: Vec<String> = entries.iter().map(|entry| entry.name.clone()).collect();
    let sees: Vec<bool> = futures::stream::iter(names)
        .map(|name| async move {
            let details = show_model(url, "", &name).await;
            details.is_some_and(|details| details.has_vision())
        })
        .buffered(MODELS_ASKED_AT_ONCE)
        .collect()
        .await;

    let models = entries
        .into_iter()
        .zip(sees)
        .map(|(entry, vision)| {
            let display_name = format_model_name(&entry.name, &entry.details);
            let ctx = estimate_context_window(&entry.details.parameter_size);
            let reasoning = model_supports_binary_thinking(&entry.name);
            let thinking_levels = binary_thinking_levels_for_model(&entry.name);
            let thinking_config = if reasoning {
                Some(ThinkingConfig::new(codemason_types::ThinkingLevel::Low))
            } else {
                None
            };

            ModelInfo {
                id: entry.name,
                provider_id: "ollama".to_string(),
                name: display_name,
                cost: Cost {
                    input: 0.0,
                    output: 0.0,
                },
                capabilities: Capabilities {
                    reasoning,
                    streaming: true,
                    vision,
                    tool_use: true,
                    thinking_levels,
                },
                context_window: ctx,
                max_output: None,
                request_multiplier: None,
                thinking_config,
                max_context_window: None,
            }
        })
        .collect();

    Ok(models)
}

/// Formats a human-readable model name from its tag and details.
fn format_model_name(name: &str, details: &OllamaModelDetails) -> String {
    let base = name.split(':').next().unwrap_or(name);
    let capitalized = base
        .split(['-', '_'])
        .map(|word| {
            let mut chars = word.chars();
            match chars.next() {
                Some(c) => {
                    let upper: String = c.to_uppercase().collect();
                    format!("{upper}{}", chars.as_str())
                }
                None => String::new(),
            }
        })
        .collect::<Vec<_>>()
        .join(" ");

    if details.parameter_size.is_empty() {
        capitalized
    } else {
        format!("{capitalized} ({})", details.parameter_size)
    }
}

#[cfg(test)]
#[path = "../../tests/inline/ollama_tests.rs"]
mod tests;

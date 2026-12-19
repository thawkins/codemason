//! OpenAI Responses API provider implementation.
//!
//! Implements the [`Provider`] trait for the OpenAI Responses API, which is the
//! recommended API for reasoning models (GPT-5.x, o1, o3, etc.). The Responses API
//! provides better support for:
//! - Reasoning tokens and summaries
//! - Multi-turn conversation continuity via `previous_response_id`
//! - Cache write tracking for cost optimization
//! - 409 Conflict surface as a stream error for concurrent modifications
//!
//! Unlike the Chat Completions API, the Responses API:
//! - Uses `input` instead of `messages`
//! - Returns `output` array with structured content
//! - Supports `reasoning.effort` and `reasoning.mode` parameters
//! - Exposes reasoning summaries (not raw tokens)
//! - Tracks `cache_write_tokens` separately in usage

use super::streaming_caps;
use anyhow::{Context, Result, bail};
use serde_json::{Value, json};
use std::collections::{HashMap, HashSet};
use std::pin::Pin;

use super::http_client::{create_http_client, create_streaming_http_client};
use super::thinking::openai_thinking_levels_for_model;
use super::tool_cache::{ToolFormat, cached_tools};
use super::wire::encode::{MessageContext, encode_messages_fallible};
use super::wire::profile_table::OPENAI_RESPONSES;
use super::wire::trace;
#[cfg(test)]
use crate::llm::{ChatContent, ContentPart};
use crate::llm::{ChatRequest, LlmClient, StreamEvent};
use crate::provider::http_client::{MAX_ERROR_BODY_BYTES, read_body_capped};
use crate::{ModelInfo, Provider};
use codemason_config::{Capabilities, Cost};
use codemason_types::event::FinishReason;
use codemason_types::thinking::ThinkingLevel;

/// Default API base URL for OpenAI Responses API.
pub const RESPONSES_API_BASE: &str = "https://api.openai.com/v1";

/// Returns the default OpenAI Responses API model catalog.
///
/// These models are optimized for the Responses API format.
#[must_use]
pub fn responses_api_default_models(provider_id: &str) -> Vec<ModelInfo> {
    vec![
        ModelInfo::catalog(
            provider_id,
            "gpt-5.6",
            "GPT-5.6",
            (1.25, 10.0),
            400_000,
            Some(128_000),
            streaming_caps(
                true,
                true,
                true,
                openai_thinking_levels_for_model("gpt-5.6"),
            ),
        ),
        ModelInfo::catalog(
            provider_id,
            "gpt-5.6-sol",
            "GPT-5.6 Sol (Pro)",
            (2.50, 20.0),
            400_000,
            Some(128_000),
            streaming_caps(
                true,
                true,
                true,
                openai_thinking_levels_for_model("gpt-5.6-sol"),
            ),
        ),
        ModelInfo::catalog(
            provider_id,
            "o1",
            "o1",
            (15.0, 60.0),
            200_000,
            Some(100_000),
            streaming_caps(true, true, true, openai_thinking_levels_for_model("o1")),
        ),
        ModelInfo::catalog(
            provider_id,
            "o3",
            "o3",
            (10.0, 40.0),
            200_000,
            Some(100_000),
            streaming_caps(true, true, true, openai_thinking_levels_for_model("o3")),
        ),
    ]
}

/// Provider implementation for the OpenAI Responses API.
pub struct ResponsesApiProvider;

#[async_trait::async_trait]
impl Provider for ResponsesApiProvider {
    /// Returns `"openai_responses"`.
    fn id(&self) -> &'static str {
        "openai_responses"
    }

    /// Returns `"OpenAI Responses API"`.
    fn name(&self) -> &'static str {
        "OpenAI Responses API"
    }

    fn as_any_static(&self) -> &dyn std::any::Any {
        self
    }

    /// Returns the default Responses API model catalog.
    fn default_models(&self) -> Vec<ModelInfo> {
        responses_api_default_models("openai_responses")
    }

    /// Discover available models from the OpenAI `/v1/models` endpoint.
    async fn discover_models(&self) -> Result<Vec<ModelInfo>> {
        let api_key = codemason_config::credential_env::provider_credential_env("openai")
            .context("OpenAI Responses API model discovery requires OPENAI_API_KEY")?;

        let client = create_http_client();
        let url = format!("{}/models", RESPONSES_API_BASE);

        let response = client
            .get(&url)
            .bearer_auth(&api_key)
            .send()
            .await
            .context("Failed to fetch OpenAI models")?;

        if !response.status().is_success() {
            let status = response.status();
            // ANTIPAT 3.1/3.2: capped error-body read.
            let body = read_body_capped(response, MAX_ERROR_BODY_BYTES).await;
            bail!("OpenAI model discovery failed with {}: {}", status, body);
        }

        let data: Value = response
            .json()
            .await
            .context("Failed to parse models response")?;
        let models_array = data
            .get("data")
            .and_then(|v| v.as_array())
            .context("Invalid models response format")?;

        let mut models = Vec::new();
        for model_value in models_array {
            if let Some(model_id) = model_value.get("id").and_then(|v| v.as_str()) {
                // Only include reasoning models
                if model_id.starts_with("gpt-5") || model_id.starts_with('o') {
                    let base_models = responses_api_default_models("openai_responses");
                    if let Some(base) = base_models.iter().find(|m| m.id == model_id) {
                        models.push(base.clone());
                    } else {
                        // Unknown model, add with defaults
                        models.push(ModelInfo {
                            id: model_id.to_string(),
                            provider_id: "openai_responses".to_string(),
                            name: model_id.to_string(),
                            cost: Cost {
                                input: 1.0,
                                output: 5.0,
                            },
                            capabilities: Capabilities {
                                reasoning: true,
                                streaming: true,
                                vision: true,
                                tool_use: true,
                                thinking_levels: openai_thinking_levels_for_model(model_id),
                            },
                            context_window: 200_000,
                            max_output: Some(50_000),
                            request_multiplier: None,
                            thinking_config: None,
                            max_context_window: None,
                        });
                    }
                }
            }
        }

        Ok(models)
    }

    async fn create_client(
        &self,
        api_key: &str,
        base_url: Option<&str>,
        _options: &HashMap<String, Value>,
    ) -> Result<Box<dyn LlmClient>> {
        // ANTIPAT 3.6: register the credential with the shared redaction
        // registry so any text passed through `redact_secrets` masks it.
        codemason_types::sanitize::register_secret(api_key);
        let resolved_base = base_url
            .unwrap_or(RESPONSES_API_BASE)
            .trim_end_matches('/')
            .to_string();
        let client = ResponsesApiClient::new(api_key, &resolved_base);
        tracing::info!(
            provider = "openai_responses",
            responses_endpoint = %format!("{}/responses", resolved_base),
            "provider initialized"
        );
        Ok(Box::new(client))
    }
}

/// Client for the OpenAI Responses API.
pub struct ResponsesApiClient {
    api_key: String,
    base_url: String,
    http_client: reqwest::Client,
}

impl ResponsesApiClient {
    /// Creates a new Responses API client.
    pub fn new(api_key: &str, base_url: &str) -> Self {
        Self {
            api_key: api_key.to_string(),
            base_url: base_url.to_string(),
            http_client: create_streaming_http_client(),
        }
    }

    /// Builds the request body for the Responses API.
    ///
    /// Delegates to [`build_responses_request_body`], which the Codex client
    /// shares so both Responses-family clients encode the same body.
    ///
    /// Returns `Err(WireLoss)` when the history contains a construct the
    /// Responses input list has no slot for (FR-018). The caller shall not
    /// issue the request in that case.
    pub fn build_request_body(
        &self,
        request: &ChatRequest,
    ) -> Result<Value, codemason_types::CodemasonError> {
        build_responses_request_body(request)
    }

    /// Parses the SSE stream from the Responses API.
    pub(crate) fn parse_sse_stream(
        &self,
        response: reqwest::Response,
    ) -> Pin<Box<dyn futures::Stream<Item = StreamEvent> + Send>> {
        self.parse_sse_stream_named(response, "openai_responses")
    }

    /// Parses an SSE stream from the Responses API for `provider`, naming it
    /// in the stall and parse diagnostics.
    pub(crate) fn parse_sse_stream_named(
        &self,
        response: reqwest::Response,
        provider: &'static str,
    ) -> Pin<Box<dyn futures::Stream<Item = StreamEvent> + Send>> {
        let status = response.status();

        Box::pin(async_stream::stream! {
            // Check for error status first
            if !status.is_success() {
                // ANTIPAT 3.1/3.2: capped error-body read.
                let body =
                    read_body_capped(response, MAX_ERROR_BODY_BYTES)
                        .await;

                // Check for 409 Conflict - retryable error
                if status == reqwest::StatusCode::CONFLICT {
                    yield StreamEvent::Error {
                        message: "HTTP 409 Conflict: Concurrent modification detected. Please retry the request.".to_string(),
                    };
                } else {
                    yield StreamEvent::Error {
                        message: format!("HTTP {}: {}", status, body),
                    };
                }
                return;
            }

            let stream = response.bytes_stream();
            // PERF-063: pre-size the SSE accumulation buffer so a long stream does
            // not repeatedly realloc/copy as it grows.
            let mut buffer = String::with_capacity(8 * 1024);
            // FUNC-033: hold an incomplete trailing multibyte character from the
            // previous chunk so a UTF-8 sequence split across TCP chunks is not
            // corrupted.
            let mut pending_utf8: Vec<u8> = Vec::new();
            // A function-call item is announced as `item.id` (`fc_...`) plus
            // `item.call_id` (`call_...`), while the argument deltas are keyed
            // only by `item_id` on the Responses wire. Remember the mapping so
            // every delta reaches the call id the agent loop opened.
            let mut item_ids: HashMap<String, String> = HashMap::new();
            // The argument text yielded so far for each call, so a done frame
            // can supply whatever the deltas did not: the whole string when no
            // delta arrived, the missing suffix when the stream carried only a
            // prefix.
            let mut delta_args: HashMap<String, String> = HashMap::new();
            // Calls whose `ToolCallStart` was emitted, so an `output_item.done`
            // that arrives without an `output_item.added` still opens the call.
            let mut started_calls: HashSet<String> = HashSet::new();
            let mut ended_calls: HashSet<String> = HashSet::new();
            futures::pin_mut!(stream);

            loop {
                let chunk = match super::http_client::next_chunk_or_stall(&mut stream, provider).await {
                    Ok(Some(r)) => match r {
                        Ok(c) => c,
                        Err(e) => {
                            yield StreamEvent::Error { message: format!("Stream error: {}", e) };
                            break;
                        }
                    },
                    Ok(None) => break,
                    Err(message) => {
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

                    provider,

                ) {

                    yield StreamEvent::Error {

                        message: e.to_string(),

                    };

                    return;

                }

                while let Some(line) = super::http_client::take_sse_line(&mut buffer) {
                    let line = line.trim();
                    // ANTIPAT 5.2: standard SSE `data:` prefix handling; a line
                    // without the prefix is not a data frame and is skipped.
                    let data = match line.strip_prefix("data: ") {
                        Some(d) => d.trim(),
                        None => continue,
                    };
                    if data == "[DONE]" {
                        yield StreamEvent::Finish { reason: FinishReason::Stop };
                        return;
                    }

                    let event: Value = match serde_json::from_str(data) {
                        Ok(v) => v,
                        Err(e) => {
                            // SEC: the raw SSE frame carries streamed model output;
                            // redact before logging.
                            tracing::warn!(provider, error = %e, data = %crate::provider::http_client::redact_frame(data), "failed to parse SSE event");
                            continue;
                        }
                    };

                    // Parse Responses API SSE events
                    if let Some(event_type) = event.get("type").and_then(|v| v.as_str()) {
                        match event_type {
                            "response.created" => {
                                // Response started
                            }
                            "response.in_progress" => {
                                // Response is being generated
                            }
                            "response.output_text.delta" => {
                                if let Some(delta) = event.get("delta").and_then(|v| v.as_str()) {
                                    yield StreamEvent::TextDelta { text: delta.to_string() };
                                }
                            }
                            "response.output_text.done" => {
                                // Text output complete
                            }
                            "response.reasoning_summary_text.delta" => {
                                yield StreamEvent::ReasoningStart;
                                if let Some(delta) = event.get("delta").and_then(|v| v.as_str()) {
                                    yield StreamEvent::ReasoningDelta { text: delta.to_string() };
                                }
                            }
                            "response.reasoning_summary_text.done" => {
                                yield StreamEvent::ReasoningEnd;
                            }
                            // Raw reasoning text (used when the request asks for
                            // reasoning without a summary); without this arm the
                            // thought was dropped silently.
                            "response.reasoning_text.delta" => {
                                yield StreamEvent::ReasoningStart;
                                if let Some(delta) = event.get("delta").and_then(|v| v.as_str()) {
                                    yield StreamEvent::ReasoningDelta { text: delta.to_string() };
                                }
                            }
                            "response.output_item.added" => {
                                // F1: the function-call item announces the call
                                // id and name BEFORE the argument deltas
                                // arrive. Without emitting `ToolCallStart`
                                // here, the agent loop never creates a pending
                                // call and every delta for the unknown id is
                                // dropped - the tool call was lost entirely.
                                if let Some(item) = event.get("item")
                                    && item.get("type").and_then(|v| v.as_str())
                                        == Some("function_call")
                                {
                                    let item_id = item.get("id").and_then(|v| v.as_str());
                                    let call_id = item
                                        .get("call_id")
                                        .and_then(|v| v.as_str())
                                        .or(item_id);
                                    if let (Some(call_id), Some(name)) = (
                                        call_id,
                                        item.get("name").and_then(|v| v.as_str()),
                                    ) {
                                        if let Some(item_id) = item_id {
                                            item_ids.insert(item_id.to_string(), call_id.to_string());
                                        }
                                        started_calls.insert(call_id.to_string());
                                        yield StreamEvent::ToolCallStart {
                                            id: call_id.to_string(),
                                            name: name.to_string(),
                                        };
                                    }
                                }
                            }
                            "response.function_call_arguments.delta" => {
                                if let Some(delta) = event.get("delta").and_then(|v| v.as_str())
                                    && let Some(call_id) = responses_call_id(&event, &item_ids)
                                {
                                    delta_args
                                        .entry(call_id.clone())
                                        .or_default()
                                        .push_str(delta);
                                    yield StreamEvent::ToolCallDelta {
                                        id: call_id,
                                        args_json: delta.to_string(),
                                    };
                                }
                            }
                            "response.function_call_arguments.done" => {
                                if let Some(call_id) = responses_call_id(&event, &item_ids) {
                                    // The done frame carries the complete
                                    // arguments too; if the deltas never arrived
                                    // (a backend that omits them) or stopped
                                    // short, send what is still missing so the
                                    // call is not left with a partial payload.
                                    if let Some(arguments) =
                                        event.get("arguments").and_then(|v| v.as_str())
                                        && let Some(missing) = missing_arguments(
                                            delta_args.get(&call_id).map(String::as_str),
                                            arguments,
                                        )
                                    {
                                        delta_args.insert(call_id.clone(), arguments.to_string());
                                        yield StreamEvent::ToolCallDelta {
                                            id: call_id.clone(),
                                            args_json: missing,
                                        };
                                    }
                                    if ended_calls.insert(call_id.clone()) {
                                        yield StreamEvent::ToolCallEnd { id: call_id };
                                    }
                                }
                            }
                            // Some backends emit the completed item without a
                            // separate `function_call_arguments.done` frame; it
                            // carries the same full `arguments` string and the
                            // `call_id`, so use it to finish the call.
                            "response.output_item.done" => {
                                if let Some(item) = event.get("item")
                                    && item.get("type").and_then(|v| v.as_str())
                                        == Some("function_call")
                                {
                                    let item_id = item.get("id").and_then(|v| v.as_str());
                                    let call_id = item
                                        .get("call_id")
                                        .and_then(|v| v.as_str())
                                        .or(item_id);
                                    if let Some(call_id) = call_id {
                                        if let Some(item_id) = item_id {
                                            item_ids
                                                .entry(item_id.to_string())
                                                .or_insert_with(|| call_id.to_string());
                                        }
                                        // A backend that announces the item only in
                                        // `output_item.done` still needs the call
                                        // opened: without a start the loop has no
                                        // pending call and drops the arguments and
                                        // the end that follow.
                                        if !started_calls.contains(call_id)
                                            && let Some(name) =
                                                item.get("name").and_then(Value::as_str)
                                        {
                                            started_calls.insert(call_id.to_string());
                                            yield StreamEvent::ToolCallStart {
                                                id: call_id.to_string(),
                                                name: name.to_string(),
                                            };
                                        }
                                        if let Some(arguments) =
                                            item.get("arguments").and_then(|v| v.as_str())
                                            && let Some(missing) = missing_arguments(
                                                delta_args.get(call_id).map(String::as_str),
                                                arguments,
                                            )
                                        {
                                            delta_args
                                                .insert(call_id.to_string(), arguments.to_string());
                                            yield StreamEvent::ToolCallDelta {
                                                id: call_id.to_string(),
                                                args_json: missing,
                                            };
                                        }
                                        if ended_calls.insert(call_id.to_string()) {
                                            yield StreamEvent::ToolCallEnd {
                                                id: call_id.to_string(),
                                            };
                                        }
                                    }
                                }
                            }
                            "response.completed" => {
                                // Extract usage information
                                if let Some(usage) = event.get("response").and_then(|r| r.get("usage")) {
                                    let input_tokens = usage.get("input_tokens").and_then(|v| v.as_u64()).unwrap_or(0);
                                    let output_tokens = usage.get("output_tokens").and_then(|v| v.as_u64()).unwrap_or(0);

                                    // Extract cache write tokens if present
                                    let cache_write_tokens = usage
                                        .get("cache_write_tokens")
                                        .and_then(|v| v.as_u64())
                                        .unwrap_or(0);

                                    if cache_write_tokens > 0 {
                                        tracing::debug!(
                                            cache_write_tokens = cache_write_tokens,
                                            "OpenAI Responses API cache write tokens"
                                        );
                                    }

                                    yield StreamEvent::Usage {
                                        input_tokens,
                                        output_tokens,
                                    };
                                }

                                // A backend that folds the terminal state into
                                // `response.completed` still reports it on
                                // `response.status`; read it so a failed or cut
                                // reply is not presented as a clean stop.
                                let status = responses_status(&event);
                                if status == Some("failed") {
                                    yield StreamEvent::Error {
                                        message: responses_error_message(&event).unwrap_or_else(|| {
                                            "the provider reported the response as failed"
                                                .to_string()
                                        }),
                                    };
                                    return;
                                }
                                let reason = if status == Some("incomplete") {
                                    tracing::warn!(
                                        provider,
                                        reason = responses_incomplete_reason(&event),
                                        "Responses API response incomplete"
                                    );
                                    if responses_incomplete_without_processing(&event) {
                                        yield StreamEvent::Error {
                                            message: refusal_message(&event),
                                        };
                                        return;
                                    }
                                    responses_incomplete_finish_reason(&event)
                                } else {
                                    FinishReason::Stop
                                };
                                yield StreamEvent::Finish { reason };
                            }
                            // The reply was cut short by the provider (for
                            // example `max_output_tokens` spent while
                            // reasoning). Ignoring this frame made the stream
                            // end silently, so the turn was reported as an
                            // unexplained truncation with an empty reply.
                            "response.incomplete" => {
                                tracing::warn!(
                                    provider,
                                    reason = responses_incomplete_reason(&event),
                                    "Responses API response incomplete"
                                );
                                if responses_incomplete_without_processing(&event) {
                                    yield StreamEvent::Error {
                                        message: refusal_message(&event),
                                    };
                                    return;
                                }
                                // A cut reply still reports the tokens it used;
                                // yield them like the completed arm so the
                                // session's input-token anchor is not left stale.
                                if let Some((input_tokens, output_tokens)) =
                                    responses_usage(&event)
                                {
                                    yield StreamEvent::Usage {
                                        input_tokens,
                                        output_tokens,
                                    };
                                }
                                yield StreamEvent::Finish {
                                    reason: responses_incomplete_finish_reason(&event),
                                };
                                return;
                            }
                            "response.failed" => {
                                let message = responses_error_message(&event).unwrap_or_else(|| {
                                    "the provider reported the response as failed".to_string()
                                });
                                tracing::warn!(
                                    provider,
                                    error = %message,
                                    "Responses API response failed"
                                );
                                yield StreamEvent::Error { message };
                                return;
                            }
                            "error" => {
                                if let Some(message) = responses_error_message(&event) {
                                    yield StreamEvent::Error { message };
                                } else {
                                    tracing::warn!(
                                        provider,
                                        "Responses API error frame carried no message"
                                    );
                                }
                            }
                            _ => {
                                tracing::debug!(event_type = %event_type, "Unknown Responses API event type");
                            }
                        }
                    }
                }
            }
        })
    }
}

#[async_trait::async_trait]
impl LlmClient for ResponsesApiClient {
    async fn chat(
        &self,
        request: ChatRequest,
    ) -> anyhow::Result<Pin<Box<dyn futures::Stream<Item = StreamEvent> + Send>>> {
        let url = format!("{}/responses", self.base_url);
        let body = self.build_request_body(&request)?;
        trace::record_body(&request, &body);

        tracing::debug!(
            url = %url,
            model = %request.model,
            "Sending OpenAI Responses API request"
        );

        // RETRY POLICY (ANTIPAT 3.4): the `/responses` POST is a billed
        // completion request, so it is sent exactly once. The previous bespoke
        // 409 retry loop (up to 3 sends) risked double-billing the same
        // completion; a 409 Conflict is surfaced to the caller as a
        // stream-level error (which already includes remediation text) instead
        // of being retried automatically.
        let response = self
            .http_client
            .post(&url)
            .bearer_auth(&self.api_key)
            .header("Content-Type", "application/json")
            .json(&body)
            .send()
            .await
            .context("Failed to send Responses API request")?;

        // Success - parse the stream (409 and other non-success statuses are
        // turned into `StreamEvent::Error` inside `parse_sse_stream`).
        Ok(self.parse_sse_stream(response))
    }
}

/// Build the request body for the OpenAI Responses API.
///
/// Shared by `ResponsesApiClient` and the OpenAI account Codex client so both
/// encode messages and tools through [`OPENAI_RESPONSES`] (FR-003, FR-006).
///
/// # Errors
///
/// Returns `Err(CodemasonError::WireLoss)` when the history contains a
/// construct the Responses input list has no slot for (FR-018; an unknown
/// message role).
pub(crate) fn build_responses_request_body(
    request: &ChatRequest,
) -> Result<Value, codemason_types::CodemasonError> {
    // Map thinking config to reasoning effort
    let reasoning_effort = request
        .thinking
        .as_ref()
        .map(|t| match t.level {
            ThinkingLevel::Low => "low",
            ThinkingLevel::Medium => "medium",
            ThinkingLevel::High => "high",
            ThinkingLevel::Auto => "medium",
            ThinkingLevel::Off => "none",
        })
        .unwrap_or("medium");

    let input_array = encode_messages_fallible(
        OPENAI_RESPONSES,
        &request.messages,
        &MessageContext::default(),
    )?;

    // The tool array comes from the one shared encoder (FR-003): the
    // Responses API takes the flattened function shape, so the payload is
    // the same inner array the chat family assigns, only differently shaped.
    let tools = if request.tools.is_empty() {
        None
    } else {
        Some(cached_tools(ToolFormat::OpenAiResponses, &request.tools).responses_tools_array())
    };

    let mut body = json!({
        "model": request.model,
        "input": input_array,
        "reasoning": {
            "effort": reasoning_effort,
        },
        "stream": true,
    });

    // An empty list stays absent rather than becoming `"tools":[]`, which some
    // Responses deployments reject.
    if let Some(tools) = tools {
        body[ToolFormat::OpenAiResponses.body_key()] = tools;
    }

    if let Some(max_tokens) = request.max_tokens {
        body["max_output_tokens"] = Value::Number(max_tokens.into());
    }

    // `temperature` and `top_p` are deliberately not forwarded. Every request
    // here is a reasoning request (`reasoning.effort` above) and the Responses
    // reasoning models reject sampling parameters with HTTP 400, the ChatGPT
    // Codex backend answering `{"detail":"Unsupported parameter: temperature"}`.
    // The compaction summary request asks for a temperature, so forwarding it
    // broke context compression on the OpenAI Account provider.

    // Include system prompt as instructions if present
    if let Some(system) = &request.system {
        body["instructions"] = Value::String(system.to_string());
    }

    // Add reasoning mode if specified in options
    if let Some(mode) = request
        .options
        .get("reasoning_mode")
        .and_then(|v| v.as_str())
    {
        body["reasoning"]["mode"] = Value::String(mode.to_string());
    }

    // Add reasoning context if specified
    if let Some(context) = request
        .options
        .get("reasoning_context")
        .and_then(|v| v.as_str())
    {
        body["reasoning"]["context"] = Value::String(context.to_string());
    }

    // Add previous_response_id if present for conversation continuity
    if let Some(prev_id) = request
        .options
        .get("previous_response_id")
        .and_then(|v| v.as_str())
    {
        body["previous_response_id"] = Value::String(prev_id.to_string());
    }

    Ok(body)
}

/// The `response.status` of a terminal Responses frame (`response.completed`
/// carries `failed` or `incomplete` there when the reply did not finish).
fn responses_status(event: &Value) -> Option<&str> {
    event
        .get("response")
        .and_then(|response| response.get("status"))
        .and_then(Value::as_str)
}

/// The call id a Responses function-call frame belongs to.
///
/// `response.output_item.added` announces an item by `item.id` (`fc_...`) and
/// names the call `item.call_id` (`call_...`); the argument delta and done
/// frames reference only `item_id` on the Responses wire. Resolve that back to
/// the call id the agent loop keyed the pending call by, so a delta is not
/// dropped and the tool call does not reach the loop with empty arguments.
fn responses_call_id(event: &Value, item_ids: &HashMap<String, String>) -> Option<String> {
    // Resolve through the item map first: a start frame was keyed by the id
    // `output_item.added` named (its `call_id`, else its `item.id`), so every
    // later frame that names the item - with or without its own `call_id` -
    // agrees with the id the loop opened.
    if let Some(item_id) = event.get("item_id").and_then(Value::as_str)
        && let Some(call_id) = item_ids.get(item_id)
    {
        return Some(call_id.clone());
    }
    if let Some(call_id) = event.get("call_id").and_then(Value::as_str) {
        return Some(call_id.to_string());
    }
    event
        .get("item_id")
        .and_then(Value::as_str)
        .map(str::to_string)
}

/// The `(input_tokens, output_tokens)` a terminal Responses frame reports, when
/// both are present.
fn responses_usage(event: &Value) -> Option<(u64, u64)> {
    let usage = event.get("response")?.get("usage")?;
    Some((
        usage.get("input_tokens").and_then(Value::as_u64)?,
        usage.get("output_tokens").and_then(Value::as_u64)?,
    ))
}

/// The argument text a done frame still has to contribute, given the deltas
/// already yielded for its call.
///
/// * no delta seen (or only empty ones): the whole `complete` string;
/// * the deltas are a prefix of it: only the missing suffix;
/// * the deltas disagree with it: nothing, because whatever is already
///   accumulated is what the call keeps.
fn missing_arguments(seen: Option<&str>, complete: &str) -> Option<String> {
    if complete.is_empty() {
        return None;
    }
    match seen {
        None | Some("") => Some(complete.to_string()),
        Some(seen) => complete
            .strip_prefix(seen)
            .filter(|rest| !rest.is_empty())
            .map(str::to_string),
    }
}

/// The human-readable message of a Responses error frame, which arrives as
/// `{"error": {"message": ...}}`, under the response object of a
/// `response.failed` / `response.completed` frame
/// (`{"response": {"error": {"message": ...}}}`), or flat on the frame
/// (`{"message": ...}`). Dropping a frame whose shape was not matched made the
/// stream end silently, which the session loop reports as an unexplained
/// truncation.
fn responses_error_message(event: &Value) -> Option<String> {
    /// The message, code or string body of one error object.
    fn from_error(error: &Value) -> Option<String> {
        error
            .get("message")
            .and_then(Value::as_str)
            .or_else(|| error.get("code").and_then(Value::as_str))
            .or_else(|| error.as_str())
            .map(str::to_string)
    }
    event
        .get("error")
        .and_then(from_error)
        .or_else(|| {
            event
                .get("response")
                .and_then(|response| response.get("error"))
                .and_then(from_error)
        })
        .or_else(|| {
            event
                .get("message")
                .and_then(Value::as_str)
                .map(str::to_string)
        })
}

/// The `incomplete_details.reason` of a `response.incomplete` frame (for
/// example `max_output_tokens` or `content_filter`), for the log line.
fn responses_incomplete_reason(event: &Value) -> &str {
    event
        .get("response")
        .and_then(|response| response.get("incomplete_details"))
        .and_then(|details| details.get("reason"))
        .and_then(Value::as_str)
        .unwrap_or("unknown")
}

/// The finish reason an incomplete response reports.
///
/// A `content_filter` cut is a content filter; every other reason (for example
/// `max_output_tokens` spent while reasoning) is reported as a length cut, so
/// the session loop warns about an incomplete reply instead of presenting it
/// as a clean stop.
fn responses_incomplete_finish_reason(event: &Value) -> FinishReason {
    match responses_incomplete_reason(event) {
        "content_filter" => FinishReason::ContentFilter,
        _ => FinishReason::Length,
    }
}

/// Whether an incomplete terminal was **refused before any work was done**.
///
/// The ChatGPT Codex backend answers a request it declines to process with
/// HTTP 200 and a terminal `response.incomplete` whose every usage counter is
/// zero and whose `output` array is empty - the same shape an output-limit
/// truncation has, except a real truncation always reports non-zero usage (the
/// request was actually run). Reading the zeros is what tells the two apart: a
/// zero-usage incomplete is a rejection of the request (for example because it
/// carried too many tool definitions), not a cut reply.
fn responses_incomplete_without_processing(event: &Value) -> bool {
    let Some(response) = event.get("response") else {
        return false;
    };
    // No usage object at all (absent or null): nothing to tell the two apart,
    // keep the truncation reading.
    let Some(usage) = response.get("usage").and_then(Value::as_object) else {
        return false;
    };
    // Both counters must be present and zero: a missing or non-integer counter
    // is not evidence that the request was refused.
    let (Some(input_tokens), Some(output_tokens)) = (
        usage.get("input_tokens").and_then(Value::as_u64),
        usage.get("output_tokens").and_then(Value::as_u64),
    ) else {
        return false;
    };
    // An absent `output` array is not evidence either: only a present, empty
    // one counts as "the model produced nothing".
    let output_empty = response
        .get("output")
        .and_then(Value::as_array)
        .is_some_and(|items| items.is_empty());
    input_tokens == 0 && output_tokens == 0 && output_empty
}

/// The error message for a request the backend refused before processing it.
fn refusal_message(event: &Value) -> String {
    format!(
        "the provider refused the request before processing it (zero tokens used, incomplete \
         reason: {}). The request was rejected, not truncated: reduce its tool definitions or \
         prompt and try again",
        responses_incomplete_reason(event)
    )
}

/// Parse a Responses API SSE reply through the shared Responses decoder,
/// naming `provider` in its diagnostics.
pub(crate) fn parse_responses_sse_stream(
    response: reqwest::Response,
    provider: &'static str,
) -> Pin<Box<dyn futures::Stream<Item = StreamEvent> + Send>> {
    ResponsesApiClient::new("", "").parse_sse_stream_named(response, provider)
}

#[cfg(test)]
#[path = "../../tests/inline/openai_responses_tests.rs"]
mod tests;

//! Fast local token estimator and compaction trigger (FR-002, FR-003).
//!
//! This module is a Rust port of the estimation and trigger logic in
//! `~/Projects/opencode/packages/core/src/session/compaction.ts` and
//! `~/Projects/opencode/packages/core/src/util/token.ts`.
//!
//! # Estimator
//!
//! OpenCode estimates request token load with a single heuristic:
//!
//! ```ts
//! const CHARS_PER_TOKEN = 4
//! export const estimate = (input: string) => Math.max(0, Math.round(input.length / CHARS_PER_TOKEN))
//! ```
//!
//! applied to `JSON.stringify({ system, messages, tools })`. The Rust port
//! mirrors that: [`estimate_text_tokens`] divides character length by 4, and
//! [`estimate_request_tokens`] sums the serialised byte size of the system
//! prompt, every chat message, and every tool definition, then divides by 4.
//! The byte-summation avoids allocating one giant JSON string on every step
//! while staying within a few percent of the `JSON.stringify` result.
//!
//! # Trigger (FR-003)
//!
//! Compaction fires when the *effective* request token count exceeds a
//! threshold. Two trigger models are supported:
//!
//! * **Percentage (recommended)** - when `CompactionConfig::threshold` is set
//!   (e.g. `0.8` for 80%), the threshold is `context_window * threshold`, taken
//!   literally.
//! * **Buffer** - when `threshold` is `None`, the threshold is
//!   `context_window - max(output_tokens, context_window * buffer_fraction)`,
//!   raised to at least 70 % of the window.
//!
//! The effective count prefers the provider-reported `input_tokens` from the
//! previous turn when available (FR-002), falling back to the local estimate on
//! the first request of a session or whenever the provider omits usage data.
//! Once a provider count exists, growth since that request is added to it; the
//! local estimate is never substituted for it, because it charges every tool
//! definition and would otherwise fire the trigger while the usage the user is
//! shown sits well below the threshold.
//!
//! When the trigger fires the runner is expected to emit a compaction-started
//! event (see [`publish_compaction_started`]) and invoke the summarisation
//! pipeline. The actual summarisation runner is implemented in a later task;
//! this module provides only the estimator, the trigger decision, and the
//! event-emission helper.

use codemason_types::event::{Event, EventBus};
use codemason_types::llm::{ChatContent, ChatMessage, ChatRequest, ContentPart, ToolDefinition};

use codemason_config::compaction::CompactionConfig;

use crate::session::history::TOOL_DEFINITION_OVERHEAD_BYTES;

/// Characters per token for the estimation fallback.
///
/// Matches OpenCode's `Token.CHARS_PER_TOKEN`.
pub const CHARS_PER_TOKEN: usize = 4;

/// Per-message token overhead (approximation for role + JSON wrapper metadata).
///
/// OpenCode folds this into the `JSON.stringify` envelope; we add it explicitly
/// because [`estimate_request_tokens`] sums component byte lengths rather than
/// materialising the full JSON string.
pub const MESSAGE_OVERHEAD_TOKENS: usize = 10;

/// Minimum fraction of the context window that must be filled before the
/// *buffer* trigger model is allowed to fire.
///
/// This floor prevents compaction from running on every small prompt when the
/// derived buffer would otherwise trigger at a very low usage level. It applies
/// only when `CompactionConfig::threshold` is `None`: an explicitly configured
/// `threshold` is the user's trigger point and is honoured exactly. Emergency
/// overflow compaction is not subject to this floor.
pub const MIN_COMPACTION_THRESHOLD_FRACTION: f64 = 0.7;

/// Rough token cost attributed to an image content part for vision models.
pub const IMAGE_TOKEN_ESTIMATE: usize = 1_000;

/// Estimate the token count of an arbitrary piece of text.
///
/// `round(text.len() / CHARS_PER_TOKEN)`, clamped at zero. This is the Rust
/// equivalent of OpenCode's `Token.estimate`.
#[must_use]
pub fn estimate_text_tokens(text: &str) -> usize {
    let chars = text.len();
    if chars == 0 {
        return 0;
    }
    (chars + CHARS_PER_TOKEN / 2) / CHARS_PER_TOKEN
}

/// Estimate the serialised byte length of a JSON value without allocating the
/// full document.
///
/// `value.to_string()` materialises the entire JSON document just to count its
/// length; the compaction estimator only needs the byte count. This visitor
/// walks the value recursively and computes the exact number of bytes the
/// serde_json compact serializer would produce (no whitespace, standard
/// escapes). The cost is O(nodes) instead of O(bytes + one large String).
fn json_serialized_len(value: &serde_json::Value) -> usize {
    match value {
        serde_json::Value::Null => 4,        // "null"
        serde_json::Value::Bool(true) => 4,  // "true"
        serde_json::Value::Bool(false) => 5, // "false"
        serde_json::Value::Number(n) => n.to_string().len(),
        serde_json::Value::String(s) => s.len() + 2, // open/close quotes
        serde_json::Value::Array(items) => {
            // '[' + ']' + item bytes + (n-1) commas
            let inner: usize = items.iter().map(json_serialized_len).sum();
            let commas = items.len().saturating_sub(1);
            2 + inner + commas
        }
        serde_json::Value::Object(map) => {
            // '{' + '}' + per-entry ("key":value) + (n-1) separators between
            // entries; each entry contributes its key length + 2 quotes + 1
            // colon.
            let pairs: usize = map
                .iter()
                .map(|(k, v)| k.len() + 3 + json_serialized_len(v))
                .sum();
            let commas = map.len().saturating_sub(1);
            2 + pairs + commas
        }
    }
}

/// Estimate the token count of a single [`ChatMessage`].
///
/// Sums the byte length of the role string and every content part (text, tool
/// use input, tool result content), divides by [`CHARS_PER_TOKEN`], and adds
/// [`MESSAGE_OVERHEAD_TOKENS`] for the JSON envelope.
///
/// An image part is charged [`IMAGE_TOKEN_ESTIMATE`] rather than the length of
/// its `data:` URI. A vision model is billed for the *pixels* it is shown, which
/// is roughly a thousand tokens for an ordinary screenshot, while the base64
/// payload that carries them is hundreds of kilobytes: charging the URI made one
/// attached screenshot estimate as ~166 000 tokens, so pre-send compaction fired
/// on the very first turn after `Alt+V` and summarised the conversation - and the
/// image with it - before the model ever saw it. The image is still *detected* by
/// its URI length (see [`message_shape`]); only its cost is per-image.
#[must_use]
pub fn estimate_message_tokens(message: &ChatMessage) -> usize {
    let mut bytes = message.role.len();
    let mut images = 0usize;
    match &message.content {
        ChatContent::Text(text) => bytes += text.len(),
        ChatContent::Parts(parts) => {
            for part in parts {
                match part {
                    ContentPart::Text { text } => bytes += text.len(),
                    ContentPart::ToolUse { id, name, input } => {
                        bytes += id.len() + name.len() + json_serialized_len(input);
                    }
                    ContentPart::ToolResult {
                        tool_use_id,
                        content,
                        ..
                    } => bytes += tool_use_id.len() + content.len(),
                    ContentPart::ImageUrl { .. } => images += 1,
                    ContentPart::Reasoning { text, .. } => bytes += text.len(),
                }
            }
        }
    }
    estimate_text_tokens_from_bytes(bytes)
        + MESSAGE_OVERHEAD_TOKENS
        + images.saturating_mul(IMAGE_TOKEN_ESTIMATE)
}

/// Estimate the token cost of a slice of tool definitions.
///
/// Each definition contributes its name, description, and serialised JSON
/// schema (`parameters`). This mirrors the tool-size term in
/// [`crate::session::history::estimate_request_bytes`].
#[must_use]
pub fn estimate_tool_tokens(tools: &[ToolDefinition]) -> usize {
    let bytes: usize = tools
        .iter()
        .map(|t| {
            t.name.len()
                + t.description.len()
                + json_serialized_len(&t.parameters)
                + TOOL_DEFINITION_OVERHEAD_BYTES
        })
        .sum();
    estimate_text_tokens_from_bytes(bytes)
}

/// Estimate the total request token load for an LLM call.
///
/// Adds the system prompt, every chat message, and every tool definition.
/// This is the Rust equivalent of OpenCode's
/// `Token.estimate(JSON.stringify({ system, messages, tools }))`.
///
/// # Arguments
///
/// * `system` - optional system prompt text.
/// * `messages` - provider-facing chat history.
/// * `tools` - tool definitions included in the request.
#[must_use]
pub fn estimate_request_tokens(
    system: Option<&str>,
    messages: &[ChatMessage],
    tools: &[ToolDefinition],
) -> usize {
    FULL_ESTIMATES.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
    let mut total = 0usize;
    if let Some(sys) = system {
        total += estimate_text_tokens(sys);
    }
    for message in messages {
        total += estimate_message_tokens(message);
    }
    total += estimate_tool_tokens(tools);
    total
}

/// How many times [`estimate_request_tokens`] has run in this process.
static FULL_ESTIMATES: std::sync::atomic::AtomicUsize = std::sync::atomic::AtomicUsize::new(0);

/// How many full (unmemoised) request estimates this process has run, so a
/// test can show an agent step uses [`RequestTokenTracker`] instead (AG3-13).
#[doc(hidden)]
#[must_use]
pub fn full_estimate_count() -> usize {
    FULL_ESTIMATES.load(std::sync::atomic::Ordering::Relaxed)
}

/// Estimate the request token load directly from a [`ChatRequest`].
#[must_use]
pub fn estimate_chat_request_tokens(request: &ChatRequest) -> usize {
    estimate_request_tokens(request.system.as_deref(), &request.messages, &request.tools)
}

/// PERF-036: an incrementally-maintained request-token tally.
///
/// The pre-send compaction check runs once per agent-loop step, but the
/// provider-reported input-token figure is unavailable on the first step of a
/// turn, so the local estimate re-sums the entire history plus every tool
/// definition on every step - O(history) per step and O(history^2) over a
/// session. This tracker memoises the estimated cost of each provider-facing
/// message by its position and folds in the system prompt and tool definitions,
/// so a step that appends one message recomputes only that message.
///
/// Correctness: the estimate returned always equals
/// [`estimate_request_tokens`] for the same inputs (see the unit test that
/// drives the tracker through append / in-place-edit / shrink sequences).
pub struct RequestTokenTracker {
    /// `(estimated_cost, message_shape)` per message, in list order. The shape
    /// is a cheap change detector: a message whose serialised byte length and
    /// image count are both unchanged keeps its previous cost.
    per_message: Vec<(usize, (usize, usize))>,
    /// Running total of the per-message costs.
    message_total: usize,
    /// Cached tool-definition token cost.
    tool_tokens: usize,
    /// `(tool count, caller byte hint)` the cached `tool_tokens` was built from.
    tool_key: Option<(usize, Option<u64>)>,
}

impl Default for RequestTokenTracker {
    fn default() -> Self {
        Self::new()
    }
}

impl RequestTokenTracker {
    /// Create an empty tracker.
    #[must_use]
    pub fn new() -> Self {
        Self {
            per_message: Vec::new(),
            message_total: 0,
            tool_tokens: 0,
            tool_key: None,
        }
    }

    /// Reset the per-message memo (used when compaction replaces the list).
    pub fn reset(&mut self) {
        self.per_message.clear();
        self.message_total = 0;
    }

    /// Estimate the request token load, recomputing only changed messages.
    ///
    /// `tool_bytes_hint` is the caller's cached tool-definition byte size
    /// (P-7 / PERF-014, tied to the tool-registry version); when the tool count
    /// and hint are unchanged the tool term is reused instead of re-serialising
    /// every schema.
    pub fn estimate(
        &mut self,
        system: Option<&str>,
        messages: &[ChatMessage],
        tools: &[ToolDefinition],
        tool_bytes_hint: Option<u64>,
    ) -> usize {
        // A shorter list means compaction replaced the history; drop the memo.
        if messages.len() < self.per_message.len() {
            self.reset();
        }
        for (i, msg) in messages.iter().enumerate() {
            let shape = message_shape(msg);
            match self.per_message.get_mut(i) {
                Some(entry) => {
                    if entry.1 == shape {
                        continue;
                    }
                    self.message_total -= entry.0;
                    let cost = estimate_message_tokens(msg);
                    *entry = (cost, shape);
                    self.message_total += cost;
                }
                None => {
                    let cost = estimate_message_tokens(msg);
                    self.per_message.push((cost, shape));
                    self.message_total += cost;
                }
            }
        }

        let tool_key = (tools.len(), tool_bytes_hint);
        if self.tool_key != Some(tool_key) {
            self.tool_tokens = estimate_tool_tokens(tools);
            self.tool_key = Some(tool_key);
        }

        let system_tokens = system.map_or(0, estimate_text_tokens);
        system_tokens + self.tool_tokens + self.message_total
    }
}

/// `(byte length, image count)` of a message's role + content, used as a cheap
/// change detector for [`RequestTokenTracker`].
///
/// The byte length matches the accounting in [`estimate_message_tokens`]. The
/// image count is part of the key because an image part costs a fixed
/// [`IMAGE_TOKEN_ESTIMATE`] whatever its URL length: swapping an image for
/// equal-length text, or two images for one of the same total length, leaves
/// the byte length unchanged while the cost changes.
fn message_shape(message: &ChatMessage) -> (usize, usize) {
    let mut bytes = message.role.len();
    let mut images = 0usize;
    match &message.content {
        ChatContent::Text(text) => bytes += text.len(),
        ChatContent::Parts(parts) => {
            for part in parts {
                match part {
                    ContentPart::Text { text } => bytes += text.len(),
                    ContentPart::ToolUse { id, name, input } => {
                        bytes += id.len() + name.len() + json_serialized_len(input);
                    }
                    ContentPart::ToolResult {
                        tool_use_id,
                        content,
                        ..
                    } => bytes += tool_use_id.len() + content.len(),
                    ContentPart::ImageUrl { url } => {
                        bytes += url.len();
                        images += 1;
                    }
                    ContentPart::Reasoning { text, .. } => bytes += text.len(),
                }
            }
        }
    }
    (bytes, images)
}

/// Convert a raw byte count into a token estimate using [`CHARS_PER_TOKEN`].
fn estimate_text_tokens_from_bytes(bytes: usize) -> usize {
    if bytes == 0 {
        return 0;
    }
    (bytes + CHARS_PER_TOKEN / 2) / CHARS_PER_TOKEN
}

/// Outcome of a compaction-trigger evaluation.
///
/// Returned by [`evaluate_trigger`]; carries both the decision and the
/// intermediate values so callers (and tests) can inspect why compaction did or
/// did not fire.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct TriggerDecision {
    /// `true` when compaction should run this turn.
    pub should_compact: bool,
    /// Local estimate of the request token load.
    pub estimated_tokens: usize,
    /// Token count actually used for the decision: the provider-reported
    /// `input_tokens` when available, otherwise [`Self::estimated_tokens`].
    pub effective_tokens: usize,
    /// Compaction threshold: `context_window * threshold` when the user
    /// configured a percentage, otherwise `context_window -
    /// max(output_tokens, buffer)`.
    pub threshold: usize,
}

/// Resolve the effective token count for compaction decisions (FR-002).
///
/// When the provider reported a non-zero `input_tokens` for the previous turn,
/// that value is preferred because it matches the provider's tokenizer exactly.
/// Otherwise the local [`estimate_request_tokens`] estimate is used.
#[must_use]
pub fn effective_request_tokens(estimated_tokens: usize, last_reported_input_tokens: u64) -> usize {
    if last_reported_input_tokens > 0 {
        last_reported_input_tokens as usize
    } else {
        estimated_tokens
    }
}

/// Bring a provider-reported input token count up to date for the next request.
///
/// The provider's `input_tokens` describes the *previous* request. Before the
/// next request the history has grown by the assistant reply and any tool
/// results, which the stale count does not include. This adds that growth,
/// measured with the local estimator, on top of the exact provider count.
///
/// # Arguments
///
/// * `reported_tokens` - provider-reported `input_tokens` of the last request
///   (`0` when unavailable).
/// * `anchor_estimate` - local estimate of that same last request, or `None`
///   when it is unknown (right after compaction replaced the history).
/// * `current_estimate` - local estimate of the request about to be sent.
///
/// # Returns
///
/// `reported_tokens + (current_estimate - anchor_estimate)` when the anchor is
/// known; otherwise `reported_tokens` alone, because the provider count is the
/// authority on how full the window actually is - the local estimator adds its
/// own per-tool and per-message overhead constants and charges the whole tool
/// catalog, so preferring it would let a session summarise itself while the
/// usage the user is shown sits well under the configured threshold. Only when
/// nothing has been reported yet does the local estimate decide.
#[must_use]
pub fn anchored_request_tokens(
    reported_tokens: u64,
    anchor_estimate: Option<usize>,
    current_estimate: usize,
) -> u64 {
    if reported_tokens == 0 {
        return current_estimate as u64;
    }
    match anchor_estimate {
        Some(anchor) => reported_tokens + current_estimate.saturating_sub(anchor) as u64,
        None => reported_tokens,
    }
}

/// Compute the compaction threshold (FR-003).
///
/// When `config.threshold` is set (a fraction such as `0.8` for 80%), the
/// threshold is `context_window * threshold` - the user-configured trigger
/// point, honoured exactly so `0.5` really means 50 %. Otherwise it falls back
/// to the buffer-based model
/// `context_window - max(output_tokens, context_window * buffer_fraction)`,
/// saturating at zero so a tiny context window never produces an underflow; in
/// that case the result is raised to at least
/// [`MIN_COMPACTION_THRESHOLD_FRACTION`] of the context window (70 %), so the
/// derived buffer never summarises a conversation that has barely filled the
/// window.
///
/// Emergency overflow compaction bypasses this function, so it is not affected
/// by the floor.
#[must_use]
pub fn compaction_threshold(
    context_window: usize,
    output_tokens: usize,
    buffer_fraction: f64,
    threshold: Option<f64>,
) -> usize {
    match threshold {
        // An explicit trigger point is the user's decision: honour it exactly.
        Some(frac) if (0.0..=1.0).contains(&frac) => {
            (((context_window as f64) * frac) as usize).min(context_window)
        }
        _ => {
            let buffer_tokens =
                ((context_window as f64) * buffer_fraction.clamp(0.0, 1.0)) as usize;
            let candidate = context_window.saturating_sub(output_tokens.max(buffer_tokens));
            let floor = ((context_window as f64) * MIN_COMPACTION_THRESHOLD_FRACTION) as usize;
            candidate.max(floor).min(context_window)
        }
    }
}

/// Evaluate whether compaction should fire for the upcoming LLM request.
///
/// Combines the local estimate, the provider-reported token count, and the
/// [`CompactionConfig`] buffer into a [`TriggerDecision`]. Returns
/// `should_compact = true` when the effective token count exceeds the
/// threshold.
///
/// # Arguments
///
/// * `config` - compaction configuration (supplies `buffer_fraction`).
/// * `estimated_tokens` - local [`estimate_request_tokens`] result.
/// * `last_reported_input_tokens` - provider-reported `input_tokens` from the
///   previous turn, or `0` if unavailable.
/// * `context_window` - the model's context window in tokens.
/// * `output_tokens` - max output tokens for the request (the
///   `max_tokens` / `output` limit).
#[must_use]
pub fn evaluate_trigger(
    config: &CompactionConfig,
    estimated_tokens: usize,
    last_reported_input_tokens: u64,
    context_window: usize,
    output_tokens: usize,
) -> TriggerDecision {
    let effective = effective_request_tokens(estimated_tokens, last_reported_input_tokens);
    let threshold = compaction_threshold(
        context_window,
        output_tokens,
        config.buffer,
        config.threshold,
    );
    TriggerDecision {
        should_compact: effective > threshold,
        estimated_tokens,
        effective_tokens: effective,
        threshold,
    }
}

/// Publish the compaction-started event for a session (FR-003).
///
/// Emits [`Event::CompressionStarted`] - the existing compaction-lifecycle
/// carrier event - with the supplied reason (`"auto"` for pre-send triggers,
/// `"overflow"` for emergency triggers). The summarisation pipeline itself is
/// invoked by the compaction runner (later task); this helper only signals that
/// compaction has begun so the TUI, SSE stream, and telemetry can react.
pub fn publish_compaction_started(event_bus: &EventBus, session_id: &str, reason: &str) {
    event_bus.publish(Event::CompressionStarted {
        session_id: session_id.to_string(),
        reason: reason.to_string(),
    });
}

#[cfg(test)]
#[path = "../../tests/inline/test_compaction_estimator.rs"]
mod tests;

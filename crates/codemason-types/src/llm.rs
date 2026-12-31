//! LLM request/response primitive types.
//!
//! This module is the canonical home for the provider-agnostic LLM
//! conversation types: [`ChatRequest`], [`ChatMessage`], [`ChatContent`],
//! [`ContentPart`], [`StreamEvent`], and [`ToolDefinition`].
//!
//! The streaming client trait (`LlmClient`) and provider implementations
//! live in `codemason-llm`; `codemason-llm::llm` re-exports the types defined here
//! so existing `use codemason_llm::llm::{...}` sites continue to resolve (see
//! `REMPLAN.md` M1 / T1.3 for the consolidation history).
//!
//! `codemason-types` owns these primitives because they are referenced by the
//! tool crates (`codemason-tools-core`, `codemason-tools-extended`,
//! `codemason-tools-vcs`) which depend on `codemason-types` but not on
//! `codemason-llm`. Keeping `ToolDefinition` here avoids a reverse dependency
//! from the tool crates to the provider crate.

use serde::{Deserialize, Serialize};
use serde_json::Value;
use std::collections::HashMap;
use std::sync::Arc;

use crate::event::FinishReason;

// Re-export FinishReason so LLM consumers can use it directly.
pub use crate::event::FinishReason as LlmFinishReason;

/// Events emitted by an LLM streaming response.
///
/// Each variant represents a discrete piece of the model's output as it is
/// generated, enabling incremental rendering and tool-call handling.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub enum StreamEvent {
    /// The model began a reasoning/thinking block.
    ReasoningStart,
    /// An incremental chunk of reasoning text.
    ReasoningDelta {
        /// The reasoning text fragment.
        text: String,
    },
    /// The model finished the reasoning block.
    ReasoningEnd,
    /// The provider's signature over the reasoning block it just streamed.
    ///
    /// Anthropic (and the Bedrock Anthropic shape) send the signature as a
    /// `signature_delta` *inside* the thinking block, after the thinking text,
    /// and require it to be echoed back with the block on the turn that answers
    /// a tool call. It is its own event rather than a field on
    /// [`Self::ReasoningEnd`] because the two arrive in separate frames under
    /// different `type` values, and it is not a [`Self::ReasoningDelta`] because
    /// a signature is not reasoning text: an agent that appended it to the
    /// reasoning buffer would show it to the user and lose it as a signature
    /// (FR-011).
    ReasoningSignature {
        /// The provider's opaque signature over the block.
        signature: String,
    },
    /// An incremental chunk of response text.
    TextDelta {
        /// The text fragment.
        text: String,
    },
    /// The model started a tool invocation.
    ToolCallStart {
        /// Unique identifier for this tool call.
        id: String,
        /// Name of the tool being invoked.
        name: String,
    },
    /// An incremental chunk of tool-call argument JSON.
    ToolCallDelta {
        /// Identifier of the tool call this delta belongs to.
        id: String,
        /// Partial JSON fragment of the tool arguments.
        args_json: String,
    },
    /// The model finished building a tool call.
    ToolCallEnd {
        /// Identifier of the completed tool call.
        id: String,
    },
    /// Token usage statistics for the request.
    Usage {
        /// Number of tokens in the prompt/input.
        input_tokens: u64,
        /// Number of tokens in the completion/output.
        output_tokens: u64,
    },
    /// Cached tokens and the provider's own charge for the request.
    ///
    /// Follows the [`Self::Usage`] it belongs to, and is only sent when the
    /// provider reported at least one of them. Zero and `None` mean not
    /// reported.
    UsageDetails {
        /// The part of the input tokens that was read from the prompt cache.
        cache_read_tokens: u64,
        /// The part of the input tokens that was written to the prompt cache.
        cache_write_tokens: u64,
        /// What the provider says it charged for the request, in USD.
        cost_usd: Option<f64>,
    },
    /// The model that answers, when it is not the one that was asked (Model
    /// Router).
    ///
    /// Comes first, together with the first event of the answer: a timeout for
    /// the first event still measures the model, not the router.
    ServedBy {
        /// Provider of the model that answers.
        provider_id: String,
        /// Model that answers, as its provider names it.
        model_id: String,
    },
    /// Rate-limit / quota information from response headers.
    RateLimit {
        /// Percentage of request quota consumed (0.0-100.0), if known.
        requests_used_pct: Option<f32>,
        /// Percentage of token quota consumed (0.0-100.0), if known.
        tokens_used_pct: Option<f32>,
    },
    /// An error reported by the provider.
    Error {
        /// Human-readable error description.
        message: String,
    },
    /// The stream has ended.
    Finish {
        /// Why the model stopped generating.
        reason: FinishReason,
    },
}

/// A request to an LLM chat-completion endpoint.
///
/// Groups the model identifier, conversation history, available tools, and
/// sampling parameters into a single payload.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ChatRequest {
    /// Model identifier (e.g. `"claude-sonnet-4-20250514"`).
    pub model: String,
    /// Ordered conversation history.
    pub messages: Arc<Vec<ChatMessage>>,
    /// Tools the model is allowed to invoke.
    #[serde(default)]
    pub tools: Arc<Vec<ToolDefinition>>,
    /// Sampling temperature (higher = more random).
    pub temperature: Option<f32>,
    /// Nucleus-sampling probability mass cutoff.
    pub top_p: Option<f32>,
    /// Maximum number of tokens to generate.
    pub max_tokens: Option<u32>,
    /// Optional system prompt prepended to the conversation.
    ///
    /// Held as `Arc<str>` (PERF-006) so the system prompt - which can run
    /// 5,000-20,000 characters - is built once per `process_user_message`
    /// and cheaply `Arc::clone`d on every step and every retry attempt
    /// instead of being deep-cloned as a `String`.  The on-wire JSON
    /// format is unchanged (still a plain string) thanks to
    /// `arc_str_serde`.
    #[serde(default, with = "optional_arc_str_serde")]
    pub system: Option<Arc<str>>,
    /// Arbitrary key-value options forwarded to the provider (e.g. thinking control).
    #[serde(default)]
    pub options: HashMap<String, Value>,
    /// Session ID for request tracing (used by providers like Copilot to avoid re-billing).
    #[serde(skip)]
    pub session_id: Option<String>,
    /// Unique request ID for this specific API call (for provider-side request tracking).
    #[serde(skip)]
    pub request_id: Option<String>,
    /// First-byte budget in seconds: how long a provider waits for the initial
    /// response before giving up. The agent loop sets it from
    /// `StreamConfig.initial_response_timeout_secs`; `None` uses the provider's
    /// `DEFAULT_STREAM_TIMEOUT_SECS`. The per-chunk stall guard is separate
    /// (`STREAM_CHUNK_IDLE_TIMEOUT_SECS`).
    #[serde(skip)]
    pub stream_timeout_secs: Option<u64>,
    /// Thinking/reasoning configuration for this request.
    /// Provider adapters use this to set provider-specific parameters
    /// (e.g. Anthropic `thinking.*`, `OpenAI` `reasoning_effort`).
    /// Falls back to legacy `options["thinking"]` if not set.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub thinking: Option<crate::ThinkingConfig>,
}

/// A single message in a chat conversation.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ChatMessage {
    /// The speaker role (e.g. `"user"`, `"assistant"`, `"tool"`).
    pub role: String,
    /// The message body.
    pub content: ChatContent,
}

impl ChatMessage {
    /// Whether the message has the result of a tool call. Such a message is no
    /// prompt of the user, whatever else stands beside the results.
    #[must_use]
    pub fn has_tool_result(&self) -> bool {
        let ChatContent::Parts(parts) = &self.content else {
            return false;
        };
        parts
            .iter()
            .any(|part| matches!(part, ContentPart::ToolResult { .. }))
    }
}

/// `messages` for a model that takes no pictures: a text stands in place of each
/// picture beside a tool result. A picture that the user attached stays, so that
/// the provider can say what is wrong with it.
///
/// # Returns
///
/// `None` when no tool result has a picture.
#[must_use]
pub fn without_tool_images(messages: &[ChatMessage]) -> Option<Vec<ChatMessage>> {
    let is_image = |part: &ContentPart| matches!(part, ContentPart::ImageUrl { .. });
    let has_image = |message: &ChatMessage| {
        matches!(&message.content, ChatContent::Parts(parts) if parts.iter().any(is_image))
            && message.has_tool_result()
    };
    if !messages.iter().any(has_image) {
        return None;
    }
    let mut messages = messages.to_vec();
    for message in messages.iter_mut().filter(|message| has_image(message)) {
        if let ChatContent::Parts(parts) = &mut message.content {
            for part in parts.iter_mut().filter(|part| is_image(part)) {
                *part = ContentPart::Text {
                    text: "[picture not sent: this model takes no pictures]".to_string(),
                };
            }
        }
    }
    Some(messages)
}

/// The content payload of a [`ChatMessage`].
///
/// Can be either a plain text string or a sequence of structured
/// [`ContentPart`]s (e.g. text interleaved with tool calls/results).
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(untagged)]
pub enum ChatContent {
    /// Plain text content.
    Text(String),
    /// A sequence of structured content parts.
    Parts(Vec<ContentPart>),
}

/// A typed content block within a [`ChatMessage`].
///
/// Variants cover plain text, tool invocations, tool results, and images.
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(tag = "type", rename_all = "snake_case")]
pub enum ContentPart {
    /// A plain-text content block.
    Text {
        /// The text content.
        text: String,
    },
    /// A tool invocation issued by the model.
    ToolUse {
        /// Unique identifier for this tool call.
        id: String,
        /// Name of the tool to invoke.
        name: String,
        /// JSON input arguments for the tool.
        ///
        /// Deliberately `Value`, not a typed struct - see
        /// `specs/uniformtools/T-025-TYPED-ARGS-DECISION.md`. This part is
        /// replayed to the provider on every subsequent step (FR-006, FR-018),
        /// so the payload must round-trip unchanged; a struct with a fixed
        /// field set would drop any key the provider sent that the struct does
        /// not model, and the model's next turn would see a different call than
        /// the one it made.
        input: Value,
    },
    /// The result returned from a tool execution.
    ToolResult {
        /// Identifier of the tool call this result answers.
        tool_use_id: String,
        /// The tool's output as a string.  Held as `Arc<str>` (FR-013)
        /// to avoid the per-step `String::clone()` previously paid on
        /// every tool call result.
        #[serde(with = "arc_str_serde")]
        content: Arc<str>,
        /// Whether the call failed (FR-014).
        ///
        /// Derived from the record's `ToolCallStatus` at the one history
        /// construction site, never guessed from the content. A profile that
        /// declares `supports_is_error` sends it natively; every other profile's
        /// encoder prefixes the content with `ERROR: ` instead.
        ///
        /// The field defaults to `false` on deserialisation so a persisted
        /// session or a fixture written before the flag existed keeps its
        /// prior meaning (a result with no recorded error).
        #[serde(default)]
        is_error: bool,
    },
    /// An image specified as a URL or `data:` URI.
    ImageUrl {
        /// The image URL or `data:image/png;base64,...` data URI.
        url: String,
    },
    /// Model reasoning (extended thinking) recorded for replay (FR-011).
    ///
    /// Anthropic's extended thinking requires the signed thinking block that
    /// accompanied a tool call to be echoed back on the turn that answers it,
    /// so history records the block and a profile whose `echo_reasoning` is
    /// `true` (T-018) re-emits it. Every other profile's encoder skips the
    /// part, matching the history converter's longstanding behaviour of not
    /// forwarding reasoning.
    Reasoning {
        /// The reasoning text.
        text: String,
        /// The provider's signature over the block, when it supplies one
        /// (Anthropic's `signature`); echoed with the replayed block so the
        /// provider can verify it originated the reasoning.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        signature: Option<String>,
    },
}

/// Schema describing a tool that the LLM may invoke.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ToolDefinition {
    /// The tool's unique name.
    pub name: String,
    /// Human-readable description of what the tool does.
    pub description: String,
    /// JSON Schema describing the tool's accepted parameters.
    ///
    /// Deliberately `Value`, not a typed JSON Schema struct - see
    /// `specs/uniformtools/T-025-TYPED-ARGS-DECISION.md`. The field is
    /// forwarded, not interpreted: in-tree tools hand-write schema literals
    /// (155 uses of `additionalProperties`, 44 of `enum`, and further
    /// `items`/`format`/`default`/`pattern`/`minimum`/`maximum`), and MCP
    /// servers and plugins supply arbitrary JSON Schema codemason cannot enumerate
    /// (`$ref`, `oneOf`/`anyOf`, `if`/`then`/`else`, `patternProperties`,
    /// vendor extensions). A typed subset would either drop keywords the model
    /// is told about, or need a schema crate - which NFR-002 forbids. FR-003
    /// additionally needs the encoded bytes to be identical on a cache hit and
    /// a miss, which only a faithful pass-through can guarantee.
    pub parameters: Value,
}

/// Serde adapter for `Arc<str>` so the JSON wire format is unchanged
/// (still a plain string) but the in-memory representation is
/// reference-counted and cheaply cloneable.
mod arc_str_serde {
    use serde::{Deserialize, Deserializer, Serializer};
    use std::sync::Arc;

    pub(super) fn serialize<S: Serializer>(value: &Arc<str>, ser: S) -> Result<S::Ok, S::Error> {
        ser.serialize_str(value)
    }

    pub(super) fn deserialize<'de, D: Deserializer<'de>>(de: D) -> Result<Arc<str>, D::Error> {
        let s = String::deserialize(de)?;
        Ok(Arc::from(s))
    }
}

/// Serde adapter for `Option<Arc<str>>` (PERF-006). On the wire this is a
/// plain nullable string - `null` or a JSON string - identical to the
/// legacy `Option<String>` representation. In memory the `Some` variant
/// carries an `Arc<str>` so the system prompt can be shared across
/// retry attempts without deep cloning.
mod optional_arc_str_serde {
    use serde::{Deserialize, Deserializer, Serializer};
    use std::sync::Arc;

    pub(super) fn serialize<S: Serializer>(
        value: &Option<Arc<str>>,
        ser: S,
    ) -> Result<S::Ok, S::Error> {
        match value {
            Some(arc) => ser.serialize_some(&**arc),
            None => ser.serialize_none(),
        }
    }

    pub(super) fn deserialize<'de, D: Deserializer<'de>>(
        de: D,
    ) -> Result<Option<Arc<str>>, D::Error> {
        let opt = Option::<String>::deserialize(de)?;
        Ok(opt.map(Arc::from))
    }
}

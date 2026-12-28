//! OpenCode-derived context-window compaction.
//!
//! This module contains the summarisation-based compaction runner.
//! It currently exposes:
//!
//! - [`estimator`] - fast local token estimator and compaction trigger
//!   (FR-002, FR-003).
//! - [`prompt`] - the summarisation prompt builder.
//! - [`serializer`] - the conversation serialiser that flattens history into
//!   the transcript fed to the summarisation prompt.
//! - [`runner`] - the compaction runner: selects recent turns, calls the LLM
//!   for a summary, and produces the replacement message list (FR-005,
//!   FR-007).
//! - [`convert`] - bidirectional `ChatMessage` <-> `Message` conversion used by
//!   the runner and the agent loop's pre-send / emergency-overflow paths.

pub mod convert;
pub mod estimator;
pub mod prompt;
pub mod runner;
pub mod serializer;

pub use estimator::{
    CHARS_PER_TOKEN, IMAGE_TOKEN_ESTIMATE, MAX_TOOL_DEFINITIONS, MESSAGE_OVERHEAD_TOKENS,
    REQUEST_CHARS_PER_TOKEN, ToolBudgetFit, TriggerDecision, anchored_request_tokens,
    compaction_hold, compaction_threshold, effective_request_tokens, estimate_chat_request_tokens,
    estimate_history_message_tokens, estimate_message_tokens, estimate_request_fit_tokens,
    estimate_request_fit_tokens_with, estimate_request_tokens, estimate_text_tokens,
    estimate_tool_tokens, evaluate_trigger, fit_keep_to_limit, fit_mcp_tools_to_budget,
    publish_compaction_started, request_fit_chars_per_token, request_fit_max_tools,
    request_input_budget,
};
pub use prompt::build_prompt;
pub use runner::{
    CompactionOutcome, SelectedSplit, SummaryCutOff, build_compaction_message,
    build_summary_request, compact, compaction_prompt_cap, emergency_compact,
    resolve_compaction_model, select, summarize_via_client,
};
pub use serializer::{TOOL_OUTPUT_MAX_CHARS, serialize_message, serialize_messages, truncate};

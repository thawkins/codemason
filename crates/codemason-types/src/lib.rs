//! Core types and traits for codemason
//!
//! This crate provides the foundation types used across all codemason crates:
//! - Message and conversation types
//! - Error types
//! - ID generation
//! - Event bus
//! - LLM provider traits
//! - Resource management
//! - Utility functions
//! - Security guards (`guard`)
//! - Activity-log event schema and types
//! - Scheduled job types

#![deny(unsafe_code)]

pub mod activity;
/// The one wording table for Auto-fix trigger kinds.
pub mod autofix_text;
/// The caret of a one-line text value the App edits, and the edits it makes, so
/// every key-routed search box shares one editing implementation.
pub mod caret;
/// Broken-pipe-safe stdout/stderr output for CLI presentation surfaces.
pub mod cli_out;
/// What requests and turns cost, shared by every screen that shows it.
pub mod cost;
pub mod desk;
pub mod error;
pub mod event;
/// SEC-codemason-*-001 (SECTASKS MS-05 T-067/T-068): shared security guards.
pub mod guard;
pub mod html;
pub mod id;
pub mod llm;
/// Markdown table construction, so a report lines up in a Markdown window.
pub mod mdtable;
pub mod message;
pub mod panic_guard;
pub mod permission;
pub mod provider_auth;
/// How an `AskUserQuestion` request's default option is chosen (spec
/// `userquestion` FR-024).
pub mod question;
pub mod read_capped;
pub mod resource;
/// Secret-redaction helpers for scrubbing sensitive patterns from text.
pub mod sanitize;
/// SEC-codemason-types-001 (SECTASKS T-023): terminal-escape neutralisation.
pub mod sanitize_terminal;
pub mod schedule;
/// Scheduled jobs of the app and records of job runs.
pub mod scheduled;
pub mod startup;
pub mod stored_output;
pub mod strutil;
pub mod thinking;
/// The one decoder for accumulated tool-call argument text (spec
/// `uniformtools` FR-007).
pub mod tool_args;
/// The rule that keeps a dynamically sourced tool namespaced and refuses a
/// bridge whose surfaced name is a retired spelling (spec `uniformtools`
/// FR-032).
pub mod tool_bridge;
/// The FR-023 tool-rename table (spec `uniformtools`).
pub mod tool_rename;
pub mod trigger;
pub mod url_validation;

// Re-export commonly used types
pub use activity::{
    ACTIVITY_EVENT_SCHEMA_VERSION, ActivityEvent, BoundaryTarget, EventKind, Principal, RunStatus,
    TerminationReason,
};
pub use error::CodemasonError;
pub use event::{Event, EventBus};
pub use schedule::{
    DurationParseError, JOB_ID_MAX_LEN, ParsedSchedule, Schedule, ScheduleForm, ScheduleParseError,
    parse_duration, parse_schedule, valid_job_id,
};
// Shared security guards (SECTASKS MS-05): one implementation for the guard
// shapes each earlier milestone re-implemented per crate.
pub use guard::{
    MAX_IDENTIFIER_LEN, MAX_RETRY_AFTER, clamp_retry_after, contained_join, is_safe_operand,
    reject_option_like, validate_identifier, validate_relative_component,
};
pub use id::{EventId, MessageId, RunId, SessionId};
pub use llm::{
    ChatContent, ChatMessage, ChatRequest, ContentPart, LlmFinishReason, StreamEvent,
    ToolDefinition,
};
pub use message::{ImageData, Message, MessagePart, Role, ToolCallState, ToolCallStatus};
pub use permission::PermissionDecision;
pub use scheduled::{
    AppJob, JobSource, JobWork, JobWorkflow, RunOutcome, RunStanding, RunTrigger, ScheduledRun,
    WaitKind,
};
pub use startup::StartupTimings;
pub use thinking::{ThinkingConfig, ThinkingDisplay, ThinkingLevel};
// The decode-failure type the FR-008 refusal constructor takes (spec
// `uniformtools`), so a caller that names a refusal's argument needs only the
// crate root.
pub use tool_args::ToolArgDecodeError;
// The one default-option rule for an `AskUserQuestion` request (spec
// `userquestion` FR-024), so a caller naming a refusal's argument needs only
// the crate root.
pub use question::{
    RECOMMENDED_OPTION_WORD, clamp_option_index, recommended_option_index,
    resolve_default_option_index,
};
// Re-export string utilities for convenient access
pub use strutil::{
    floor_char_boundary, format_size, truncate_bytes, truncate_bytes_no_ellipsis, truncate_chars,
};
pub use trigger::{
    TriggerActionKind, TriggerEnvelope, TriggerFired, TriggerRule, TriggerRuleId,
    TriggerRuleStatus, TriggerSourceKind,
};

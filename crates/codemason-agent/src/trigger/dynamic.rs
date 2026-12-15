//! Dynamic trigger rule requests (spec `piegap` FR-002).
//!
//! - [`parse_trigger_request`] splits a request like "when build.done exists,
//!   run cargo test" into its condition and its action prompt.
//! - [`edge_envelope`] builds the [`TriggerEnvelope`] for one false-to-true
//!   edge of a rule's condition, for the [`TriggerRuntime`]'s dedup and cycle
//!   suppression.
//!
//! Rules are stored per session (`codemason_storage`), conditions are checked
//! by `super::condition`, and the app's trigger poller fires them.
//!
//! [`TriggerRuntime`]: super::runtime::TriggerRuntime

use codemason_types::trigger::{
    TriggerActionKind, TriggerEnvelope, TriggerRule, TriggerSourceKind,
};
use thiserror::Error;

/// Errors produced when reading a trigger request.
#[derive(Debug, Error)]
pub enum DynamicTriggerError {
    /// A trigger request or condition could not be parsed.
    #[error("failed to parse trigger request: {0}")]
    ParseFailed(String),
}

/// A parsed natural-language trigger request.
///
/// Produced by [`parse_trigger_request`], this holds the condition and action
/// extracted from a user request like "when $HOME/build.done exists, run cargo
/// test".
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ParsedTriggerRequest {
    /// The condition part (e.g., "$HOME/build.done exists").
    pub condition: String,
    /// The action part (e.g., "run cargo test").
    pub action: String,
}

/// Parses a natural-language trigger request into condition and action.
///
/// Supports the following patterns:
///
/// - `"when <condition>, <action>"` or `"when <condition> then <action>"`
/// - `"if <condition>, <action>"` or `"if <condition> then <action>"`
/// - `"<condition> -> <action>"`
///
/// If no delimiter is found, the entire input is treated as the condition
/// and the action is left empty (which will be rejected by the engine).
///
/// # Examples
///
/// ```
/// # use codemason_agent::trigger::dynamic::parse_trigger_request;
/// let parsed = parse_trigger_request("when build.done exists, run cargo test").unwrap();
/// assert_eq!(parsed.condition, "build.done exists");
/// assert_eq!(parsed.action, "run cargo test");
/// ```
pub fn parse_trigger_request(input: &str) -> Result<ParsedTriggerRequest, DynamicTriggerError> {
    let input = input.trim();

    // Strip a leading "when " or "if " keyword, in any case ("When ...").
    // Both keywords are ASCII, so a byte length is a char boundary.
    let body = ["when ", "if "]
        .into_iter()
        .find(|keyword| {
            input
                .get(..keyword.len())
                .is_some_and(|head| head.eq_ignore_ascii_case(keyword))
        })
        .map_or(input, |keyword| &input[keyword.len()..]);

    // Try comma delimiter first: "condition, action"
    if let Some(idx) = body.find(',') {
        let condition = body[..idx].trim().to_string();
        let action = body[idx + 1..].trim().to_string();
        if condition.is_empty() || action.is_empty() {
            return Err(DynamicTriggerError::ParseFailed(
                "condition or action is empty".to_string(),
            ));
        }
        return Ok(ParsedTriggerRequest { condition, action });
    }

    // Try " then " delimiter: "condition then action". ASCII case folding
    // keeps byte offsets, so `idx` is valid in `body` (full Unicode
    // lowercasing can change a character's length; AG-05).
    if let Some(idx) = body.to_ascii_lowercase().find(" then ") {
        let condition = body[..idx].trim().to_string();
        let action = body[idx + 5..].trim().to_string();
        if condition.is_empty() || action.is_empty() {
            return Err(DynamicTriggerError::ParseFailed(
                "condition or action is empty".to_string(),
            ));
        }
        return Ok(ParsedTriggerRequest { condition, action });
    }

    // Try " -> " delimiter: "condition -> action"
    if let Some(idx) = body.find(" -> ") {
        let condition = body[..idx].trim().to_string();
        let action = body[idx + 4..].trim().to_string();
        if condition.is_empty() || action.is_empty() {
            return Err(DynamicTriggerError::ParseFailed(
                "condition or action is empty".to_string(),
            ));
        }
        return Ok(ParsedTriggerRequest { condition, action });
    }

    // No delimiter found - treat entire input as condition, empty action.
    Err(DynamicTriggerError::ParseFailed(format!(
        "no condition/action delimiter found in: {input}"
    )))
}

/// The envelope for one false-to-true edge of a rule's condition.
///
/// The edge sequence number is part of the envelope's summary, and so of its
/// dedup hash: each edge of a repeating rule is a distinct event that dedup
/// and cycle suppression never cap, while the same edge submitted twice is
/// still dropped. Without it every envelope of a rule hashed alike and a
/// repeating rule stopped firing after `max_cycles` fires.
///
/// # Arguments
///
/// * `rule` - the rule whose condition turned true.
/// * `edge_seq` - the edge's sequence number (claimed in storage).
pub fn edge_envelope(rule: &TriggerRule, edge_seq: u64) -> TriggerEnvelope {
    TriggerEnvelope::new(
        TriggerSourceKind::Dynamic,
        rule.id.as_str(),
        format!("{}#{edge_seq}", rule.condition),
        &rule.action,
        TriggerActionKind::SubAgent,
        rule.promote_to_chat,
    )
}

#[cfg(test)]
#[path = "../../tests/inline/dynamic_tests.rs"]
mod tests;

//! The size limit for tool results in the message database.
//!
//! One result can hold megabytes, such as a page dump or a screenshot in base64,
//! and the database keeps it for as long as the session. The model gets no more
//! than 14 000 characters of it, so the database keeps the start and the end.
//! Depends on [`crate::message`] and [`crate::strutil`].

use std::borrow::Cow;

use serde_json::Value;

use crate::message::MessagePart;
use crate::strutil::floor_char_boundary;

/// The most bytes that one text of a tool result takes in the database.
pub const STORED_TEXT_MAX_BYTES: usize = 64 * 1024;

/// Tools whose results hold the reports of sub-agents. These are never cut,
/// neither in the database nor silently in a request.
pub const UNCUT_TOOLS: &[&str] = &["wait_agents", "list_agents"];

/// Bytes kept from the start: the 10 000 characters the model gets, at four
/// bytes each, and some more.
const HEAD_BYTES: usize = 48_000;
/// Bytes kept from the end: at least the 4 000 characters the model gets. With
/// the start and the note this stays below [`STORED_TEXT_MAX_BYTES`], so that a
/// text is cut only once, however often it is stored.
const TAIL_BYTES: usize = 16_400;

const NOTE_START: &str = "\n\n[... ";
const NOTE_END: &str = " chars not stored ...]\n\n";

/// The parts of a message as the database keeps them.
///
/// # Arguments
///
/// * `parts` - the parts of the message.
///
/// # Returns
///
/// `parts` itself when nothing is too long, else a copy in which each long text
/// in the output or the error of a tool call is cut to its start and end.
/// Everything else stays whole: what the user and the model wrote, the input of
/// a call, and reasoning, which some providers get back unchanged.
#[must_use]
pub fn parts_for_storage(parts: &[MessagePart]) -> Cow<'_, [MessagePart]> {
    if !parts.iter().any(is_too_long) {
        return Cow::Borrowed(parts);
    }
    let mut parts = parts.to_vec();
    for part in parts.iter_mut().filter(|part| is_too_long(part)) {
        if let MessagePart::ToolCall { state, .. } = part {
            if let Some(output) = &mut state.output {
                cut_value(output);
            }
            if let Some(error) = &mut state.error {
                cut_text(error);
            }
        }
    }
    Cow::Owned(parts)
}

/// The number of characters `text` had before it was cut for the database.
///
/// # Arguments
///
/// * `text` - a text of a tool result, cut or not.
///
/// # Returns
///
/// The length in characters, with those that were not stored.
#[must_use]
pub fn original_chars(text: &str) -> usize {
    let chars = text.chars().count();
    match note(text) {
        Some((omitted, note_len)) => chars - note_len + omitted,
        None => chars,
    }
}

/// The number in the note of a cut text, and the length of the note. Only the
/// place where [`cut_text`] puts it counts, as a tool can print the same words.
fn note(text: &str) -> Option<(usize, usize)> {
    if text.len() < HEAD_BYTES + TAIL_BYTES {
        return None;
    }
    // A cut before a wide character leaves up to three bytes less.
    (HEAD_BYTES - 3..=HEAD_BYTES).find_map(|at| {
        let rest = text.get(at..)?.strip_prefix(NOTE_START)?;
        let digits = &rest[..rest.find(NOTE_END)?];
        let omitted = digits.parse().ok()?;
        Some((omitted, NOTE_START.len() + digits.len() + NOTE_END.len()))
    })
}

fn is_too_long(part: &MessagePart) -> bool {
    match part {
        MessagePart::ToolCall { tool, state, .. } => {
            !UNCUT_TOOLS.contains(&tool.as_str())
                && (state.output.as_ref().is_some_and(has_long_text)
                    || (state.error.as_ref()).is_some_and(|e| e.len() > STORED_TEXT_MAX_BYTES))
        }
        MessagePart::Text { .. } | MessagePart::Reasoning { .. } | MessagePart::Image(_) => false,
    }
}

fn has_long_text(value: &Value) -> bool {
    match value {
        Value::String(text) => text.len() > STORED_TEXT_MAX_BYTES,
        Value::Array(items) => items.iter().any(has_long_text),
        Value::Object(fields) => fields.values().any(has_long_text),
        Value::Null | Value::Bool(_) | Value::Number(_) => false,
    }
}

fn cut_value(value: &mut Value) {
    match value {
        Value::String(text) => cut_text(text),
        Value::Array(items) => items.iter_mut().for_each(cut_value),
        Value::Object(fields) => fields.values_mut().for_each(cut_value),
        Value::Null | Value::Bool(_) | Value::Number(_) => {}
    }
}

fn cut_text(text: &mut String) {
    if text.len() <= STORED_TEXT_MAX_BYTES {
        return;
    }
    let head = floor_char_boundary(text, HEAD_BYTES);
    let tail = floor_char_boundary(text, text.len() - TAIL_BYTES);
    let omitted = text[head..tail].chars().count();
    text.replace_range(head..tail, &format!("{NOTE_START}{omitted}{NOTE_END}"));
}

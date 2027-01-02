//! The list of a For each step, and the output that the step leaves.
//!
//! Depends on `serde_json` and on [`crate::model`]. Items are data that an agent
//! or a command wrote: nothing here runs or expands them.

use serde::Serialize;
use serde_json::Value;

use crate::model::Exit;

/// Most bytes of an item that a command can get. Windows allows 32,767
/// characters for a variable with its name.
const MAX_ENV_BYTES: usize = 32_000;

/// Most characters of the output of one item in the output of the step.
const MAX_OUTPUT_CHARS: usize = 4_000;

/// What stands at the end of an output that was cut.
pub(crate) const CUT_OUTPUT: &str = "[output cut at 4000 characters]";

/// The line with which the `Bash` tool begins what a command wrote to stderr.
pub(crate) const STDERR: &str = "[stderr]";

/// Where the text of a list comes from.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ListSource {
    /// An input or the reply of an agent: the whole text, or one code fence.
    Text,
    /// A command: what the `Bash` tool returned. Only stdout counts.
    Command,
}

/// Why a list or an item cannot be used.
#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
pub enum ItemsError {
    /// The text is something else, or more than the list.
    #[error("the list is not a JSON array: {0}")]
    NotAList(String),
    /// A value that cannot be an item.
    #[error(
        "item {number} of the list is {found}; an item is a text, a number, true, false or an object"
    )]
    NotAnItem {
        /// Its place, from 1.
        number: usize,
        /// What it is.
        found: &'static str,
    },
    /// More items than the step allows.
    #[error("the list has {found} items, max_items is {most}")]
    TooMany {
        /// The items of the list.
        found: usize,
        /// `max_items` of the step.
        most: u32,
    },
    /// An environment value cannot hold this byte.
    #[error("the item holds a zero byte, which a command cannot get")]
    ZeroByte,
    /// Too long for an environment value.
    #[error("the item is too long for a command: {0} bytes, at most {MAX_ENV_BYTES}")]
    TooLong(usize),
}

/// The result of one item.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct ItemResult {
    /// The item as it is in the list.
    pub item: Value,
    /// How it ended.
    pub exit: Exit,
    /// What the agent or command wrote.
    pub output: String,
}

/// Read the list of a For each step.
///
/// # Arguments
///
/// * `text` - the text that `items` of the step stands for.
/// * `source` - what wrote it.
/// * `max_items` - the most items the step allows.
///
/// # Errors
///
/// [`ItemsError`] for text that is not exactly one JSON array, for `null` or an
/// array in it, and for too many items. A list that was cut off is not an array.
pub fn parse_items(
    text: &str,
    source: ListSource,
    max_items: u32,
) -> Result<Vec<Value>, ItemsError> {
    let (text, may_end_with_stderr) = match source {
        ListSource::Text => (inside_fence(text), false),
        ListSource::Command => (after_header(text), true),
    };
    let not_a_list = |why: &str| ItemsError::NotAList(why.to_owned());

    let mut values = serde_json::Deserializer::from_str(text).into_iter::<Value>();
    let items = match values.next() {
        Some(Ok(Value::Array(items))) => items,
        Some(Ok(_)) => return Err(not_a_list("it is another JSON value")),
        Some(Err(e)) => return Err(not_a_list(&e.to_string())),
        None => return Err(not_a_list("it is empty")),
    };
    let rest = text
        .get(values.byte_offset()..)
        .unwrap_or_default()
        .trim_start();
    if !(rest.is_empty() || may_end_with_stderr && rest.starts_with(STDERR)) {
        return Err(not_a_list("there is other text after it"));
    }

    for (at, item) in items.iter().enumerate() {
        let found = match item {
            Value::Null => "null",
            Value::Array(_) => "an array",
            Value::Bool(_) | Value::Number(_) | Value::String(_) | Value::Object(_) => continue,
        };
        let number = at + 1;
        return Err(ItemsError::NotAnItem { number, found });
    }
    if items.len() > usize::try_from(max_items).unwrap_or(usize::MAX) {
        let found = items.len();
        let most = max_items;
        return Err(ItemsError::TooMany { found, most });
    }
    Ok(items)
}

/// What is in the code fence that `text` consists of, or `text`.
pub(crate) fn inside_fence(text: &str) -> &str {
    let trimmed = text.trim();
    let inside = trimmed
        .strip_prefix("```")
        .and_then(|rest| rest.strip_suffix("```"))
        .and_then(|rest| rest.split_once('\n'))
        .filter(|(language, _)| {
            matches!(language.trim().to_ascii_lowercase().as_str(), "" | "json")
        });
    inside.map_or(trimmed, |(_, inside)| inside)
}

/// `text` without the lines with the exit code and the duration.
fn after_header(text: &str) -> &str {
    if !text.starts_with("Exit code: ") {
        return text;
    }
    text.split_once("\n\n").map_or("", |(_, output)| output)
}

/// An item as an agent or a command gets it: a text as it is, and anything else
/// as JSON.
pub fn item_text(item: &Value) -> String {
    match item {
        Value::String(text) => text.clone(),
        Value::Null | Value::Bool(_) | Value::Number(_) | Value::Array(_) | Value::Object(_) => {
            item.to_string()
        }
    }
}

/// Check that a command can get `item` in its environment.
///
/// # Errors
///
/// [`ItemsError::ZeroByte`] and [`ItemsError::TooLong`].
pub fn check_env(item: &str) -> Result<(), ItemsError> {
    if item.contains('\0') {
        return Err(ItemsError::ZeroByte);
    }
    if item.len() > MAX_ENV_BYTES {
        return Err(ItemsError::TooLong(item.len()));
    }
    Ok(())
}

/// The output of a For each step: a JSON array of `results` in their order, each
/// output cut to size.
///
/// # Errors
///
/// When a result cannot be written as JSON.
pub fn results_json(mut results: Vec<ItemResult>) -> serde_json::Result<String> {
    for result in &mut results {
        if let Some((end, _)) = result.output.char_indices().nth(MAX_OUTPUT_CHARS) {
            result.output.truncate(end);
            result.output.push('\n');
            result.output.push_str(CUT_OUTPUT);
        }
    }
    serde_json::to_string(&results)
}

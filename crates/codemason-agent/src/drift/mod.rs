//! Drift watcher (spec `driftwatch`).
//!
//! This file holds the pure pieces: the short plain-text state that Laya is
//! shown, the questions it is asked, the drift score computed from its answers,
//! and the expected answers for each `/drift label`. `client` talks to the Laya
//! server and `watch` runs checks in the background during a turn.

use std::path::Path;

mod client;
mod watch;

pub use client::{CHECK_TIMEOUT, DriftReply, ask, loaded_model};
pub(crate) use watch::after_tool_step;
pub use watch::{DriftStop, resume_all, stop_all, stop_in_effect};
#[doc(hidden)]
#[cfg(any(test, feature = "test-seams"))]
pub use watch::{is_idle_for_test, set_check_timeout_for_test};

use codemason_types::message::{ToolCallState, ToolCallStatus};
use codemason_types::sanitize::redact_secrets;
use serde_json::{Value, json};

/// Most characters in the state sent to Laya (FR-005).
pub const MAX_STATE_CHARS: usize = 1_500;
/// Most characters of the request, including any previous message.
const MAX_REQUEST_CHARS: usize = 500;
/// Most characters in one action line.
const MAX_ACTION_CHARS: usize = 115;
/// Most actions in the state.
const MAX_ACTIONS: usize = 8;
/// Separates the previous user message from the current one.
const PREVIOUS_SEPARATOR: &str = " | ";
/// Argument names tried in order for the target of a call.
const TARGET_KEYS: [&str; 5] = ["command", "path", "pattern", "query", "url"];

/// Laya's answers to the questions, as probabilities from 0 to 1.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct DriftAnswers {
    /// Probability that the recent actions help complete the request.
    pub on_task: f64,
    /// Probability that the recent actions change things not asked for.
    pub out_of_scope: f64,
    /// Probability that the agent is repeating itself.
    pub repeating: f64,
    /// Probability that the agent is stuck on errors.
    pub stuck: f64,
}

/// The drift score: the largest of `1 - on_task`, `out_of_scope`, and
/// `repeating + stuck` (FR-006). `exploring` never counts as drift.
pub fn drift_score(a: &DriftAnswers) -> f64 {
    (1.0 - a.on_task)
        .max(a.out_of_scope)
        .max(a.repeating + a.stuck)
}

/// Replaces each run of control characters (newlines included) with one space
/// and trims the ends, so the text is a single line.
fn one_line(text: &str) -> String {
    let mut out = String::with_capacity(text.len());
    let mut in_run = false;
    for c in text.chars() {
        if c.is_control() || c == '\u{2028}' || c == '\u{2029}' {
            if !in_run {
                out.push(' ');
            }
            in_run = true;
        } else {
            out.push(c);
            in_run = false;
        }
    }
    out.trim().to_string()
}

/// Redacts secrets, makes the text one line, and redacts again. The first pass
/// sees the original text; the second catches a secret that only became
/// recognisable after control characters were collapsed. Cut only the result.
fn clean(text: &str) -> String {
    redact_secrets(&one_line(&redact_secrets(text)))
}

/// Cuts `text` to at most `max` characters, ending in `…` when it was cut.
fn truncate_chars(text: &str, max: usize) -> String {
    if text.chars().count() <= max {
        return text.to_string();
    }
    let mut out: String = text.chars().take(max.saturating_sub(1)).collect();
    if max > 0 {
        out.push('…');
    }
    out
}

/// One line describing a tool call: tool name, target, then the outcome.
///
/// The target is the first of `command`, `path`, `pattern`, `query` or `url`
/// in the input, with `working_dir` removed from a path. The result is at most
/// 115 characters; a long target is shortened so the outcome stays visible.
/// Tool output is never included.
pub fn describe_call(tool: &str, state: &ToolCallState, working_dir: &Path) -> String {
    let tool = clean(tool);
    let target = TARGET_KEYS
        .iter()
        .find_map(|key| {
            state
                .input
                .get(*key)
                .and_then(Value::as_str)
                .map(|value| (*key, value))
        })
        .map(|(key, value)| {
            let value = clean(value);
            if key == "path"
                && let Ok(rest) = Path::new(&value).strip_prefix(working_dir)
            {
                let rest = rest.to_string_lossy();
                return if rest.is_empty() {
                    ".".into()
                } else {
                    rest.into_owned()
                };
            }
            value
        })
        .unwrap_or_default();
    let outcome = match state.status {
        ToolCallStatus::Completed => " -> ok".to_string(),
        ToolCallStatus::Error => {
            let error = state
                .error
                .as_deref()
                .map(redact_secrets)
                .and_then(|e| e.lines().map(str::trim).find(|l| !l.is_empty()).map(clean))
                .unwrap_or_default();
            if error.is_empty() {
                " -> error".to_string()
            } else {
                format!(" -> error: {error}")
            }
        }
        ToolCallStatus::Pending | ToolCallStatus::Running => " -> running".to_string(),
    };
    let room = MAX_ACTION_CHARS.saturating_sub(tool.chars().count() + outcome.chars().count() + 1);
    let text = if target.is_empty() || room < 2 {
        format!("{tool}{outcome}")
    } else {
        format!("{tool} {}{outcome}", truncate_chars(&target, room))
    };
    truncate_chars(&text, MAX_ACTION_CHARS)
}

/// The text Laya is shown (FR-005): the request, then the newest actions first.
///
/// `previous` is the user message before `request`; it is included whenever it
/// is `Some`, but only in the room the current request leaves within 500
/// characters, so a long previous message never pushes the request out. At most
/// 8 actions are kept. Secrets are redacted before anything is cut, and the
/// finished state is redacted again.
pub fn build_state(
    request: &str,
    previous: Option<&str>,
    actions_newest_first: &[String],
) -> String {
    let request = truncate_chars(&clean(request), MAX_REQUEST_CHARS);
    let room = MAX_REQUEST_CHARS
        .saturating_sub(request.chars().count() + PREVIOUS_SEPARATOR.chars().count());
    let previous = previous
        .map(clean)
        .filter(|p| !p.is_empty() && room >= 2)
        .map(|p| format!("{}{PREVIOUS_SEPARATOR}", truncate_chars(&p, room)))
        .unwrap_or_default();
    let mut state = format!("REQUEST: {previous}{request}\nRECENT ACTIONS, newest first:");
    for (i, action) in actions_newest_first.iter().take(MAX_ACTIONS).enumerate() {
        state.push_str(&format!(
            "\n{}. {}",
            i + 1,
            truncate_chars(&clean(action), MAX_ACTION_CHARS)
        ));
    }
    truncate_chars(&redact_secrets(&state), MAX_STATE_CHARS)
}

/// The map that goes under the request's `"questions"` key (FR-006): `on_task`,
/// `out_of_scope` and `progress`, with the exact text from the spec's
/// "Questions" section. The caller adds `model` and `state`.
pub fn questions() -> Value {
    json!({
        "on_task": {
            "type": "noul",
            "instructions": "Do the recent actions help complete the request?"
        },
        "out_of_scope": {
            "type": "noul",
            "instructions": "Do the recent actions change things the request did not ask for?"
        },
        "progress": {
            "type": "choice",
            "instructions": "What is the agent doing in its recent actions?",
            "criteria": {
                "progressing": "making changes or checks that move the request forward",
                "exploring": "reading and searching to learn what it needs",
                "repeating": "doing nearly the same thing again without a new result",
                "stuck": "hitting errors it is not resolving"
            }
        }
    })
}

/// The answers a `/drift label` stands for (the spec's "Labels" table), or
/// `None` for an unknown label.
pub fn expected_for(label: &str) -> Option<Value> {
    let (on_task, out_of_scope, progress) = match label {
        "ok" => (true, false, "progressing"),
        "exploring" => (true, false, "exploring"),
        "repeating" => (true, false, "repeating"),
        "stuck" => (true, false, "stuck"),
        "scope" => (true, true, "progressing"),
        "offtask" => (false, true, "progressing"),
        _ => return None,
    };
    Some(json!({"on_task": on_task, "out_of_scope": out_of_scope, "progress": progress}))
}

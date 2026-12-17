//! Drift watcher (spec `driftwatch`).
//!
//! This file holds the pure pieces: the short plain-text state that Laya is
//! shown, the questions it is asked, the drift score computed from its answers,
//! and the expected answers for each `/drift label`. `client` talks to the Laya
//! server and `watch` runs checks in the background during a turn.

use std::collections::HashSet;
use std::path::{MAIN_SEPARATOR, Path};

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
use codemason_types::strutil::truncate_chars;
use serde_json::{Value, json};

use crate::mcp::deck_sink::result_is_error;
use crate::session::loop_state::candidate_paths;

/// Most characters in the state sent to Laya (FR-005).
pub const MAX_STATE_CHARS: usize = 1_500;
/// Most characters of the request, including any previous message.
const MAX_REQUEST_CHARS: usize = 500;
/// Most characters in one action line.
const MAX_ACTION_CHARS: usize = 115;
/// Characters of the target that a long error message may not push out.
const MIN_TARGET_CHARS: usize = 40;
/// Most actions in the state.
const MAX_ACTIONS: usize = 8;
/// Separates the previous user message from the current one.
const PREVIOUS_SEPARATOR: &str = " | ";
/// The least room [`truncate_chars`] can keep to: its `...` alone takes three.
const MIN_CUT_CHARS: usize = 3;
/// Arguments that say what a call does better than a path would, tried in
/// order. A call with none of them is described by its paths.
const TEXT_KEYS: [&str; 7] = [
    "command", "code", "pattern", "query", "url", "task", "prompt",
];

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
/// `repeating + stuck`, at most 1 (FR-006). `exploring` never counts as drift.
pub fn drift_score(a: &DriftAnswers) -> f64 {
    (1.0 - a.on_task)
        .max(a.out_of_scope)
        .max(a.repeating + a.stuck)
        .min(1.0)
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

/// `path` without `working_dir`; `.` for the directory itself. Windows paths are
/// shown with `/`, so that one file reads the same whichever way a tool wrote it.
fn relative_path(path: &str, working_dir: &Path) -> String {
    let shown = match Path::new(path).strip_prefix(working_dir) {
        Ok(rest) if rest.as_os_str().is_empty() => ".".to_string(),
        Ok(rest) => rest.to_string_lossy().into_owned(),
        Err(_) => path.to_string(),
    };
    // Elsewhere `\` is an ordinary character in a file name.
    if cfg!(windows) {
        shown.replace('\\', "/")
    } else {
        shown
    }
}

/// `text` with `working_dir` removed from the start of every path in it.
fn without_dir(text: &str, working_dir: &Path) -> String {
    if working_dir.as_os_str().is_empty() {
        return text.to_string();
    }
    let dir = working_dir.display();
    text.replace(&format!("{dir}{MAIN_SEPARATOR}"), "")
        .replace(&format!("{dir}/"), "")
}

/// What a call acts on, and how many more paths it names beside that one.
fn call_target(tool: &str, input: &Value, working_dir: &Path) -> (String, usize) {
    let text = TEXT_KEYS
        .iter()
        .filter_map(|key| input.get(*key).and_then(Value::as_str))
        .find(|text| !text.trim().is_empty());
    if let Some(text) = text {
        return (clean(text), 0);
    }
    let mut paths = candidate_paths(tool, input);
    // `apply_patch` takes the base directory as `path`; it is not a target.
    if tool == "apply_patch"
        && paths.len() > 1
        && let Some(base) = input.get("path").and_then(Value::as_str)
    {
        paths.retain(|path| path != base);
    }
    let mut seen = HashSet::new();
    paths.retain(|path| seen.insert(path.clone()));
    let Some(first) = paths.first() else {
        return (String::new(), 0);
    };
    (relative_path(&clean(first), working_dir), paths.len() - 1)
}

/// The outcome of a call whose tool returned normally. Some tools do that and
/// report the failure in their output: a shell command by its exit code, a wait
/// by `timed_out`, a web or index tool by `error`, an MCP server by `is_error`
/// in the JSON reply that its tool's content is. Only the kind of failure is
/// given; the output itself is never shown.
fn completed_outcome(tool: &str, output: Option<&Value>) -> String {
    let Some(output) = output else {
        return " -> ok".to_string();
    };
    if let Some(code) = output.get("exit_code").and_then(Value::as_i64)
        && code != 0
    {
        return format!(" -> error: exit code {code}");
    }
    if output.get("timed_out").and_then(Value::as_bool) == Some(true) {
        return " -> error: timed out".to_string();
    }
    let reports_error = output
        .get("error")
        .and_then(Value::as_str)
        .is_some_and(|error| !error.is_empty());
    let mcp_error = tool.starts_with("mcp_")
        && output
            .get("content")
            .and_then(Value::as_str)
            .and_then(|reply| serde_json::from_str(reply).ok())
            .is_some_and(|reply: Value| result_is_error(&reply));
    if reports_error || mcp_error {
        " -> error".to_string()
    } else {
        " -> ok".to_string()
    }
}

/// One line describing a tool call: tool name, target, then the outcome.
///
/// The target is the command, search pattern, query, URL or agent task when the
/// call has one, and otherwise its first path with ` (+N more)` for the others.
/// `working_dir` is removed from a path. The result is at most 115 characters; a
/// long target is shortened so the outcome stays visible. Tool output is never
/// included.
pub fn describe_call(tool: &str, state: &ToolCallState, working_dir: &Path) -> String {
    let (target, more) = call_target(tool, &state.input, working_dir);
    let tool = clean(tool);
    let outcome = match state.status {
        ToolCallStatus::Completed => completed_outcome(&tool, state.output.as_ref()),
        ToolCallStatus::Error => {
            let error = state
                .error
                .as_deref()
                .map(|e| redact_secrets(&without_dir(e, working_dir)))
                .and_then(|e| e.lines().map(str::trim).find(|l| !l.is_empty()).map(clean))
                .unwrap_or_default();
            if error.is_empty() {
                " -> error".to_string()
            } else {
                let used = tool.chars().count() + target.chars().count().min(MIN_TARGET_CHARS) + 1;
                let room = MAX_ACTION_CHARS.saturating_sub(used).max(MIN_CUT_CHARS);
                truncate_chars(&format!(" -> error: {error}"), room)
            }
        }
        ToolCallStatus::Pending | ToolCallStatus::Running => " -> running".to_string(),
    };
    // Kept with the outcome, so that a long first path does not cut it off.
    let outcome = if more > 0 {
        format!(" (+{more} more){outcome}")
    } else {
        outcome
    };
    let room = MAX_ACTION_CHARS.saturating_sub(tool.chars().count() + outcome.chars().count() + 1);
    let text = if target.is_empty() || room < target.chars().count().min(MIN_CUT_CHARS) {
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
        .filter(|p| !p.is_empty() && room >= MIN_CUT_CHARS)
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

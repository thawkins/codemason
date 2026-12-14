//! Checkable trigger conditions (FR-002).
//!
//! A dynamic trigger rule's condition is one of three forms the poller can
//! check without a model call:
//!
//! - `<path> exists` - the path exists;
//! - `<path> changes` - the path's modification time or size differs from
//!   the previous check (the first check only records the baseline);
//! - `command <cmd> succeeds` - the shell command exits 0 within
//!   [`COMMAND_TIMEOUT`].
//!
//! A command condition runs only when the bash permission rules already
//! allow it: rules fire with nobody watching, so a command that would need
//! approval evaluates false instead of prompting. It passes the same
//! validation as the bash tool (`validate_shell_command`) and is killed,
//! with everything it started, at the deadline.
//!
//! Paths are relative to the session's working directory; a leading `~` or
//! `$HOME` expands to the home directory.

use std::path::{Path, PathBuf};
use std::time::{Duration, SystemTime};

use tracing::warn;

use super::dynamic::DynamicTriggerError;

/// How long a `command <cmd> succeeds` check may run before it is killed
/// and counts as false.
pub const COMMAND_TIMEOUT: Duration = Duration::from_secs(10);

/// The accepted condition forms, quoted in parse errors.
const ACCEPTED_FORMS: &str = "<path> exists, <path> changes, or command <cmd> succeeds";

/// A condition the poller can check without a model call.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum TriggerCondition {
    /// True while the path exists.
    Exists(String),
    /// True when the path's modification time or size changed since the
    /// previous check.
    Changes(String),
    /// True when the shell command exits 0.
    CommandSucceeds(String),
}

/// What a [`TriggerCondition::Changes`] check remembers between polls.
#[derive(Debug, Clone, Default)]
pub struct ConditionState {
    /// The path's (modification time, size) at the previous check; `None`
    /// before the first check. A missing path is `Some(None)`.
    pub fingerprint: Option<Option<(SystemTime, u64)>>,
}

/// How a missing path's fingerprint is stored.
const MISSING: &str = "missing";

impl ConditionState {
    /// Rebuild the state from its stored form ([`Self::to_stored`]).
    ///
    /// The baseline is kept in storage rather than in one poller's memory so
    /// that two processes sharing the database (TUI and GUI) see one change
    /// once. Text that does not parse counts as no baseline yet.
    ///
    /// # Arguments
    ///
    /// * `stored` - the stored fingerprint, `None` before the first check.
    pub fn from_stored(stored: Option<&str>) -> Self {
        let fingerprint = stored.and_then(|text| {
            if text == MISSING {
                return Some(None);
            }
            let (time, len) = text.split_once(':')?;
            let (secs, nanos) = time.split_once('.')?;
            let since_epoch = std::time::Duration::new(secs.parse().ok()?, nanos.parse().ok()?);
            Some(Some((
                SystemTime::UNIX_EPOCH + since_epoch,
                len.parse().ok()?,
            )))
        });
        Self { fingerprint }
    }

    /// The state in the form [`Self::from_stored`] reads: `<secs>.<nanos>:<size>`,
    /// `missing`, or `None` before the first check.
    pub fn to_stored(&self) -> Option<String> {
        self.fingerprint.map(|fingerprint| match fingerprint {
            None => MISSING.to_string(),
            Some((modified, len)) => {
                let since_epoch = modified
                    .duration_since(SystemTime::UNIX_EPOCH)
                    .unwrap_or_default();
                format!(
                    "{}.{}:{len}",
                    since_epoch.as_secs(),
                    since_epoch.subsec_nanos()
                )
            }
        })
    }
}

/// Parse a rule's condition text into a checkable condition.
///
/// Keywords are matched without regard to ASCII case and surrounding
/// whitespace is ignored.
///
/// # Arguments
///
/// * `text` - the condition, e.g. `build.done exists`.
///
/// # Errors
///
/// Returns [`DynamicTriggerError::ParseFailed`] listing the accepted forms
/// when `text` is none of them, or names an empty path or command.
pub fn parse_condition(text: &str) -> Result<TriggerCondition, DynamicTriggerError> {
    let text = text.trim();
    // ASCII folding keeps byte offsets, so indices into `lower` are valid in
    // `text`.
    let lower = text.to_ascii_lowercase();
    // `get` rather than indexing: in `command succeeds` the two keywords share
    // their space, so the range would run backwards and panic.
    let parsed = if lower.starts_with("command ") && lower.ends_with(" succeeds") {
        text.get("command ".len()..text.len() - " succeeds".len())
            .map(str::trim)
            .filter(|command| !command.is_empty())
            .map(|command| TriggerCondition::CommandSucceeds(command.to_string()))
    } else if let Some(path) = lower
        .strip_suffix(" exists")
        .map(|p| text[..p.len()].trim())
    {
        (!path.is_empty()).then(|| TriggerCondition::Exists(path.to_string()))
    } else if let Some(path) = lower
        .strip_suffix(" changes")
        .map(|p| text[..p.len()].trim())
    {
        (!path.is_empty()).then(|| TriggerCondition::Changes(path.to_string()))
    } else {
        None
    };
    parsed.ok_or_else(|| {
        DynamicTriggerError::ParseFailed(format!(
            "'{text}' is not a checkable condition; use {ACCEPTED_FORMS}"
        ))
    })
}

/// Resolve a condition path against the session's working directory.
///
/// # Arguments
///
/// * `path` - the path as written in the rule.
/// * `working_dir` - the owning session's working directory.
///
/// # Returns
///
/// `~/...` and `$HOME/...` under the home directory, a relative path under
/// `working_dir`, an absolute path unchanged.
pub fn resolve_path(path: &str, working_dir: &Path) -> PathBuf {
    let home_relative = path
        .strip_prefix("~/")
        .or_else(|| path.strip_prefix("$HOME/"))
        .or_else(|| (path == "~" || path == "$HOME").then_some(""));
    if let (Some(rest), Some(home)) = (home_relative, dirs::home_dir()) {
        return if rest.is_empty() {
            home
        } else {
            home.join(rest)
        };
    }
    working_dir.join(path)
}

/// Check a condition once.
///
/// # Arguments
///
/// * `condition` - the condition to check.
/// * `working_dir` - the owning session's working directory.
/// * `state` - the rule's memory between checks (used by `Changes`).
/// * `command_allowed` - whether the bash permission rules already allow a
///   command; a closure so a caller can consult a locked checker without
///   holding its guard across this function's await.
///
/// # Returns
///
/// Whether the condition holds now. Any failure to check (a command that is
/// not allowed, fails validation, cannot start or times out) is `false`.
pub async fn evaluate_condition(
    condition: &TriggerCondition,
    working_dir: &Path,
    state: &mut ConditionState,
    command_allowed: &(dyn Fn(&str) -> bool + Sync),
) -> bool {
    match condition {
        TriggerCondition::Exists(path) => resolve_path(path, working_dir).exists(),
        TriggerCondition::Changes(path) => {
            let now = fingerprint(&resolve_path(path, working_dir));
            match state.fingerprint.replace(now) {
                Some(previous) => previous != now,
                None => false,
            }
        }
        TriggerCondition::CommandSucceeds(command) => {
            run_command_condition(command, working_dir, command_allowed).await
        }
    }
}

/// The (modification time, size) of `path`, or `None` when it cannot be read.
fn fingerprint(path: &Path) -> Option<(SystemTime, u64)> {
    let meta = std::fs::metadata(path).ok()?;
    Some((meta.modified().ok()?, meta.len()))
}

/// Whether the bash tool would run `command` without asking.
///
/// The same decision the processor makes for a `Bash` call: the command is
/// split into its sub-commands; when every one is on the safe list it runs,
/// and otherwise every sub-command, safe-listed ones included, must be
/// allowed by name under `bash:execute`, so a deny rule on a safe command
/// still holds. Matching the whole string instead would let a narrow rule
/// (`git*`) carry a second command (`git status; rm -rf build`) with it.
///
/// A condition runs unattended, with no prompt to catch what the split
/// misses, so syntax it cannot judge is refused outright: a line break
/// (which the split does not treat as a separator) and command or process
/// substitution (whose inner command is never checked by name).
///
/// # Arguments
///
/// * `checker` - the permission rules.
/// * `command` - the shell command.
pub fn command_allowed_by(checker: &crate::permission::PermissionChecker, command: &str) -> bool {
    use crate::session::permissions::{extract_command_name, split_bash_command};
    const UNJUDGED: [&str; 6] = ["\n", "\r", "$(", "`", "<(", ">("];
    if UNJUDGED.iter().any(|syntax| command.contains(syntax)) {
        return false;
    }
    let subs = split_bash_command(command);
    subs.iter()
        .all(|sub| codemason_tools_core::bash::is_safe_command(sub))
        || subs.iter().all(|sub| {
            checker.check("bash:execute", &extract_command_name(sub))
                == crate::permission::PermissionAction::Allow
        })
}

/// Run a command condition: `true` only when it is allowed, valid, and exits
/// 0 within [`COMMAND_TIMEOUT`].
async fn run_command_condition(
    command: &str,
    working_dir: &Path,
    command_allowed: &(dyn Fn(&str) -> bool + Sync),
) -> bool {
    if !command_allowed(command) {
        warn!(
            command,
            "trigger command condition is not allowed by the bash rules; treated as false"
        );
        return false;
    }
    if let Err(e) = codemason_tools_core::bash::validate_shell_command(command, working_dir).await {
        warn!(command, error = %e, "trigger command condition failed validation; treated as false");
        return false;
    }
    let mut cmd = std::process::Command::new(codemason_tools_core::bash::posix_shell());
    cmd.arg("-c").arg(command).current_dir(working_dir);
    let run = tokio::task::spawn_blocking(move || {
        crate::child_process::run_with_deadline(&mut cmd, None, COMMAND_TIMEOUT)
            .and_then(|out| out.into_output(COMMAND_TIMEOUT))
    })
    .await;
    match run {
        Ok(Ok(output)) => output.status.success(),
        Ok(Err(e)) => {
            warn!(command, error = %e, "trigger command condition did not complete; treated as false");
            false
        }
        Err(e) => {
            warn!(command, error = %e, "trigger command condition task failed; treated as false");
            false
        }
    }
}

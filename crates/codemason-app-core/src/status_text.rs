//! The wording of status-line texts that tests compare against.
//!
//! The code that sets one of these statuses and the tests that check it both
//! take the text from here, so a change of wording is made in one place.
//! `tests/test_status_text.rs` pins the exact wording of each.
//!
//! Dependencies: none.

/// The idle status.
pub const READY: &str = "ready";

/// A command that needs a session was used without one.
pub const NO_ACTIVE_SESSION: &str = "[warn] No active session";

/// The changes of a turn were kept when a rollback was offered.
pub const ROLLBACK_DECLINED: &str = "rollback declined - changes kept";

/// The question of `/team forcecleanup` was answered with no.
pub const FORCECLEANUP_CANCELLED: &str = "forcecleanup cancelled";

/// The question about saving the router's settings was answered with no.
pub const ROUTER_SAVE_CANCELLED: &str = "Router save cancelled";

/// The list of saved configurations was closed without a choice.
pub const CONFIG_LIST_CANCELLED: &str = "config list: cancelled";

/// `/swarm` was used with no model chosen.
pub const SWARM_NEEDS_MODEL: &str = "[warn] /swarm requires a configured model - use /model";

/// A research card holds a line that is not a `/research` command.
pub const RESEARCH_CARD_NO_COMMAND: &str = "research: the card has no /research command to run";

/// The part of [`research_elsewhere`] that does not name the item.
pub const RESEARCH_ELSEWHERE: &str = "belongs to another project";

/// Why a folder that is gone cannot be opened, as [`cannot_open_folder`] says it.
pub const FOLDER_MISSING: &str = "it does not exist";

/// How every status of `/review` begins.
pub const REVIEW_PREFIX: &str = "review: ";

/// "enabled" or "disabled".
const fn on_off(enabled: bool) -> &'static str {
    if enabled { "enabled" } else { "disabled" }
}

/// YOLO mode was switched with its key.
#[must_use]
pub fn yolo_mode(enabled: bool) -> String {
    format!("YOLO mode {}", on_off(enabled))
}

/// The edit log was switched with its key.
#[must_use]
pub fn edit_log(enabled: bool) -> String {
    format!("Edit log {}", on_off(enabled))
}

/// GCF encoding was switched with its key.
#[must_use]
pub fn gcf_encoding(enabled: bool) -> String {
    format!("GCF encoding {}", on_off(enabled))
}

/// `/db prune` deleted `deleted` messages.
#[must_use]
pub fn db_pruned(deleted: impl std::fmt::Display) -> String {
    format!("db: pruned {deleted}")
}

/// `/compact prune` deleted `deleted` summaries.
#[must_use]
pub fn compact_pruned(deleted: impl std::fmt::Display) -> String {
    format!("compact: pruned {deleted}")
}

/// The properties of a project were saved; `backend` and `model` are the labels
/// of the saved choices.
#[must_use]
pub fn project_saved(project: &str, backend: &str, model: &str) -> String {
    format!("{project}: backend {backend}, model {model}")
}

/// An action on the research item `name` was refused, because the item is in
/// another project than the window's.
#[must_use]
pub fn research_elsewhere(name: &str) -> String {
    format!("research: '{name}' {RESEARCH_ELSEWHERE}; open that project to do this")
}

/// The folder `dir` could not be opened for `reason`.
#[must_use]
pub fn cannot_open_folder(dir: &std::path::Path, reason: &str) -> String {
    format!("Could not open the folder {}: {reason}", dir.display())
}

/// `/review` ran; `shown` is its sub-command, or "request" without one.
#[must_use]
pub fn review(shown: &str) -> String {
    format!("{REVIEW_PREFIX}{shown}")
}

/// A message went to the teammate `name`.
#[must_use]
pub fn message_sent(name: &str) -> String {
    format!("message sent to {name}")
}

/// Auto-fix was switched on for the request `label`. `note` is empty, or a
/// sentence that begins with a space.
#[must_use]
pub fn autofix_on(label: &str, note: &str) -> String {
    format!("Auto-fix on for {label}.{note}")
}

/// Auto-merge was switched on for the request `label`. `note` is as for
/// [`autofix_on`].
#[must_use]
pub fn automerge_on(label: &str, note: &str) -> String {
    format!(
        "Auto-merge on for {label}: it is merged once checks are green, it has no \
         conflicts and every review thread is resolved.{note}"
    )
}

//! The wording Auto-fix prints for each trigger kind, defined once.
//!
//! Several surfaces name what woke a session: the Auto-fix panel's row reason,
//! the stored request-problem labels and the wake-up prompt's headline. Each
//! held its own string literal, and the copies drifted (`new review comments`
//! against `new review comments or discussion notes`), so the words live here
//! and every surface reads them.
//!
//! The table sits in `codemason-types` because it is the lowest crate the
//! agent, storage, app-core and GUI all depend on; storage cannot reach the
//! agent's `TriggerKind`, so the shared wording cannot live beside the enum.
//!
//! Dependencies: none beyond the standard library.

/// The stored spelling of a CI-failure wake-up.
pub const CI_KEY: &str = "ci";
/// The stored spelling of a merge-conflict wake-up.
pub const CONFLICT_KEY: &str = "conflict";
/// The stored spelling of a review-comment wake-up.
pub const REVIEW_KEY: &str = "review";

/// Status-line wording for a CI failure, e.g. `auto-fix: CI failed (attempt 1/3)`.
///
/// The wake-up prompt's headline uses it too, continuing "on `<request>`".
pub const CI_LABEL: &str = "CI failed";
/// Status-line wording for a merge conflict.
pub const CONFLICT_LABEL: &str = "merge conflict";
/// Status-line wording for new review comments.
pub const REVIEW_LABEL: &str = "new review comments or discussion notes";

/// Prompt-headline wording for a merge conflict, continuing "on `<request>`".
pub const CONFLICT_HEADLINE: &str = "the branch has merge conflicts";
/// Prompt-headline wording for new review comments.
pub const REVIEW_HEADLINE: &str = "there are new review comments or discussion notes";

/// The fact naming a request Auto-fix has paused and is waiting on the user to
/// act on (SESSIONMENU FR-22).
pub const WAITING_FACT: &str = "waiting on you";
/// The fact naming a request Auto-merge will merge without asking.
pub const AUTOMERGE_FACT: &str = "auto-merge on";
/// The fact naming a request whose Auto-merge is on but cannot act, because
/// Auto-fix - whose ready verdict it merges on - is paused.
pub const AUTOMERGE_HELD_FACT: &str = "auto-merge held";
/// The fact naming a bound session that has been archived, which the watcher
/// skips.
pub const ARCHIVED_FACT: &str = "session archived";

/// The status-line wording for a stored trigger kind.
///
/// # Arguments
///
/// * `kind` - the trigger kind as it is persisted (`ci`, `conflict`, `review`).
///
/// # Returns
///
/// `CI failed`, `merge conflict` or `new review comments or discussion notes`;
/// the stored value itself when this build does not know the kind.
#[must_use]
pub fn kind_reason(kind: &str) -> &str {
    match kind {
        CI_KEY => CI_LABEL,
        CONFLICT_KEY => CONFLICT_LABEL,
        REVIEW_KEY => REVIEW_LABEL,
        other => other,
    }
}

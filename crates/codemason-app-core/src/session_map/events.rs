//! What happened to the shown sessions: Auto-fix wake-ups and notices, and the
//! ends and steps of `/loop` and `/spec impl` runs.
//!
//! Kept in memory only, since the app was started.
//!
//! Dependencies: `codemason-agent` for the kinds of Auto-fix triggers and
//! `codemason-types` for their wording.

use std::collections::VecDeque;
use std::time::Instant;

use codemason_agent::autofix::{CLOSED_KIND, READY_KIND};
use codemason_storage::RequestKey;
use codemason_types::autofix_text::{CI_KEY, CONFLICT_KEY, REVIEW_KEY, kind_reason};

use crate::app::App;

/// How many events are kept.
const KEPT: usize = 50;

/// What an event did to its session.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Outcome {
    /// It started a turn.
    Woken,
    /// The session is busy: it takes the event up after its turn.
    Queued,
    /// The session could not take it.
    NotDelivered,
    /// Nothing: it only informs.
    Notice,
}

/// One line of the `Events` strip.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct MapEvent {
    /// Counts up from 1; [`MapEvents::push`] gives it.
    pub nr: u64,
    /// When it happened.
    pub at: Instant,
    /// The session it is about.
    pub session_id: String,
    /// The request it is about; `None` for loops and spec runs.
    pub request: Option<RequestKey>,
    /// The kind of the Auto-fix trigger, `loop` or `spec`.
    pub kind: String,
    /// What happened, in a few words.
    pub text: String,
    /// What it did.
    pub outcome: Outcome,
}

/// The last 50 events, newest first.
#[derive(Debug, Default)]
pub struct MapEvents {
    /// The events, newest first.
    events: VecDeque<MapEvent>,
    /// The number of the newest event.
    last_nr: u64,
}

impl MapEvents {
    /// Adds `event` as the newest one and drops the oldest beyond 50.
    ///
    /// # Arguments
    ///
    /// * `event` - what happened; its `nr` is replaced by the next number.
    pub fn push(&mut self, event: MapEvent) {
        self.last_nr += 1;
        self.events.push_front(MapEvent {
            nr: self.last_nr,
            ..event
        });
        self.events.truncate(KEPT);
    }

    /// The kept events.
    ///
    /// # Returns
    ///
    /// At most 50, the newest first.
    pub fn iter(&self) -> impl Iterator<Item = &MapEvent> {
        self.events.iter()
    }
}

impl App {
    /// Records an event that happened now.
    ///
    /// # Arguments
    ///
    /// * `session_id` - the session it is about.
    /// * `request` - the request it is about, for an Auto-fix trigger.
    /// * `kind` - the kind of the trigger, `loop` or `spec`.
    /// * `text` - what happened.
    /// * `outcome` - what it did.
    pub(crate) fn note_event(
        &mut self,
        session_id: &str,
        request: Option<RequestKey>,
        kind: &str,
        text: String,
        outcome: Outcome,
    ) {
        self.session_map.events.push(MapEvent {
            nr: 0,
            at: Instant::now(),
            session_id: session_id.to_string(),
            request,
            kind: kind.to_string(),
            text,
            outcome,
        });
    }
}

/// What an Auto-fix trigger is about, in a few words.
///
/// # Arguments
///
/// * `kind` - the kind the watcher published.
/// * `summary` - its status line. It says whether a `closed` request was
///   merged, and stands for a kind this version does not know.
///
/// # Returns
///
/// The text for the map.
// `session_map` re-exports it for the Auto-fix handler, which `pub(super)` would not allow, and CI's
// dead-code lint refuses the `pub` that `redundant_pub_crate` suggests.
#[allow(clippy::redundant_pub_crate)]
pub(crate) fn autofix_text(kind: &str, summary: &str) -> String {
    let text = match kind {
        CI_KEY | CONFLICT_KEY | REVIEW_KEY => kind_reason(kind),
        READY_KIND => "ready to merge",
        "paused" => "Auto-fix paused",
        "merged" => "merged",
        CLOSED_KIND => {
            let mut words = summary.split_whitespace();
            if words.any(|word| word.trim_end_matches(';') == "merged") {
                "merged"
            } else {
                "closed"
            }
        }
        "automerge_failed" => "Auto-merge failed",
        _ => summary,
    };
    text.to_string()
}

/// How a loop ended, in a few words.
///
/// # Arguments
///
/// * `status` - the status, as in `Event::LoopTerminated`.
/// * `steps` - the steps it took.
/// * `reason` - why it ended, when there is more to say.
///
/// # Returns
///
/// The text for the map.
// `session_map` re-exports it for `/loop status`, which `pub(super)` would not allow, and CI's
// dead-code lint refuses the `pub` that `redundant_pub_crate` suggests.
#[allow(clippy::redundant_pub_crate)]
pub(crate) fn loop_text(status: &str, steps: u64, reason: Option<&str>) -> String {
    let text = match status {
        "completed" if steps == 1 => "Loop reached its goal after 1 step".to_string(),
        "completed" => format!("Loop reached its goal after {steps} steps"),
        "budget_exhausted" => "Loop used up its budget".to_string(),
        "interrupted" => "Loop stopped".to_string(),
        "error" => "Loop failed".to_string(),
        other => format!("Loop ended: {other}"),
    };
    match reason {
        Some(reason) => format!("{text}: {reason}"),
        None => text,
    }
}

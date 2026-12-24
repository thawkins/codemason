//! Structured progress of a research run, for the progress card.
//!
//! A run first names its stages ([`RecipeEvent::Stages`]), then moves each one
//! through [`StageState`]. Rows, tallies and the "now" line fill in the detail
//! below them. Counts are always counted work: there is no percentage and no
//! estimate.
//!
//! The events travel as [`SessionEvent::Recipe`] to the same
//! [`SessionObserver`] as every other event.
//!
//! Text here is drawn as it is. A name or value that came from a page or a
//! model must already have been through
//! [`clean_name`](crate::recipe::evidence::clean_name) or
//! [`clean_value`](crate::recipe::evidence::clean_value).
//!
//! Depends only on `serde`.
//!
//! [`SessionEvent::Recipe`]: crate::session::SessionEvent::Recipe
//! [`SessionObserver`]: crate::session::SessionObserver

use serde::{Deserialize, Serialize};

/// Where a stage or a row stands.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum StageState {
    /// Not started.
    Waiting,
    /// Being worked on.
    Running,
    /// Finished.
    Done,
    /// Not needed in this run.
    Skipped,
    /// Stopped before it finished.
    Failed,
}

impl StageState {
    /// Whether the work is over, however it ended.
    #[must_use]
    pub const fn is_finished(self) -> bool {
        match self {
            Self::Waiting | Self::Running => false,
            Self::Done | Self::Skipped | Self::Failed => true,
        }
    }
}

/// One change to a run's progress card.
///
/// Serialized as an object whose `event` field names the variant in snake
/// case, beside the variant's own fields.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "event", rename_all = "snake_case")]
pub enum RecipeEvent {
    /// The run's stages, in order. Sent once, before any other event; every
    /// stage starts [`StageState::Waiting`].
    Stages {
        /// The stage labels.
        labels: Vec<String>,
    },
    /// Stage `index` changed. Replaces what was known of that stage.
    Stage {
        /// Position in [`RecipeEvent::Stages`], from 0.
        index: usize,
        /// Its new state.
        state: StageState,
        /// Pieces of work finished in it.
        done: usize,
        /// Pieces of work in it; 0 when it has nothing to count.
        total: usize,
        /// What it is doing or why it ended, or empty.
        note: String,
    },
    /// The row `id` changed: one alternative of a comparison, for example.
    /// The first event with a new `id` adds the row.
    Row {
        /// Identifies the row within the run.
        id: String,
        /// The name shown.
        label: String,
        /// Its state.
        state: StageState,
        /// What it is doing ("reading"), or empty.
        note: String,
        /// Pages read for it.
        pages: usize,
        /// Pieces of work finished, such as filled cells.
        done: usize,
        /// Pieces of work in all; 0 when there is nothing to count.
        total: usize,
    },
    /// A running total ("38 pages read"). A later event with the same `label`
    /// replaces the count; it does not add to it.
    Tally {
        /// What is counted, as shown after the number.
        label: String,
        /// The total so far.
        count: usize,
    },
    /// What the run is doing at this moment. Replaces the last such line;
    /// empty `text` clears it.
    Now {
        /// The activity on its own ("scoring Boot space"), with no "Waiting
        /// for" in front: the card adds that and the seconds.
        text: String,
        /// `true` while the run waits for the model.
        waiting: bool,
    },
    /// A sentence about what the run was asked for and does not do as asked: "the
    /// first 12 were used". Each is sent once.
    Note {
        /// The sentence.
        text: String,
    },
    /// What the run compares or watches, once that is settled: found, taken from
    /// the item, or reviewed. Sent once. It is what `plan.json` holds, for a client
    /// that no review was shown to.
    Plan {
        /// What one option or tracked item is ("car").
        item_kind: String,
        /// The options compared. Empty for a tracker.
        alternatives: Vec<String>,
        /// The properties compared, or the details recorded.
        properties: Vec<String>,
    },
    /// The run has a question for the person who started it, and goes on when it
    /// is answered. Its stages have ended by then. The [`RecipeEvent::Stages`] of
    /// the run that goes on closes the question, and so does the end of the run.
    Question,
    /// What the finished run found. Sent last, once.
    Result {
        /// The summary line.
        headline: String,
        /// The file to open: a file name inside the item's folder, never a
        /// path.
        open: Option<String>,
    },
}

impl RecipeEvent {
    /// Stage `index` is now `state`, with nothing counted.
    #[must_use]
    pub fn stage(index: usize, state: StageState, note: impl Into<String>) -> Self {
        Self::Stage {
            index,
            state,
            done: 0,
            total: 0,
            note: note.into(),
        }
    }
}

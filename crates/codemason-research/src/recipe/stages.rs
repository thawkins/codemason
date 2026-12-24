//! Closing a run's stages, however the run ends.
//!
//! The session puts a `StageWatch` between a run and the card, outside the
//! gate that drops a stopped run's events. When the run ends the watch closes
//! what is still open, so that no stage or row is left running.
//!
//! Depends on [`crate::recipe::report`] for the stages of a Report run.

use std::sync::{Arc, Mutex, MutexGuard, PoisonError};

use crate::recipe::ResearchKind;
use crate::recipe::events::{RecipeEvent, StageState};
use crate::recipe::report::ReportStageObserver;
use crate::session::{SessionEvent, SessionObserver};

/// The watch over one run's stages.
pub(crate) enum StageWatch {
    /// A Report run, whose stages are read from its other events.
    Report(Arc<ReportStageObserver>),
    /// A run that reports its own stages.
    Recipe(Arc<RecipeStageObserver>),
}

impl StageWatch {
    /// Watch a run of type `kind` that reports to `inner`.
    pub(crate) fn new(kind: ResearchKind, inner: Arc<dyn SessionObserver>) -> Self {
        match kind {
            ResearchKind::Report => Self::Report(Arc::new(ReportStageObserver::new(inner))),
            ResearchKind::Compare | ResearchKind::Track => {
                Self::Recipe(Arc::new(RecipeStageObserver::new(inner)))
            }
        }
    }

    /// What the run must report to.
    pub(crate) fn observer(&self) -> Arc<dyn SessionObserver> {
        match self {
            Self::Report(watch) => watch.clone(),
            Self::Recipe(watch) => watch.clone(),
        }
    }

    /// Report the run's end.
    ///
    /// # Arguments
    /// * `failure` - why the run stopped, or `None` when it finished.
    pub(crate) fn end(&self, failure: Option<&str>) {
        match self {
            Self::Report(watch) => watch.end(failure),
            Self::Recipe(watch) => watch.end(failure),
        }
    }
}

/// The last event of each stage and row.
#[derive(Default)]
struct Seen {
    stages: Vec<RecipeEvent>,
    rows: Vec<RecipeEvent>,
    ended: bool,
}

/// Forwards a recipe run's events unchanged and remembers what is open.
pub(crate) struct RecipeStageObserver {
    inner: Arc<dyn SessionObserver>,
    seen: Mutex<Seen>,
}

impl RecipeStageObserver {
    fn new(inner: Arc<dyn SessionObserver>) -> Self {
        Self {
            inner,
            seen: Mutex::default(),
        }
    }

    fn lock(&self) -> MutexGuard<'_, Seen> {
        self.seen.lock().unwrap_or_else(PoisonError::into_inner)
    }

    fn end(&self, failure: Option<&str>) {
        let mut seen = self.lock();
        // Work the run left behind changes nothing more.
        seen.ended = true;
        let Some(failure) = failure.filter(|_| !seen.stages.is_empty()) else {
            return;
        };
        let state_of = |event: &RecipeEvent| match event {
            RecipeEvent::Stage { state, .. } | RecipeEvent::Row { state, .. } => Some(*state),
            RecipeEvent::Stages { .. }
            | RecipeEvent::Tally { .. }
            | RecipeEvent::Now { .. }
            | RecipeEvent::Note { .. }
            | RecipeEvent::Plan { .. }
            | RecipeEvent::Question
            | RecipeEvent::Result { .. } => None,
        };
        let running = |event: &&RecipeEvent| state_of(event) == Some(StageState::Running);
        // Between two stages the run failed in the one it was about to start.
        let stage = seen.stages.iter().find(running).or_else(|| {
            let mut stages = seen.stages.iter();
            stages.find(|event| state_of(event) == Some(StageState::Waiting))
        });
        let mut closing: Vec<RecipeEvent> = seen
            .rows
            .iter()
            .filter(running)
            .map(|row| failed(row, "stopped"))
            .collect();
        closing.extend(stage.map(|stage| failed(stage, failure)));
        closing.push(RecipeEvent::Now {
            text: String::new(),
            waiting: false,
        });
        for event in closing {
            self.inner.on_event(SessionEvent::Recipe(event));
        }
    }
}

/// `event`, a stage or a row, as failed because of `why`. Its counts stay.
fn failed(event: &RecipeEvent, why: &str) -> RecipeEvent {
    let mut event = event.clone();
    if let RecipeEvent::Stage { state, note, .. } | RecipeEvent::Row { state, note, .. } =
        &mut event
    {
        *state = StageState::Failed;
        *note = why.to_string();
    }
    event
}

impl SessionObserver for RecipeStageObserver {
    fn on_event(&self, event: SessionEvent) {
        let SessionEvent::Recipe(change) = &event else {
            self.inner.on_event(event);
            return;
        };
        // Held while the event is sent, so that none follows the end.
        let mut seen = self.lock();
        if seen.ended {
            return;
        }
        match change {
            RecipeEvent::Stages { labels } => {
                seen.stages = (0..labels.len())
                    .map(|index| RecipeEvent::stage(index, StageState::Waiting, ""))
                    .collect();
            }
            RecipeEvent::Stage { index, .. } => {
                if let Some(stage) = seen.stages.get_mut(*index) {
                    *stage = change.clone();
                }
            }
            RecipeEvent::Row { id, .. } => {
                let same = |row: &&mut RecipeEvent| matches!(row, RecipeEvent::Row { id: known, .. } if known == id);
                match seen.rows.iter_mut().find(same) {
                    Some(row) => *row = change.clone(),
                    None => seen.rows.push(change.clone()),
                }
            }
            RecipeEvent::Tally { .. }
            | RecipeEvent::Now { .. }
            | RecipeEvent::Note { .. }
            | RecipeEvent::Plan { .. }
            | RecipeEvent::Question
            | RecipeEvent::Result { .. } => {}
        }
        self.inner.on_event(event);
    }
}

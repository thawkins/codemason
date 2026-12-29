//! The paused `/loop` runs, which are read from storage: a session need not be open
//! to have one, and another process can have paused it.
//!
//! Dependencies: `codemason-storage` for the loops, `codemason-agent` to pause
//! those whose process is gone, and the parent module for the cards.

use std::collections::HashMap;
use std::sync::Arc;
use std::time::{Duration, Instant};

use codemason_agent::session::loop_resume::LoopProgress;
use codemason_agent::session::loop_state::LoopSpec;
use codemason_storage::{LoopRunState, SavedLoop};

use super::ends::instant_of;
use super::events::Outcome;
use super::{MapLoop, SessionMapState};
use crate::app::App;
use crate::app::loop_commands::progress_of;

/// How often the loops are read when nothing here changes them.
const READ_EVERY: Duration = Duration::from_secs(10);

/// A paused loop.
#[derive(Debug)]
struct PausedLoop {
    /// Its card.
    run: MapLoop,
    /// Since when, in Unix seconds.
    changed_at: i64,
    /// The same moment on the clock of the map.
    since: Instant,
}

/// The paused loops by session.
#[derive(Debug, Default)]
pub(super) struct PausedLoops {
    /// The loops as last read.
    loops: HashMap<String, PausedLoop>,
    /// When they were read.
    read_at: Option<Instant>,
}

impl PausedLoops {
    /// The paused loop of session `id`.
    pub(super) fn get(&self, id: &str) -> Option<&MapLoop> {
        self.loops.get(id).map(|paused| &paused.run)
    }

    /// Since when the loop of session `id` is paused.
    pub(super) fn since(&self, id: &str) -> Option<Instant> {
        self.loops.get(id).map(|paused| paused.since)
    }

    /// The sessions with a paused loop.
    pub(super) fn sessions(&self) -> impl Iterator<Item = &String> {
        self.loops.keys()
    }

    /// Takes out the loop of session `id`, which is not paused any more.
    pub(super) fn take(&mut self, id: &str) -> Option<MapLoop> {
        self.loops.remove(id).map(|paused| paused.run)
    }

    /// Takes over what storage holds now.
    fn update(&mut self, rows: Vec<SavedLoop>) {
        let mut before = std::mem::take(&mut self.loops);
        for row in rows {
            if row.state != LoopRunState::Paused {
                continue;
            }
            // The same pause keeps its moment, so that the order does not change.
            let known = before.remove(&row.session_id);
            let known = known.filter(|paused| paused.changed_at == row.changed_at);
            let since = known.map_or_else(|| instant_of(row.changed_at), |paused| paused.since);
            let paused = PausedLoop {
                changed_at: row.changed_at,
                since,
                run: card_of(&row),
            };
            self.loops.insert(row.session_id, paused);
        }
    }
}

/// The card of the paused loop in `row`. One whose specification cannot be read has
/// no goal; it can only be stopped.
fn card_of(row: &SavedLoop) -> MapLoop {
    let progress = progress_of(row).unwrap_or_else(|e| {
        tracing::warn!(error = %e, session_id = %row.session_id, "paused loop not understood");
        LoopProgress {
            spec: LoopSpec::default(),
            steps: row.steps,
            tokens: row.tokens,
            last_check: row.last_check.clone(),
        }
    });
    MapLoop {
        spec: Arc::new(progress.spec),
        steps: progress.steps,
        tokens: Some(progress.tokens),
        end: None,
        paused: Some(row.pause_reason.clone().unwrap_or_default()),
        last_check: progress.last_check,
    }
}

impl SessionMapState {
    /// Takes the card of the paused loop of session `id` away, which goes on. If it
    /// does not, the next read brings the card back.
    pub(crate) fn forget_paused_loop(&mut self, id: &str) {
        drop(self.paused_loops.take(id));
    }

    /// Test hook: makes the next pass read the paused loops, as after 10 seconds.
    #[doc(hidden)]
    pub fn expire_paused_loops_for_tests(&mut self) {
        self.paused_loops.read_at = None;
    }
}

impl App {
    /// Reads the paused loops, after pausing those whose process is gone. A read
    /// that fails keeps the last ones.
    pub(crate) fn read_paused_loops(&mut self) {
        self.session_map.paused_loops.read_at = Some(Instant::now());
        if let Err(e) = self.session_processor.pause_abandoned_loops() {
            tracing::warn!(error = %e, "session map: abandoned loops not paused");
        }
        match self.storage.saved_loops() {
            Ok(rows) => self.session_map.paused_loops.update(rows),
            Err(e) => tracing::warn!(error = %e, "session map: paused loops not read"),
        }
    }

    /// Reads the paused loops when that is due.
    pub(crate) fn poll_paused_loops(&mut self) {
        let read_at = self.session_map.paused_loops.read_at;
        if read_at.is_none_or(|at| at.elapsed() >= READ_EVERY) {
            self.read_paused_loops();
        }
    }

    /// Takes over that the loop of session `session_id` was paused or resumed, and
    /// tells the map so with `text`.
    pub(crate) fn note_loop_change(&mut self, session_id: &str, text: String) {
        self.note_event(session_id, None, "loop", text, Outcome::Notice);
        self.read_paused_loops();
    }
}

//! The ends of `/loop` and `/spec impl` runs: each one leaves a completion card
//! that waits until the user acknowledges it or a new run of its kind starts
//! in the session. The cards are stored, so they survive a restart.
//!
//! Dependencies: `codemason-storage` for the table of ends, `codemason-specs`
//! to read the spec of an ended run, and the parent module for the cards.

use std::collections::HashMap;
use std::sync::Arc;
use std::time::{Duration, Instant};

use codemason_agent::session::loop_resume::LoopProgress;
use codemason_agent::session::loop_state::LoopSpec;
use codemason_specs::SpecManager;
use codemason_specs::spec::SpecId;
use codemason_storage::{RunEnd, RunKind};

use super::events::{Outcome, loop_text};
use super::{LoopEnd, MapLoop, MapSpec, SpecRunState, Work, spec_is_paused};
use crate::app::{App, SpecImplState, SpecOutcome};

/// The card of a run that has ended.
#[derive(Debug)]
enum EndedRun {
    /// Its `end` is there.
    Loop(MapLoop),
    /// Its `state` is stopped or finished.
    Spec(MapSpec),
}

impl EndedRun {
    /// The kind of run it is.
    const fn kind(&self) -> RunKind {
        match self {
            Self::Loop(_) => RunKind::Loop,
            Self::Spec(_) => RunKind::Spec,
        }
    }

    /// The form in which it is stored.
    fn to_json(&self) -> serde_json::Result<String> {
        match self {
            Self::Loop(run) => serde_json::to_string(run),
            Self::Spec(run) => serde_json::to_string(run),
        }
    }

    /// Reads the stored `data` of a run of `kind`.
    fn parse(kind: RunKind, data: &str) -> Result<Self, String> {
        let (run, ended) = match kind {
            RunKind::Loop => {
                let run: MapLoop = serde_json::from_str(data).map_err(|e| e.to_string())?;
                let ended = run.end.is_some();
                (Self::Loop(run), ended)
            }
            RunKind::Spec => {
                let run: MapSpec = serde_json::from_str(data).map_err(|e| e.to_string())?;
                let ended = match run.state {
                    SpecRunState::Stopped(_) | SpecRunState::Finished(_) => true,
                    SpecRunState::Running | SpecRunState::Paused => false,
                };
                (Self::Spec(run), ended)
            }
        };
        if ended {
            Ok(run)
        } else {
            Err("the run has not ended".to_string())
        }
    }
}

/// An ended run that waits to be acknowledged.
#[derive(Debug)]
struct KeptEnd {
    /// Its card.
    run: EndedRun,
    /// When it ended, in Unix seconds.
    ended_at: i64,
    /// The same moment on the clock of the map.
    since: Instant,
    /// Whether it is in storage; if not, it is only known here.
    stored: bool,
}

/// The ended runs that wait to be acknowledged, at most one of each kind in a
/// session.
#[derive(Debug, Default)]
pub(super) struct RunEnds {
    /// The runs by session and kind.
    kept: HashMap<(String, RunKind), KeptEnd>,
}

impl RunEnds {
    /// The kept end of a run of `kind` in session `id`.
    fn get(&self, id: &str, kind: RunKind) -> Option<&KeptEnd> {
        self.kept.get(&(id.to_string(), kind))
    }

    /// The ended loop of session `id`.
    pub(super) fn loop_run(&self, id: &str) -> Option<&MapLoop> {
        match &self.get(id, RunKind::Loop)?.run {
            EndedRun::Loop(run) => Some(run),
            EndedRun::Spec(_) => None,
        }
    }

    /// The ended spec run of session `id`.
    pub(super) fn spec_run(&self, id: &str) -> Option<&MapSpec> {
        match &self.get(id, RunKind::Spec)?.run {
            EndedRun::Spec(run) => Some(run),
            EndedRun::Loop(_) => None,
        }
    }

    /// Since when session `id` is in `work`, when that is the end of a run.
    pub(super) fn since(&self, id: &str, work: Work) -> Option<Instant> {
        let kind = match work {
            Work::LoopEnded => RunKind::Loop,
            Work::SpecEnded => RunKind::Spec,
            Work::Working
            | Work::LoopPaused
            | Work::NeedsPermission
            | Work::NeedsAnswer
            | Work::NeedsPlan
            | Work::NeedsApproval
            | Work::WaitsForAutofix
            | Work::Unread
            | Work::Failed
            | Work::Idle
            | Work::Paused
            | Work::Blocked
            | Work::Done => return None,
        };
        self.get(id, kind).map(|end| end.since)
    }

    /// The session and kind of every kept end.
    pub(super) fn keys(&self) -> impl Iterator<Item = &(String, RunKind)> {
        self.kept.keys()
    }

    /// Takes over what storage holds now. An end that could not be written is
    /// only known here, so it stays.
    fn update(&mut self, rows: Vec<RunEnd>) {
        let (mut stored, unstored): (HashMap<_, _>, HashMap<_, _>) = std::mem::take(&mut self.kept)
            .into_iter()
            .partition(|(_, end)| end.stored);
        self.kept = unstored;
        for row in rows {
            let key = (row.session_id, row.kind);
            if self.kept.contains_key(&key) {
                continue;
            }
            let known = stored.remove(&key);
            if let Some(end) = known.filter(|end| end.ended_at == row.ended_at) {
                self.kept.insert(key, end);
                continue;
            }
            match EndedRun::parse(row.kind, &row.data) {
                Ok(run) => {
                    let end = KeptEnd {
                        run,
                        ended_at: row.ended_at,
                        since: instant_of(row.ended_at),
                        stored: true,
                    };
                    self.kept.insert(key, end);
                }
                Err(e) => tracing::warn!(
                    error = %e,
                    session_id = %key.0,
                    kind = ?key.1,
                    "session map: stored end of a run not understood"
                ),
            }
        }
    }
}

/// The moment `unix` seconds stand for, or now when the machine's clock does
/// not go back that far.
pub(super) fn instant_of(unix: i64) -> Instant {
    let now = Instant::now();
    let ago = chrono::Utc::now().timestamp().saturating_sub(unix);
    let ago = Duration::from_secs(u64::try_from(ago).unwrap_or_default());
    now.checked_sub(ago).unwrap_or(now)
}

impl App {
    /// Reads the stored ends of runs. A read that fails keeps the last ones.
    pub(crate) fn read_run_ends(&mut self) {
        match self.storage.run_ends() {
            Ok(rows) => self.session_map.run_ends.update(rows),
            Err(e) => tracing::warn!(error = %e, "session map: ends of runs not read"),
        }
    }

    /// Remembers what the `/loop` that starts in session `session_id` is for:
    /// it can end before [`App::update_work_clock`] has seen it run.
    ///
    /// # Arguments
    ///
    /// * `session_id` - the session it starts in.
    /// * `from` - what it was started with, and how far it had come if it goes on.
    pub(crate) fn note_loop_start(&mut self, session_id: &str, from: &LoopProgress) {
        let spec = self.session_processor.with_loop_defaults(from.spec.clone());
        let run = MapLoop {
            spec: Arc::new(spec),
            steps: from.steps,
            tokens: (from.tokens > 0).then_some(from.tokens),
            end: None,
            paused: None,
            last_check: from.last_check.clone(),
        };
        let past = &mut self.session_map.past_loops;
        past.insert(session_id.to_string(), run);
    }

    /// Takes [`Self::note_loop_start`] back: the loop did not start.
    pub(crate) fn forget_loop_start(&mut self, session_id: &str) {
        drop(self.session_map.take_loop(session_id));
        self.read_paused_loops();
    }

    /// Records the end of the `/loop` of session `session_id`: an event, and a
    /// completion card made from the loop as last seen, because the processor
    /// has dropped it by now.
    ///
    /// # Arguments
    ///
    /// * `session_id` - the session it ran in.
    /// * `steps` - the steps it took.
    /// * `end` - how it ended.
    pub(crate) fn end_loop(&mut self, session_id: &str, steps: u64, end: LoopEnd) {
        let text = loop_text(&end.status, steps, end.reason.as_deref());
        self.note_event(session_id, None, "loop", text, Outcome::Notice);
        let seen = self.session_map.take_loop(session_id);
        // One that was paused can have been stopped without this app seeing it run.
        let paused = self.session_map.paused_loops.take(session_id);
        let (spec, tokens, last_check) = seen.or(paused).map_or_else(
            || (Arc::new(LoopSpec::new("", "")), None, None),
            |run| (run.spec, run.tokens, run.last_check),
        );
        let run = MapLoop {
            spec,
            steps: u32::try_from(steps).unwrap_or(u32::MAX),
            tokens,
            end: Some(end),
            paused: None,
            last_check,
        };
        self.keep_end(session_id, EndedRun::Loop(run));
    }

    /// Ends the `/spec impl` run of the session in view: clears its live
    /// state, records an event and keeps a completion card.
    ///
    /// # Arguments
    ///
    /// * `run` - the run as it stood; its rank says which tasks are done.
    /// * `outcome` - how it ended.
    pub(crate) fn end_spec_impl(&mut self, run: &SpecImplState, outcome: SpecOutcome) {
        // No turn has to end after this one, so the next housekeeping pass sends
        // the wake-ups of Auto-fix that waited for the run.
        if spec_is_paused(&self.session) && !self.session.input_queue.is_empty() {
            self.session.queue_awaits_drain = true;
        }
        self.session.spec_impl_state = None;
        let Some(session_id) = self.session.session_id.clone() else {
            return;
        };
        let (text, state) = match outcome {
            SpecOutcome::Stopped(why) => {
                (format!("Spec stopped: {why}"), SpecRunState::Stopped(why))
            }
            SpecOutcome::Implemented | SpecOutcome::LeftAs(_) => {
                ("Spec finished".to_string(), SpecRunState::Finished(outcome))
            }
        };
        self.note_event(&session_id, None, "spec", text, Outcome::Notice);
        self.keep_end(&session_id, EndedRun::Spec(MapSpec::of(run, state)));
    }

    /// Keeps `run` until it is acknowledged, in storage too. If the write
    /// fails, the card is still shown until the app is closed.
    fn keep_end(&mut self, session_id: &str, run: EndedRun) {
        let kind = run.kind();
        let ended_at = chrono::Utc::now().timestamp();
        let written = run.to_json().map_err(anyhow::Error::from).and_then(|data| {
            self.storage.set_run_end(&RunEnd {
                session_id: session_id.to_string(),
                kind,
                data,
                ended_at,
            })
        });
        if let Err(e) = &written {
            tracing::warn!(error = %e, session_id, "session map: end of a run not stored");
        }
        let end = KeptEnd {
            run,
            ended_at,
            since: Instant::now(),
            stored: written.is_ok(),
        };
        let key = (session_id.to_string(), kind);
        self.session_map.run_ends.kept.insert(key, end);
    }

    /// Removes the kept end of every run whose session has a new run of the
    /// same kind.
    pub(super) fn drop_replaced_ends(&mut self) {
        let ends = self.session_map.run_ends.keys();
        let replaced: Vec<(String, RunKind)> = ends
            .filter(|(id, kind)| match kind {
                RunKind::Loop => self.session_map.loops.contains_key(id),
                RunKind::Spec => super::live_spec(self, id).is_some(),
            })
            .cloned()
            .collect();
        for key in replaced {
            // A row that stays is hidden by the live run and removed by the
            // next read, or replaced by the end of that run.
            if let Err(e) = self.storage.delete_run_end(&key.0, key.1) {
                tracing::warn!(error = %e, session_id = %key.0, "session map: old end not removed");
            }
            self.session_map.run_ends.kept.remove(&key);
        }
    }

    /// Takes the completion card of the ended `/loop` of a session away. If
    /// that cannot be stored, the card stays and the status line says why.
    ///
    /// # Arguments
    ///
    /// * `session_id` - the session the loop ran in.
    pub fn acknowledge_loop(&mut self, session_id: &str) {
        self.acknowledge(session_id, RunKind::Loop);
    }

    /// Takes the completion card of the ended `/spec impl` run of a session
    /// away. If that cannot be stored, the card stays and the status line says
    /// why.
    ///
    /// # Arguments
    ///
    /// * `session_id` - the session the run was in.
    pub fn acknowledge_spec(&mut self, session_id: &str) {
        self.acknowledge(session_id, RunKind::Spec);
    }

    /// Takes the completion card of a run of `kind` away.
    fn acknowledge(&mut self, session_id: &str, kind: RunKind) {
        match self.storage.delete_run_end(session_id, kind) {
            Ok(_) => {
                let key = (session_id.to_string(), kind);
                self.session_map.run_ends.kept.remove(&key);
            }
            Err(e) => {
                tracing::warn!(error = %e, session_id, "session map: end not acknowledged");
                self.status = format!("[warn] Not acknowledged: {e}");
            }
        }
    }

    /// The report of `/spec coverage` on the spec of an ended `/spec impl` run,
    /// as its files stand now. Writes nothing to the session.
    ///
    /// # Arguments
    ///
    /// * `session_id` - the session the run was in.
    ///
    /// # Returns
    ///
    /// The report, as Markdown.
    ///
    /// # Errors
    ///
    /// Returns why there is no report: the session has no ended run, or the
    /// spec cannot be read.
    pub fn spec_coverage_report(&self, session_id: &str) -> Result<String, String> {
        let run = self.session_map.run_ends.spec_run(session_id);
        let run = run.ok_or("this session has no ended spec run")?;
        let id =
            SpecId::new(&run.spec_id).ok_or_else(|| format!("invalid spec ID: {}", run.spec_id))?;
        read_coverage(&SpecManager::new(&run.specs_root), &id)
    }
}

/// Reads spec `id` and reports which requirement is covered by which task.
///
/// Rendering lives in `Spec::coverage_report` (codemason-specs) so that
/// `/spec coverage`, the session map and the `spec_coverage` agent tool always
/// agree on format and status symbols.
///
/// # Arguments
///
/// * `manager` - the folder of specs.
/// * `id` - the spec.
///
/// # Returns
///
/// The report, as Markdown.
///
/// # Errors
///
/// Returns a message when the spec cannot be read.
// `session_map` re-exports it for `/spec coverage`, which `pub(super)` would not allow, and CI's
// dead-code lint refuses the `pub` that `redundant_pub_crate` suggests.
#[allow(clippy::redundant_pub_crate)]
pub(crate) fn read_coverage(manager: &SpecManager, id: &SpecId) -> Result<String, String> {
    let rt = tokio::runtime::Handle::try_current().map_err(|e| e.to_string())?;
    // reason: FUNC-015 nested-runtime bridge; converting to async is tracked in ANTIPAT M6.1
    tokio::task::block_in_place(|| rt.block_on(manager.read_spec(id)))
        .map(|spec| spec.coverage_report())
        .map_err(|e| codemason_specs::manager::read_failed(id.as_str(), &e))
}

//! `/loop pause`, `/loop resume`, `/loop stop` and `/loop status`, and the turn
//! that a loop runs in, whether it is new or goes on.
//!
//! Dependencies: `codemason-agent` for the loops themselves, `codemason-storage`
//! for the ones that are not over, and the session map for the ended ones.

use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};

use codemason_agent::agent::AgentInfo;
use codemason_agent::event::Event;
use codemason_agent::message::Message;
use codemason_agent::session::loop_resume::{LoopProgress, ResumeRefused, resume_prompt};
use codemason_agent::session::loop_state::LoopSpec;
use codemason_agent::session::loop_store::{PAUSED_BY_USER, TAKEN_OVER};
use codemason_storage::{LoopRunState, SavedLoop};

use crate::app::App;
use crate::app::state::{LogLevel, RollbackOfferState};
use crate::session_map::MapLoop;
use crate::status_text;

/// A word after `/loop` that acts on the loop of the session.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum LoopWord {
    /// Pauses the running loop.
    Pause,
    /// Goes on with the paused loop, or with the ended one.
    Resume,
    /// Ends the running or paused loop.
    Stop,
    /// Tells about the loop.
    Status,
}

impl LoopWord {
    /// The word that `args` is. With more after it, it is the name of an agent.
    pub(super) fn parse(args: &str) -> Option<Self> {
        match args.trim().to_ascii_lowercase().as_str() {
            "pause" => Some(Self::Pause),
            "resume" => Some(Self::Resume),
            "stop" => Some(Self::Stop),
            "status" => Some(Self::Status),
            _ => None,
        }
    }

    /// Whether it is of use only while the loop runs, so that it must not wait
    /// for the end of the turn.
    pub(super) const fn runs_mid_turn(self) -> bool {
        match self {
            Self::Pause | Self::Stop | Self::Status => true,
            Self::Resume => false,
        }
    }
}

/// What a loop that starts or goes on changed before it is known that it does.
#[derive(Debug, Clone)]
pub(super) struct PendingResume {
    /// The message that it showed.
    message_id: Option<String>,
    /// The offer to roll back that it withdrew.
    rollback: Option<RollbackOfferState>,
    /// Raised when the loop does not start or go on.
    refused: Arc<AtomicBool>,
}

/// Why a new loop does not start: the session got one since it was looked at.
const LOOP_WAS_FASTER: &str = "this session has another loop; `/loop status` says more";

/// How the loop of a turn begins.
pub(super) enum LoopStart {
    /// A new one.
    New(LoopSpec),
    /// The paused one of the session.
    Paused,
    /// One that has ended, from here.
    Ended(LoopProgress),
}

impl App {
    /// Does what `word` says with the loop of the session in view.
    pub(super) fn run_loop_word(&mut self, word: LoopWord) {
        let Some(id) = self.session.session_id.clone() else {
            self.status = status_text::NO_ACTIVE_SESSION.to_string();
            return;
        };
        match word {
            LoopWord::Pause => self.pause_loop(&id),
            LoopWord::Resume => self.resume_loop(&id),
            LoopWord::Stop => self.stop_loop(&id),
            LoopWord::Status => self.show_loop_status(&id),
        }
    }

    /// The stored loop of session `id`. One whose process is gone is paused
    /// first, so that it can be resumed.
    fn stored_loop(&self, id: &str) -> anyhow::Result<Option<SavedLoop>> {
        self.session_processor.pause_abandoned_loops()?;
        let loops = self.storage.saved_loops()?;
        Ok(loops.into_iter().find(|run| run.session_id == id))
    }

    /// [`Self::stored_loop`]; when it cannot be read, the status line says so.
    fn stored_loop_or_say(&mut self, id: &str) -> anyhow::Result<Option<SavedLoop>> {
        let stored = self.stored_loop(id);
        if let Err(e) = &stored {
            tracing::warn!(error = %e, session_id = id, "loop not read");
            self.status = format!("loop: it could not be read: {e}");
        }
        stored
    }

    /// Asks the running loop of session `id` to pause.
    fn pause_loop(&mut self, id: &str) {
        if self
            .session_processor
            .request_loop_pause(id, PAUSED_BY_USER)
        {
            self.status = status_text::LOOP_PAUSING.to_string();
            return;
        }
        let Ok(run) = self.stored_loop_or_say(id) else {
            return;
        };
        self.status = match run.map(|run| run.state) {
            None => status_text::LOOP_NONE_RUNS,
            Some(LoopRunState::Paused) => status_text::LOOP_IS_PAUSED,
            Some(LoopRunState::Running) => status_text::LOOP_RUNS_ELSEWHERE,
        }
        .to_string();
    }

    /// Ends the running loop of session `id` as Esc does, or the paused one.
    fn stop_loop(&mut self, id: &str) {
        if self.session_processor.request_loop_interrupt(id) {
            self.halt_running_agent();
            self.status = status_text::LOOP_STOPPING.to_string();
            return;
        }
        let Ok(run) = self.stored_loop_or_say(id) else {
            return;
        };
        // Its end offers to roll files back, and the turn may be writing them.
        let is_paused = |run: &SavedLoop| run.state == LoopRunState::Paused;
        if run.as_ref().is_some_and(is_paused) && self.session.turn_in_flight() {
            self.status = status_text::LOOP_STOP_NEEDS_END_OF_TURN.to_string();
            return;
        }
        // Its card is made from this when it has ended.
        if let Some(Ok(progress)) = run.as_ref().map(progress_of) {
            self.note_loop_start(id, &progress);
        }
        self.status = match run.map(|run| run.state) {
            None => status_text::LOOP_NONE_RUNS,
            Some(LoopRunState::Running) => status_text::LOOP_RUNS_ELSEWHERE,
            Some(LoopRunState::Paused) => {
                let processor = Arc::clone(&self.session_processor);
                let id = id.to_string();
                tokio::spawn(async move {
                    // Its end is an event. Without one, the session is told why.
                    let refused = match processor.stop_paused_loop(&id).await {
                        Ok(true) => return,
                        Ok(false) => ResumeRefused::Runs,
                        Err(refused) => refused,
                    };
                    processor.event_bus.publish(Event::AgentError {
                        session_id: id,
                        error: refused.to_string(),
                    });
                });
                status_text::LOOP_STOPPED
            }
        }
        .to_string();
    }

    /// Goes on with the loop of session `session_id`: with the paused one, else
    /// with the ended one whose card is still there. When it cannot, nothing
    /// changes and the status line says why.
    ///
    /// # Arguments
    ///
    /// * `session_id` - the session in view.
    pub fn resume_loop(&mut self, session_id: &str) {
        if self.session.session_id.as_deref() != Some(session_id) {
            self.status = status_text::NO_ACTIVE_SESSION.to_string();
            return;
        }
        if !self.can_start_loop() {
            return;
        }
        if self.session.turn_in_flight() || self.is_input_blocked() {
            self.status = status_text::LOOP_NEEDS_END_OF_TURN.to_string();
            return;
        }
        let Ok(stored) = self.stored_loop_or_say(session_id) else {
            return;
        };
        let (progress, start) = match stored {
            Some(run) if run.state == LoopRunState::Running => {
                self.status = status_text::LOOP_RUNS_ELSEWHERE.to_string();
                return;
            }
            Some(run) => match progress_of(&run) {
                Ok(progress) => (progress, LoopStart::Paused),
                Err(e) => {
                    self.status = format!("loop: it could not be read: {e}");
                    return;
                }
            },
            None => {
                let ended = crate::session_map::loop_run(self, session_id);
                let Some(progress) = ended.and_then(MapLoop::resumes_from) else {
                    self.status = status_text::LOOP_NOTHING_TO_RESUME.to_string();
                    return;
                };
                (progress.clone(), LoopStart::Ended(progress))
            }
        };
        // The next end offers the files from before the loop again.
        let rollback = self.session.pending_rollback.take();
        self.session_map.forget_paused_loop(session_id);
        self.note_loop_start(session_id, &progress);
        let shown = format!("[loop resumed] {}", progress.spec.goal);
        let agent = self.loop_dispatch_agent(&progress.spec);
        self.run_loop_turn(session_id, agent, shown, start, rollback);
    }

    /// Takes back what [`Self::run_loop_turn`] showed, when the loop did not start
    /// or go on: another process was faster, or it could not be read.
    ///
    /// # Returns
    ///
    /// Whether it was refused.
    pub(super) fn undo_refused_resume(&mut self) -> bool {
        let is_refused = |pending: &mut PendingResume| pending.refused.load(Ordering::Relaxed);
        let Some(pending) = self.session.pending_resume.take_if(is_refused) else {
            return false;
        };
        let shown = pending.message_id;
        self.session
            .messages
            .retain(|message| Some(&message.id) != shown.as_ref());
        self.reset_message_cache();
        if let Some(offer) = pending.rollback {
            self.session.pending_rollback = Some(RollbackOfferState {
                overwrite: None,
                ..offer
            });
        }
        if let Some(id) = self.session.session_id.clone() {
            self.forget_loop_start(&id);
        }
        true
    }

    /// The loop goes on: from now on its next end makes the offer to roll back.
    pub(super) fn on_loop_resumed(&mut self) {
        self.session.pending_resume = None;
        self.session.pending_rollback = None;
        self.forget_rollback_asks();
    }

    /// Lets an answered offer not come back any more, also when its files are
    /// still being compared: a loop has started since.
    pub(super) fn forget_rollback_asks(&mut self) {
        self.session.rollback_asks = Arc::default();
    }

    /// Whether a loop can start or go on in the session in view; if not, the
    /// status line says what is missing.
    pub(super) fn can_start_loop(&mut self) -> bool {
        let missing = if self.configured_provider.is_none() {
            status_text::LOOP_NEEDS_PROVIDER
        } else if self.session.selected_model.is_none() {
            status_text::LOOP_NEEDS_MODEL
        } else if self.session.session_id.is_none() {
            status_text::NO_ACTIVE_SESSION
        } else {
            return true;
        };
        self.status = missing.to_string();
        false
    }

    /// Why no new loop can start in the session in view: it has one that is not
    /// over. A loop that cannot be read does not stand in the way.
    pub(super) fn loop_in_the_way(&self) -> Option<String> {
        let id = self.session.session_id.as_deref()?;
        let run = match self.stored_loop(id) {
            Ok(run) => run?,
            Err(e) => {
                tracing::warn!(error = %e, session_id = id, "loop not read");
                return None;
            }
        };
        Some(match run.state {
            LoopRunState::Running => "the loop of this session is running already".to_string(),
            LoopRunState::Paused => "this session has a paused loop: go on with `/loop resume`, \
                                     or end it with `/loop stop`"
                .to_string(),
        })
    }

    /// Sends the message that a loop works on, as a turn of the session in view.
    ///
    /// The loop is registered in the task that sends the message, so that it is
    /// there before the first step. When that is refused, the turn ends and the
    /// status line says why.
    ///
    /// # Arguments
    ///
    /// * `session_id` - the session in view.
    /// * `agent` - what drives the loop.
    /// * `shown` - the message as the transcript shows it.
    /// * `start` - how the loop begins.
    /// * `rollback` - the withdrawn offer to roll back, which is open again when the
    ///   loop is refused.
    pub(super) fn run_loop_turn(
        &mut self,
        session_id: &str,
        agent: AgentInfo,
        shown: String,
        start: LoopStart,
        rollback: Option<RollbackOfferState>,
    ) {
        let short = crate::app::helpers::truncate_to_char_boundary(&shown, 120).to_string();
        self.push_log_no_agent(LogLevel::Info, format!("loop started: {short}"));
        let message = Message::user_text(session_id, shown);
        let message_id = Some(message.id.clone());
        self.session.messages.push(message);
        self.schedule_context_snapshot_refresh();
        self.set_status_working("loop running");
        self.session.stream_in_bytes = 0;
        self.session.stream_out_bytes = 0;
        self.trim_messages_if_needed();

        if matches!(start, LoopStart::New(_)) {
            self.forget_rollback_asks();
        }

        let id = session_id.to_string();
        let processor = Arc::clone(&self.session_processor);
        let flag = Arc::new(AtomicBool::new(false));
        self.session.cancel_flag = Some(Arc::clone(&flag));
        let was_refused = Arc::new(AtomicBool::new(false));
        let refusal = Arc::clone(&was_refused);
        self.session.pending_resume = Some(PendingResume {
            message_id,
            rollback,
            refused: was_refused,
        });
        tokio::spawn(async move {
            let message = match start {
                LoopStart::New(spec) => {
                    let goal = spec.goal.clone();
                    if processor.start_loop(&id, spec).await {
                        Ok(goal)
                    } else {
                        Err(LOOP_WAS_FASTER.to_string())
                    }
                }
                LoopStart::Paused => {
                    let from = processor.resume_paused_loop(&id).await;
                    from.map(|from| resume_prompt(&from))
                        .map_err(|refused| refused.to_string())
                }
                LoopStart::Ended(from) => {
                    let from = processor.resume_ended_loop(&id, from).await;
                    from.map(|from| resume_prompt(&from))
                        .map_err(|refused| refused.to_string())
                }
            };
            let message = match message {
                Ok(message) => message,
                Err(refused) => {
                    // The session is free again once this lets go of the turn.
                    drop(flag);
                    refusal.store(true, Ordering::Relaxed);
                    processor.event_bus.publish(Event::AgentError {
                        session_id: id,
                        error: refused,
                    });
                    return;
                }
            };
            let turn = processor.process_message(&id, &message, &agent, flag);
            if let Err(e) = codemason_agent::desk::in_app(turn).await {
                // Escalate above debug: the user already saw "loop running",
                // so a silent swallow here would leave the loop apparently
                // running while the goal message never processed.
                tracing::error!(error = %e, "Failed to process loop goal message");
            }
        });
    }

    /// Writes what is known of the loop of session `id` to the transcript.
    fn show_loop_status(&mut self, id: &str) {
        let Ok(stored) = self.stored_loop_or_say(id) else {
            return;
        };
        let report = match stored {
            Some(run) => stored_report(&run),
            None => crate::session_map::loop_run(self, id).map_or_else(
                || "This session has no loop. `/loop` starts one.".to_string(),
                ended_report,
            ),
        };
        // A turn can be writing its answer meanwhile.
        self.on_report_block(&format!("From: /loop status\n\n{report}"));
        self.status = status_text::LOOP_STATUS.to_string();
    }

    /// Tells the session in view that its loop is paused.
    pub(super) fn on_loop_paused(&mut self, reason: &str, iterations: u64) {
        let count = crate::app::helpers::plural(iterations, "iteration");
        let next = if reason == TAKEN_OVER {
            "`/loop status` says whether it runs there."
        } else {
            "Go on with `/loop resume`, or end it with `/loop stop`."
        };
        self.on_report_block(&format!(
            "[..] Goal loop paused - {count}\nReason: {reason}\n{next}"
        ));
        self.push_log_no_agent(LogLevel::Info, format!("loop paused * {count} * {reason}"));
        self.status = status_text::LOOP_IS_PAUSED.to_string();
    }
}

/// How far a stored loop has come.
// The session map uses it, which `pub(super)` would not allow, and CI's dead-code lint refuses the
// `pub` that `redundant_pub_crate` suggests.
#[allow(clippy::redundant_pub_crate)]
pub(crate) fn progress_of(run: &SavedLoop) -> serde_json::Result<LoopProgress> {
    Ok(LoopProgress {
        spec: serde_json::from_str(&run.spec)?,
        steps: run.steps,
        tokens: run.tokens,
        last_check: run.last_check.clone(),
    })
}

/// `/loop status` of a loop that is not over.
fn stored_report(run: &SavedLoop) -> String {
    let spec = serde_json::from_str::<LoopSpec>(&run.spec).unwrap_or_default();
    let state = match run.state {
        LoopRunState::Running => "running".to_string(),
        LoopRunState::Paused => match &run.pause_reason {
            Some(reason) => format!("paused - {reason}"),
            None => "paused".to_string(),
        },
    };
    let last_check = run.last_check.as_deref();
    let mut report = report(&spec, &state, run.steps, Some(run.tokens), last_check);
    report.push_str(match run.state {
        LoopRunState::Running => "\n`/loop pause` pauses it, `/loop stop` ends it.",
        LoopRunState::Paused => "\n`/loop resume` goes on with it, `/loop stop` ends it.",
    });
    report
}

/// `/loop status` of a loop that has ended, or that runs and is not stored.
fn ended_report(run: &MapLoop) -> String {
    let state = run.end.as_ref().map_or_else(
        || "running".to_string(),
        |end| {
            let steps = u64::from(run.steps);
            let how = crate::session_map::loop_text(&end.status, steps, end.reason.as_deref());
            format!("ended - {how}")
        },
    );
    let last_check = run.last_check.as_deref();
    let mut report = report(&run.spec, &state, run.steps, run.tokens, last_check);
    if run.resumes_from().is_some() {
        report.push_str("\n`/loop resume` goes on with it.");
    }
    report
}

/// The lines that every `/loop status` has.
fn report(
    spec: &LoopSpec,
    state: &str,
    steps: u32,
    tokens: Option<u64>,
    last_check: Option<&str>,
) -> String {
    let of = |limit: Option<u64>| limit.map_or_else(String::new, |limit| format!(" of {limit}"));
    let mut report = format!(
        "- Goal: {}\n- State: {state}\n- Steps: {steps}{}\n",
        spec.goal,
        of(spec.max_steps.map(u64::from))
    );
    if let Some(tokens) = tokens {
        report.push_str(&format!("- Tokens: {tokens}{}\n", of(spec.cost_limit)));
    }
    if let Some(last_check) = last_check {
        report.push_str(&format!("- Last check: {last_check}\n"));
    }
    report
}

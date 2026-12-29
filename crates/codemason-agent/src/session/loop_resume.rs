//! Going on with a `/loop` that is paused or has ended, and stopping a paused
//! one.
//!
//! A paused loop is taken from the database, by one process only. An ended one
//! is resumed from what the caller knows about it (its completion card). Either
//! goes on with its counts, and with the files from before it, so that rolling
//! back still works after a restart.
//!
//! Dependencies: [`SessionProcessor`] for the state of the running loops,
//! [`crate::session::loop_store`] for the row and the files.

use std::time::{Duration, Instant};

use thiserror::Error;

use crate::event::Event;
use crate::goal::check_as_data;
use crate::session::loop_capture::{LoopCapture, git_state};
use crate::session::loop_state::{LoopSpec, LoopTracker, StopCondition};
use crate::session::loop_store::{LoopStore, PAUSED_BY_CRASH, stale_before};
use crate::session::processor::SessionProcessor;
use crate::storage::{LoopRunState, SavedLoop, Storage};

/// Said with the offer to roll back, when the files are those from before the
/// loop.
const NOTE_WHILE_PAUSED: &str = "Changes made while the loop was paused are rolled back too.";
/// How long closing the app waits for the files of its loops to be read.
const READ_ON_QUIT: Duration = Duration::from_secs(1);
/// Said with the offer to roll back, when it is not known what those changes are.
const NOTE_UNCERTAIN: &str = "It is not known which files the loop changed and which were \
    changed while it did not run, for example because codemason stopped unexpectedly.";
/// Said with the offer to roll back, when those files are gone.
const NOTE_FROM_RESUME: &str =
    "This goes back to when the loop was resumed: the files from before it are not kept any more.";

/// How far a loop had come that goes on now.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct LoopProgress {
    /// The loop, with the budgets that apply.
    pub spec: LoopSpec,
    /// Its steps so far.
    pub steps: u32,
    /// Its tokens so far.
    pub tokens: u64,
    /// Why the last goal check found the goal not met.
    pub last_check: Option<String>,
}

/// What became of the row of a loop that starts.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum NewLoop {
    /// It is in the database, as this process's.
    Stored,
    /// Storage failed. The loop runs all the same, but not across a restart.
    NotStored,
    /// The session has a loop already, which can be another process's.
    Refused,
}

/// Why a loop does not go on.
#[derive(Debug, Clone, PartialEq, Eq, Error)]
pub enum ResumeRefused {
    /// The session has no paused loop.
    #[error("there is no loop to resume in this session")]
    NothingToResume,
    /// The loop of the session runs, here or in another process.
    #[error("the loop of this session is running already")]
    Runs,
    /// The loop cannot be read or stored.
    #[error("the loop could not be read: {0}")]
    Storage(String),
}

/// The message to the agent of a loop that goes on.
///
/// # Arguments
///
/// * `from` - how far the loop had come.
#[must_use]
pub fn resume_prompt(from: &LoopProgress) -> String {
    let mut prompt = format!(
        "Go on with this goal: {}\n\nYour work on it was interrupted. Files may have changed \
         since then, so look at them again before you go on.",
        from.spec.goal
    );
    if let Some(reason) = &from.last_check {
        let finding = format!("The last check found that the goal was not met: {reason}");
        prompt.push_str("\n\n");
        prompt.push_str(&check_as_data(&finding));
    }
    prompt
}

impl SessionProcessor {
    /// Go on with the paused loop of `session_id`. It runs once the caller sends
    /// [`resume_prompt`] as the next message.
    ///
    /// # Arguments
    ///
    /// * `session_id` - the session of the loop.
    ///
    /// # Returns
    ///
    /// How far it had come.
    ///
    /// # Errors
    ///
    /// Returns why it does not go on; nothing has changed then.
    pub async fn resume_paused_loop(
        &self,
        session_id: &str,
    ) -> Result<LoopProgress, ResumeRefused> {
        let run = self.claim_loop(session_id).await?;
        let spec = match serde_json::from_str::<LoopSpec>(&run.spec) {
            Ok(spec) => spec,
            Err(e) => {
                let reason = format!("it cannot be read: {e}");
                let storage = self.session_manager.storage();
                self.loop_store.pause(storage, session_id, &reason).await;
                return Err(ResumeRefused::Storage(e.to_string()));
            }
        };
        let progress = LoopProgress {
            spec,
            steps: run.steps,
            tokens: run.tokens,
            last_check: run.last_check,
        };
        self.go_on(session_id, &progress, true).await;
        Ok(progress)
    }

    /// Go on with a loop of `session_id` that has ended; see
    /// [`Self::resume_paused_loop`].
    ///
    /// # Arguments
    ///
    /// * `session_id` - the session of the loop.
    /// * `from` - how far it had come. The budgets that it leaves open are those
    ///   of the settings.
    ///
    /// # Errors
    ///
    /// Returns [`ResumeRefused::Runs`] when the session has a loop that has not
    /// ended.
    pub async fn resume_ended_loop(
        &self,
        session_id: &str,
        from: LoopProgress,
    ) -> Result<LoopProgress, ResumeRefused> {
        if self.loop_active(session_id).await {
            return Err(ResumeRefused::Runs);
        }
        let progress = LoopProgress {
            spec: self.with_loop_defaults(from.spec),
            ..from
        };
        // Another process can resume the same loop now: the insert decides.
        let is_stored = match self.store_new_loop(session_id, &progress).await {
            NewLoop::Stored => true,
            NewLoop::NotStored => false,
            NewLoop::Refused => return Err(ResumeRefused::Runs),
        };
        self.go_on(session_id, &progress, is_stored).await;
        Ok(progress)
    }

    /// End the paused loop of `session_id` as `interrupted`, with the offer to
    /// roll back what it has changed.
    ///
    /// # Returns
    ///
    /// `false` when the session has no paused loop.
    ///
    /// # Errors
    ///
    /// Returns an error when the loop cannot be read.
    pub async fn stop_paused_loop(&self, session_id: &str) -> Result<bool, ResumeRefused> {
        let run = match self.claim_loop(session_id).await {
            Ok(run) => run,
            Err(ResumeRefused::Storage(e)) => return Err(ResumeRefused::Storage(e)),
            Err(ResumeRefused::NothingToResume | ResumeRefused::Runs) => return Ok(false),
        };
        // One that cannot be read must end too.
        let spec = serde_json::from_str(&run.spec).unwrap_or_default();
        let tracker = LoopTracker::resumed(&spec, run.steps, run.tokens);
        let capture = self.capture_from_before(session_id).await;
        let working_dir = self.loop_working_dir(session_id);
        self.arm_loop(session_id, spec, tracker, capture, true)
            .await;
        self.terminate_loop_inner(
            session_id,
            StopCondition::HumanIntervention,
            None,
            None,
            Some("stopped while it was paused".to_string()),
            Some(&working_dir),
        )
        .await;
        Ok(true)
    }

    /// Pause every running loop because the app closes. It blocks: the runtime
    /// that would run a task for it is about to go.
    pub fn pause_loops_on_quit(&self) {
        let running: Vec<String> = self.active_loop_interrupts.read().keys().cloned().collect();
        let storage = self.session_manager.storage();
        // For all of them: the window waits for this.
        let deadline = Instant::now() + READ_ON_QUIT;
        for session_id in &running {
            // Before the pause, so that nothing else runs the loop yet.
            if let Ok(captures) = self.active_loop_captures.try_read()
                && let Some(snapshot) = captures.get(session_id).and_then(|c| c.snapshot.as_ref())
                && !self.loop_store.is_lost_now(storage, session_id)
            {
                let limit = deadline.saturating_duration_since(Instant::now());
                self.loop_store
                    .leave_files_on_quit(storage, session_id, snapshot.clone(), limit);
            }
            // The loop stops without an end where it finds the request.
            self.loop_store.pause_on_quit(storage, session_id);
            self.request_loop_pause(session_id, crate::session::loop_store::PAUSED_BY_QUIT);
        }
    }

    /// Pause the stored loops whose process is gone. Those of this one are alive,
    /// also when the machine has slept and they could not say so.
    ///
    /// # Returns
    ///
    /// How many were paused.
    ///
    /// # Errors
    ///
    /// Returns an error when the database cannot be read or written.
    pub fn pause_abandoned_loops(&self) -> anyhow::Result<usize> {
        self.pause_abandoned_loops_at(chrono::Utc::now().timestamp_millis())
    }

    /// [`Self::pause_abandoned_loops`] at `now_ms`, in epoch milliseconds; tests
    /// choose the time.
    ///
    /// # Errors
    ///
    /// Returns an error when the database cannot be read or written.
    #[doc(hidden)]
    pub fn pause_abandoned_loops_at(&self, now_ms: i64) -> anyhow::Result<usize> {
        let trusts_silence = self.loop_store.trusts_silence(now_ms);
        let stale_before_ms = stale_before(now_ms);
        let storage = self.session_manager.storage();
        // The window calls this every few seconds, and a write can wait for another
        // process.
        if !trusts_silence || !storage.has_abandoned_loops(stale_before_ms)? {
            return Ok(0);
        }
        self.loop_store.beat_all(storage)?;
        storage.pause_abandoned_loops(stale_before_ms, PAUSED_BY_CRASH)
    }

    /// The stored loop of `session_id`, whoever runs it.
    async fn saved_loop(&self, session_id: &str) -> Result<Option<SavedLoop>, ResumeRefused> {
        let id = session_id.to_string();
        let find = move |storage: &crate::storage::Storage| {
            let loops = storage.saved_loops()?;
            Ok(loops.into_iter().find(|run| run.session_id == id))
        };
        let found = self.storage_op(find).await;
        found.map_err(|e| ResumeRefused::Storage(format!("{e:#}")))
    }

    /// Take the paused loop of `session_id` for this process.
    async fn claim_loop(&self, session_id: &str) -> Result<SavedLoop, ResumeRefused> {
        let storage = self.session_manager.storage();
        let claimed = self.loop_store.claim(storage, session_id).await;
        if let Some(run) = claimed.map_err(|e| ResumeRefused::Storage(format!("{e:#}")))? {
            return Ok(run);
        }
        let runs = self
            .saved_loop(session_id)
            .await?
            .is_some_and(|run| run.state == LoopRunState::Running);
        Err(if runs || self.loop_active(session_id).await {
            ResumeRefused::Runs
        } else {
            ResumeRefused::NothingToResume
        })
    }

    /// Register a loop that goes on, and announce it.
    async fn go_on(&self, session_id: &str, from: &LoopProgress, is_stored: bool) {
        let tracker = LoopTracker::resumed(&from.spec, from.steps, from.tokens);
        let capture = self.capture_from_before(session_id).await;
        self.arm_loop(session_id, from.spec.clone(), tracker, capture, is_stored)
            .await;
        if let Some(reason) = &from.last_check {
            self.loop_store.set_last_check(session_id, reason);
        }
        tracing::info!(session_id = %session_id, steps = from.steps, "goal-driven loop resumed");
        self.event_bus.publish(Event::LoopResumed {
            session_id: session_id.to_string(),
            iterations: u64::from(from.steps),
        });
    }

    /// The files from before the loop of `session_id`: the stored ones, which
    /// another process may have written, or those in memory. Without either,
    /// rolling back goes to now, and the offer says so.
    async fn capture_from_before(&self, session_id: &str) -> LoopCapture {
        let captures = self.active_loop_captures.read().await;
        let in_memory = captures.get(session_id).cloned();
        drop(captures);
        let storage = self.session_manager.storage();
        let found = self
            .loop_store
            .newest_capture(storage, session_id, in_memory)
            .await;
        let note = match &found {
            Some(LoopCapture {
                snapshot: Some(snapshot),
                ..
            }) => {
                let (id, snapshot) = (session_id.to_string(), snapshot.clone());
                let find =
                    move |storage: &Storage| Ok(LoopStore::find_files(storage, &id, &snapshot));
                let files = self.storage_op(find).await;
                let is_known = files.is_ok_and(|files| {
                    let is_known = !files.is_uncertain;
                    self.loop_store.keep_files(session_id, files);
                    is_known
                });
                Some(if is_known {
                    NOTE_WHILE_PAUSED
                } else {
                    NOTE_UNCERTAIN
                })
            }
            // It has changed nothing yet, so there is nothing to tell.
            Some(_) => None,
            None => Some(NOTE_FROM_RESUME),
        };
        self.loop_store.set_note(session_id, note);
        match found {
            Some(capture) => capture,
            None => LoopCapture {
                snapshot: None,
                git: git_state(&self.loop_working_dir(session_id)).await,
            },
        }
    }
}

//! The rules for what runs next.
//!
//! [`RunState`] is fed finished steps one at a time and reports which steps
//! should be running or waiting. It stores only results and derives the rest,
//! so feeding a fresh state the same results in the same order gives the same
//! answers. It does no I/O and knows nothing about time or limits. Depends
//! only on [`crate::model`].

use std::collections::BTreeMap;
use std::sync::Arc;

use crate::model::{Exit, Step, Workflow};

/// How a run ended.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Outcome {
    /// Every path ended successfully.
    Completed,
    /// A step finished with a bad exit that no link handles.
    Failed {
        /// The step that failed the run.
        step: String,
        /// The exit it finished with.
        exit: Exit,
    },
}

/// What a template that reads a step's output should see.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum OutputView {
    /// The output of the step's most recent finished attempt.
    Latest,
    /// The step was skipped; see [`crate::skipped_output`].
    Skipped,
    /// The step has no output yet: insert an empty string.
    Empty,
}

/// Why a result could not be applied.
#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
pub enum StateError {
    /// The workflow has no such step.
    #[error("unknown step `{0}`")]
    UnknownStep(String),
    /// This kind of step cannot finish with that exit.
    #[error("step `{step}` has no exit `{}`", .exit.as_str())]
    WrongExit {
        /// The step.
        step: String,
        /// The exit it does not have.
        exit: Exit,
    },
    /// The step should not be running now.
    #[error("step `{0}` is not active")]
    NotActive(String),
}

/// Where one step stands, given the results so far.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Status {
    /// Finished with this exit.
    Finished(Exit),
    /// Every incoming link is dead.
    Skipped,
    /// Should be running or waiting.
    Active,
    /// An incoming link is still undecided.
    Pending,
}

/// The progress of one run, rebuilt exactly by applying the same results in
/// the same order. Expects a workflow that [`crate::validate()`] accepts.
#[derive(Debug, Clone)]
pub struct RunState {
    workflow: Arc<Workflow>,
    /// Exit of each finished step; a loop reset removes its entries.
    finished: BTreeMap<String, Exit>,
    /// Contradicted attempts so far of each repeating check.
    used: BTreeMap<String, u32>,
    /// The step that failed the run, with its exit.
    failure: Option<(String, Exit)>,
}

impl RunState {
    /// Start a run of `workflow` with nothing finished.
    pub fn new(workflow: Arc<Workflow>) -> Self {
        Self {
            workflow,
            finished: BTreeMap::new(),
            used: BTreeMap::new(),
            failure: None,
        }
    }

    /// Record that `step` finished with `exit`.
    ///
    /// After the run has failed, the result of a step that was active at that
    /// moment is accepted and changes nothing.
    ///
    /// # Errors
    /// [`StateError`] when the step is unknown, cannot have that exit, or
    /// should not be running. The state is then unchanged.
    pub fn apply(&mut self, step: &str, exit: Exit) -> Result<(), StateError> {
        let workflow = Arc::clone(&self.workflow);
        let Some(kind) = workflow.steps.get(step) else {
            return Err(StateError::UnknownStep(step.to_owned()));
        };
        if !kind.exits().contains(&exit) {
            return Err(StateError::WrongExit {
                step: step.to_owned(),
                exit,
            });
        }
        if self.statuses().get(step) != Some(&Status::Active) {
            return Err(StateError::NotActive(step.to_owned()));
        }
        if self.failure.is_some() {
            return Ok(());
        }
        if exit == Exit::Contradicted
            && let Step::Check {
                repeat: Some(repeat),
                ..
            } = kind
        {
            let used = self.used.entry(step.to_owned()).or_default();
            *used += 1;
            if *used < repeat.max_attempts {
                let body = workflow.loop_body(step);
                self.finished.retain(|id, _| !body.contains(id.as_str()));
                // Inner loops start over; this check keeps its own count.
                self.used
                    .retain(|id, _| id == step || !body.contains(id.as_str()));
                return Ok(());
            }
        }
        self.finished.insert(step.to_owned(), exit);
        let linked = workflow
            .links
            .iter()
            .any(|l| l.from == step && l.on == exit);
        if !linked && !ends_well(exit) {
            self.failure = Some((step.to_owned(), exit));
        }
        Ok(())
    }

    /// The steps that should be running or waiting now, in
    /// [`Workflow::step_order`]. Empty once the run has an outcome.
    pub fn active(&self) -> Vec<String> {
        if self.failure.is_some() {
            return Vec::new();
        }
        let statuses = self.statuses();
        self.workflow
            .step_order()
            .into_iter()
            .filter(|id| statuses.get(id) == Some(&Status::Active))
            .map(str::to_owned)
            .collect()
    }

    /// How the run ended, or `None` while a step is still active.
    ///
    /// A failure is reported at once, even if other steps are still running.
    pub fn outcome(&self) -> Option<Outcome> {
        match &self.failure {
            Some((step, exit)) => Some(Outcome::Failed {
                step: step.clone(),
                exit: *exit,
            }),
            None => self.active().is_empty().then_some(Outcome::Completed),
        }
    }

    /// What a template reading the output of `step` should see now.
    ///
    /// A repeating check that sent its loop back stays [`OutputView::Latest`]
    /// while its next attempt is undecided, so the steps it repeats can read why.
    /// An id that is not in the workflow returns [`OutputView::Empty`].
    pub fn output_view(&self, step: &str) -> OutputView {
        if self.finished.contains_key(step) {
            return OutputView::Latest;
        }
        match self.statuses().get(step) {
            Some(Status::Skipped) => OutputView::Skipped,
            Some(Status::Finished(_) | Status::Active | Status::Pending) | None => {
                if self.used.contains_key(step) {
                    OutputView::Latest
                } else {
                    OutputView::Empty
                }
            }
        }
    }

    /// The exit `step` finished with, unless a repeat has since reset it.
    pub(crate) fn finished_exit(&self, step: &str) -> Option<Exit> {
        self.finished.get(step).copied()
    }

    /// How many attempts of the repeating check `step` were contradicted.
    pub(crate) fn attempts_used(&self, step: &str) -> u32 {
        self.used.get(step).copied().unwrap_or(0)
    }

    /// The status of every step, derived in one walk because
    /// [`Workflow::step_order`] puts the source of a link before its target.
    ///
    /// After a failure this keeps describing the moment before it: the failed
    /// step counts as undecided, so its dead links cannot make a join look
    /// active that never started.
    fn statuses(&self) -> BTreeMap<&str, Status> {
        let mut statuses: BTreeMap<&str, Status> = BTreeMap::new();
        for id in self.workflow.step_order() {
            let status = match (&self.failure, self.finished.get(id)) {
                (Some((failed, _)), _) if failed == id => Status::Pending,
                (_, Some(exit)) => Status::Finished(*exit),
                (_, None) => self.unfinished_status(id, &statuses),
            };
            statuses.insert(id, status);
        }
        statuses
    }

    /// The status of an unfinished step, from the `statuses` of the steps before it.
    fn unfinished_status(&self, id: &str, statuses: &BTreeMap<&str, Status>) -> Status {
        let mut linked = false;
        let mut fired = false;
        for link in self.workflow.links.iter().filter(|l| l.to == id) {
            linked = true;
            match statuses.get(link.from.as_str()) {
                Some(Status::Finished(exit)) => fired |= *exit == link.on,
                Some(Status::Skipped) => {}
                Some(Status::Active | Status::Pending) | None => return Status::Pending,
            }
        }
        if fired || !linked {
            Status::Active
        } else {
            Status::Skipped
        }
    }
}

/// True for the exits that end a path successfully when nothing is linked to them.
const fn ends_well(exit: Exit) -> bool {
    match exit {
        Exit::Done | Exit::Confirmed | Exit::Approved | Exit::Answered | Exit::Yes | Exit::No => {
            true
        }
        Exit::Failed | Exit::Contradicted | Exit::Uncertain | Exit::Rejected | Exit::Declined => {
            false
        }
    }
}

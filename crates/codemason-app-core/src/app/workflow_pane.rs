//! Keeping the workflow pane current: opening it, choosing a run, reading that
//! run in the background, and acting on it.
//!
//! A read is a task on the tokio runtime, because
//! [`WorkflowService`](codemason_agent::workflow::WorkflowService) is async. It
//! leaves its result in a slot; the housekeeping pass moves the result into
//! [`WorkflowPane`](crate::workflow_pane::WorkflowPane) and starts the next
//! read. An action is a task too, and the same pass adopts its result. Neither
//! reads storage on the calling thread.
//!
//! Only a person approves a step: [`App::request_workflow_action`] is for a
//! press in a frontend, and no tool, event, command or route may call it.

use std::path::PathBuf;
use std::sync::{Arc, PoisonError};
use std::time::Instant;

use codemason_agent::workflow::{
    Decided, DisplayStatus, PromptMode, Reply, RunHandle, RunHead, WorkflowError, WorkflowService,
};
use codemason_storage::{CancelOutcome, WorkflowRunRow};

use super::App;
use super::command_place::MainOutcome;
use crate::app::state::LogLevel;
use crate::workflow_pane::{
    ActionResult, EndedAction, ItemKey, ItemOutput, PaneRead, RunView, RunningAction,
    WorkflowPaneAction,
};

/// How many runs the pane offers.
const LISTED_RUNS: usize = 20;

impl App {
    /// Show a run in the Workflow tab, which comes to the front.
    ///
    /// # Arguments
    ///
    /// * `run` - the run to show, by its id or enough of its start to be
    ///   unique; `None` for the newest run of the workflow's folder.
    pub fn open_workflow_pane(&mut self, run: Option<String>) {
        self.note_main_outcome(MainOutcome::Shown);
        self.workflow_pane.shown = true;
        self.workflow_pane.raise = true;
        // What was asked for last is what is shown.
        self.workflow_editor.raise = false;
        self.workflow_editor.asked_for = false;
        self.workflow_pane.select(run);
        self.refresh_workflow_pane();
    }

    /// Show a run in the Workflow tab because a person has asked for it: the tab comes
    /// to the front with the keyboard. What was typed about the run stays when the tab
    /// has it open already.
    ///
    /// # Arguments
    ///
    /// * `run` - the full id of the run.
    pub fn go_to_workflow_run(&mut self, run: &str) {
        let pane = &mut self.workflow_pane;
        if pane.selected_run.as_deref() == Some(run) {
            pane.raise = true;
            // What was asked for last is what is shown.
            self.workflow_editor.raise = false;
            self.workflow_editor.asked_for = false;
        } else {
            self.open_workflow_pane(Some(run.to_string()));
        }
        self.workflow_pane.asked_for = true;
    }

    /// Show another run in the workflow pane. Clears the view, the selected
    /// step and the note, which belong to the run shown before.
    ///
    /// # Arguments
    ///
    /// * `id` - the run's id.
    pub fn select_workflow_run(&mut self, id: String) {
        self.workflow_pane.select(Some(id));
        self.refresh_workflow_pane();
    }

    /// Adopt a finished read of the workflow pane, and start the next one when
    /// it is due: after a run reported a change, after a session of another
    /// folder got the focus, and every 3 seconds. A hidden pane starts none.
    ///
    /// Called from the housekeeping pass. There is one read at a time; what
    /// changes during a read is read again after it. Outside a tokio runtime
    /// nothing is started, and the next pass does it.
    pub fn refresh_workflow_pane(&mut self) {
        let landed = self
            .workflow_pane
            .slot
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .take();
        let folder = self.workflow_folder();
        if let Some(read) = landed {
            self.workflow_pane.adopt(read, &folder);
            self.drop_answered_forms();
        }
        let due = self
            .workflow_pane
            .next_read(&folder)
            .is_some_and(|at| at <= Instant::now());
        if !due || self.workflow_pane.is_reading() {
            return;
        }
        let Ok(runtime) = tokio::runtime::Handle::try_current() else {
            return;
        };
        self.workflow_pane.read_at = Some(Instant::now());
        self.workflow_pane.read_again = false;
        self.workflow_pane.read_folder.clone_from(&folder);
        if let Some(ended) = &mut self.workflow_pane.ended_action {
            ended.read_since = true;
        }
        let service = self.workflow_service();
        let asked = self.workflow_pane.selected_run.clone();
        let is_opened = self.workflow_pane.is_opened;
        let item = self.workflow_pane.selected_item().cloned();
        let slot = Arc::clone(&self.workflow_pane.slot);
        runtime.spawn(async move {
            let read = read_pane(service, asked, is_opened, folder, item).await;
            *slot.lock().unwrap_or_else(PoisonError::into_inner) = Some(read);
        });
    }

    /// Do `action` on the shown run, in the background. Selecting something
    /// else meanwhile does not change what it is done on.
    ///
    /// Ignored while [`Self::workflow_actions_blocked`] and when the run does
    /// not allow it.
    /// A refusal is shown in
    /// [`action_error`](crate::workflow_pane::WorkflowPane::action_error).
    ///
    /// Only for what a person pressed; see the module docs.
    ///
    /// # Arguments
    ///
    /// * `action` - what to do; a decision names its step and the attempt that
    ///   was shown.
    pub fn request_workflow_action(&mut self, action: WorkflowPaneAction) {
        if self.workflow_actions_blocked() {
            return;
        }
        let Some(view) = self.workflow_pane.run.as_ref() else {
            return;
        };
        if !view.allows(&action) {
            return;
        }
        let Ok(runtime) = tokio::runtime::Handle::try_current() else {
            tracing::error!("a workflow action was requested outside the runtime");
            return;
        };
        let run = &view.report.run;
        let (run_id, run_session) = (run.id.clone(), run.run_session_id.clone());
        let note = match &action {
            WorkflowPaneAction::Approve { note, .. } | WorkflowPaneAction::Reject { note, .. } => {
                Some(note.clone())
            }
            WorkflowPaneAction::Answer { .. }
            | WorkflowPaneAction::Decline { .. }
            | WorkflowPaneAction::Cancel
            | WorkflowPaneAction::Resume => None,
        };
        // A live runner keeps the run, and the session that shows it.
        let continues =
            action != WorkflowPaneAction::Cancel && view.report.status != DisplayStatus::Running;
        let run = run.clone();
        let viewer = self.workflow_action_viewer();
        // The service has the folder of now, not the one that the workflow had
        // when the view was read: that of the main tab follows the selection.
        let service = self.workflow_service();
        let task = runtime.spawn(act(service, run, action));
        self.workflow_pane.action_error = None;
        self.workflow_pane.action = Some(RunningAction {
            run_id,
            run_session,
            viewer,
            continues,
            run_ended: false,
            note,
            task,
        });
    }

    /// Drop the drafts of the shown run whose form waits no more, as it was read.
    fn drop_answered_forms(&mut self) {
        let Some(view) = &self.workflow_pane.run else {
            return;
        };
        let run = &view.report.run.run_session_id;
        self.workflow_forms
            .retain(|draft, _| draft.run != *run || view.still_asks(draft));
    }

    /// Whether an action of the workflow pane runs, or its result is not
    /// adopted yet. See [`Self::workflow_actions_blocked`] for whether another
    /// can start.
    #[must_use]
    pub fn workflow_action_running(&self) -> bool {
        self.workflow_pane.action.is_some()
    }

    /// Whether the shown run takes no action now: one runs, or the run is
    /// still shown as it was before the last one. Buttons are disabled
    /// meanwhile, so that a second click does not act on an old view.
    #[must_use]
    pub fn workflow_actions_blocked(&self) -> bool {
        self.workflow_action_running() || self.workflow_pane.is_outdated()
    }

    /// Adopt the result of a finished action of the workflow pane: follow a
    /// run that continues here, show a refusal, and read the run again.
    ///
    /// Called from the housekeeping pass, also while the pane is hidden.
    pub(crate) async fn poll_workflow_action(&mut self) {
        let finished = |action: &mut RunningAction| action.task.is_finished();
        let Some(action) = self.workflow_pane.action.take_if(finished) else {
            return;
        };
        self.workflow_pane.read_again = true;
        self.workflow_pane.ended_action = Some(EndedAction {
            run_id: action.run_id.clone(),
            read_since: false,
        });
        let result = match action.task.await {
            Ok(result) => result.map_err(|e| e.to_string()),
            Err(e) => {
                tracing::error!(run = %action.run_id, error = %e, "a workflow action died");
                Err("The action stopped unexpectedly. The run may have changed.".to_string())
            }
        };
        let selected = self.workflow_pane.selected_run.as_deref() == Some(&*action.run_id);
        let text = match result {
            Ok((text, result)) => {
                // No event tells of a decision for a runner in another process.
                self.read_waiting_runs();
                match result {
                    ActionResult::Done => {}
                    // Its last event is handled, so nothing would remove the link.
                    ActionResult::Continued(..) if action.run_ended => {}
                    ActionResult::Continued(handle, run) => {
                        let service = self.workflow_service();
                        self.link_workflow_run(service, handle, *run, &action.viewer);
                    }
                    ActionResult::Stopped => self.forget_workflow_run(&action.run_session),
                }
                // Another note can have been typed since.
                if selected && action.note.as_ref() == Some(&self.workflow_pane.note) {
                    self.workflow_pane.note.clear();
                }
                text
            }
            Err(e) => {
                if selected {
                    self.workflow_pane.action_error = Some(e.clone());
                }
                e
            }
        };
        self.push_log_no_agent(LogLevel::Info, format!("workflow: {text}"));
    }

    /// Focus the session of a step. A failure is shown in
    /// [`action_error`](crate::workflow_pane::WorkflowPane::action_error).
    ///
    /// # Arguments
    ///
    /// * `session_id` - the session of one of the step's attempts.
    pub fn open_workflow_step_session(&mut self, session_id: &str) {
        if let Err(e) = self.switch_to_session(session_id) {
            self.workflow_pane.action_error = Some(e);
        }
    }
}

/// Do `action` on `run`, as it was shown.
///
/// # Returns
///
/// A line about what was done, and what the app has to do about it.
async fn act(
    service: WorkflowService,
    run: WorkflowRunRow,
    action: WorkflowPaneAction,
) -> Result<(String, ActionResult), WorkflowError> {
    let service = Arc::new(service);
    let (id, run_folder) = (run.id.clone(), run.working_dir.clone());
    // `cancel` has no such check of its own.
    if !blocking(&service, move |service| service.may_continue(&run)).await? {
        return Err(WorkflowError::Refused(format!(
            "This run belongs to {run_folder}. Here it can only be viewed."
        )));
    }
    let prompts = PromptMode::Ask;
    let (step, done, decided) = match action {
        WorkflowPaneAction::Approve {
            step,
            attempt,
            note,
        } => {
            let decided = service.decide(&id, Some(&step), Some(attempt), true, &note, prompts);
            let decided = decided.await?;
            (step, "approved", decided)
        }
        WorkflowPaneAction::Reject {
            step,
            attempt,
            note,
        } => {
            let decided = service.decide(&id, Some(&step), Some(attempt), false, &note, prompts);
            let decided = decided.await?;
            (step, "rejected", decided)
        }
        WorkflowPaneAction::Answer {
            step,
            attempt,
            typed,
        } => {
            let reply = Reply::Answers(typed);
            let decided = service.answer(&id, Some(&step), Some(attempt), reply, prompts);
            let decided = decided.await?;
            (step, "answered", decided)
        }
        WorkflowPaneAction::Decline { step, attempt } => {
            let reply = Reply::Decline;
            let decided = service.answer(&id, Some(&step), Some(attempt), reply, prompts);
            let decided = decided.await?;
            (step, "declined", decided)
        }
        WorkflowPaneAction::Cancel => return cancel(&service, &id).await,
        WorkflowPaneAction::Resume => {
            let handle = service.resume(&id, prompts).await?;
            let text = format!("run `{id}` continues here");
            return Ok((text, continued(&service, handle).await));
        }
    };
    let text = format!("{done} step `{step}` of run `{id}`");
    let result = match decided {
        Decided::Continued(handle) => continued(&service, handle).await,
        Decided::NeedsResume => ActionResult::Done,
        // The runner can be in another process, whose events do not reach
        // this app.
        Decided::Stored => match service.status(Some(&id)).await {
            Ok(report) => match report.status {
                DisplayStatus::Running | DisplayStatus::Waiting => ActionResult::Done,
                DisplayStatus::Interrupted
                | DisplayStatus::Completed
                | DisplayStatus::Failed
                | DisplayStatus::Cancelled => ActionResult::Stopped,
            },
            // The decision is stored all the same.
            Err(e) => {
                tracing::warn!(run = %id, error = %e, "cannot read a decided workflow run");
                ActionResult::Done
            }
        },
    };
    Ok((text, result))
}

/// Cancel the run `id`.
async fn cancel(
    service: &WorkflowService,
    id: &str,
) -> Result<(String, ActionResult), WorkflowError> {
    match service.cancel(id).await? {
        CancelOutcome::Requested => Ok((format!("asked run `{id}` to stop"), ActionResult::Done)),
        CancelOutcome::Cancelled => Ok((format!("cancelled run `{id}`"), ActionResult::Stopped)),
        CancelOutcome::AlreadyEnded => {
            let why = format!("run `{id}` has already ended");
            Err(WorkflowError::Refused(why))
        }
    }
}

/// What is needed to follow the run of `handle`. Read here, so that the app
/// need not wait for storage.
pub(super) async fn continued(service: &WorkflowService, handle: RunHandle) -> ActionResult {
    match service.status(Some(&handle.run_id)).await {
        Ok(report) => ActionResult::Continued(handle, Box::new(report.run)),
        Err(e) => {
            // The run goes on, and its events lead to the session that
            // started it.
            tracing::warn!(run = %handle.run_id, error = %e, "cannot follow a workflow run");
            ActionResult::Done
        }
    }
}

/// Read the list of runs and the run `asked` for, and build its view. Unless a
/// run `is_opened`, only one in progress is chosen from the list.
async fn read_pane(
    service: WorkflowService,
    asked: Option<String>,
    is_opened: bool,
    folder: PathBuf,
    item: Option<ItemKey>,
) -> PaneRead {
    let service = Arc::new(service);
    let runs = service.run_heads(LISTED_RUNS).await;
    let runs = runs.map_err(|e| e.to_string());
    let run = match (&runs, &asked) {
        // The newest run of the folder is chosen from the list.
        (Err(e), None) => Err(e.clone()),
        // One damaged run in the list must not hide the run asked for.
        (Ok(_) | Err(_), _) => {
            let listed = runs.as_deref().unwrap_or_default();
            let run = read_run(&service, asked.as_deref(), is_opened, listed).await;
            run.map_err(|e| e.to_string())
        }
    };
    // Read after the run: of an item that is shown as ended, the output is there.
    let (run, item) = match (run, item) {
        (Ok(Some(run)), Some(item)) => {
            let id = &run.report.run.id;
            let read = service.item_output(id, &item.step, item.attempt, item.number);
            match read.await {
                Ok(text) => {
                    let text = text.map(Arc::from);
                    (Ok(Some(run)), Some(ItemOutput { item, text }))
                }
                Err(e) => (Err(e.to_string()), None),
            }
        }
        (run, _) => (run, None),
    };
    PaneRead {
        asked,
        is_opened,
        folder,
        runs,
        run,
        item,
    }
}

/// Read the run `asked` for, or without one the newest run of the service's
/// folder, which must be in progress unless a run `is_opened`. `Ok(None)` when
/// that folder has none.
async fn read_run(
    service: &Arc<WorkflowService>,
    asked: Option<&str>,
    is_opened: bool,
    runs: &[RunHead],
) -> Result<Option<RunView>, WorkflowError> {
    let report = match asked {
        Some(run) => service.status(Some(run)).await?,
        None => {
            // `status(None)` compares the folder as stored, so a run stored
            // with another spelling of it is found only among the newest.
            let runs: Vec<&RunHead> = runs
                .iter()
                .filter(|run| is_opened || is_in_progress(run.status))
                .collect();
            let folders: Vec<String> = runs.iter().map(|run| run.working_dir.clone()).collect();
            let newest = blocking(service, move |service| {
                folders
                    .iter()
                    .position(|folder| service.owns_folder(folder))
            })
            .await?;
            let newest = newest.and_then(|at| runs.get(at));
            if newest.is_none() && !is_opened {
                return Ok(None);
            }
            match service.status(newest.map(|run| run.id.as_str())).await {
                Ok(report) => report,
                // Without a run named, this only says that there is none.
                Err(WorkflowError::Refused(_)) if newest.is_none() => return Ok(None),
                Err(e) => return Err(e),
            }
        }
    };
    let view = blocking(service, move |service| {
        let own_folder = service.may_continue(&report.run);
        RunView::new(report, own_folder)
    });
    Ok(Some(view.await?))
}

/// Whether a run that stands like this goes on, or waits for a decision to.
const fn is_in_progress(status: DisplayStatus) -> bool {
    match status {
        DisplayStatus::Running | DisplayStatus::Waiting => true,
        DisplayStatus::Interrupted
        | DisplayStatus::Completed
        | DisplayStatus::Failed
        | DisplayStatus::Cancelled => false,
    }
}

/// Run `work`, which resolves paths or arranges a graph, where it may block.
pub(super) async fn blocking<T: Send + 'static>(
    service: &Arc<WorkflowService>,
    work: impl FnOnce(&WorkflowService) -> T + Send + 'static,
) -> Result<T, WorkflowError> {
    let service = Arc::clone(service);
    tokio::task::spawn_blocking(move || work(&service))
        .await
        .map_err(|e| WorkflowError::Internal(e.into()))
}

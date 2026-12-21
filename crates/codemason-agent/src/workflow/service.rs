//! What frontends do with workflows: list, start, decide, cancel and resume.
//!
//! [`WorkflowService`] checks a request, stores it and, when this process is
//! to advance the run, claims the run and starts a runner for it. Every state
//! is read from storage, so a service sees the runs of all processes and
//! several services can work side by side.
//!
//! Dependencies: [`super::discovery`] (files), `super::runner` (advancing a
//! run), `codemason-storage` (run records), `codemason-workflow` (inputs).

use std::collections::BTreeMap;
use std::path::PathBuf;
use std::sync::Arc;

use anyhow::Context;
use codemason_storage::{
    CancelOutcome, DecideOutcome, NewWorkflowRun, SessionKind, Storage, WorkflowRunRow,
    WorkflowRunStatus, WorkflowStepRow, WorkflowStepStatus,
};
use codemason_workflow::{Exit, Workflow, resolve_inputs};
use tokio::task::JoinHandle;

use super::discovery::{
    LoadedWorkflow, WorkflowError, WorkflowInfo, list_workflows, load_workflow,
};
use super::runner::{RunEnd, Runner, Timing, now_ms, publish_update};
use super::steps::{PromptMode, StepEnv};
use crate::session::processor::SessionProcessor;

/// A run that this process is advancing. Dropping it does not stop the run.
#[derive(Debug)]
pub struct RunHandle {
    /// The run's id.
    pub run_id: String,
    task: JoinHandle<RunEnd>,
}

impl RunHandle {
    /// Wait until this process stops advancing the run.
    pub async fn wait(self) -> RunEnd {
        match self.task.await {
            Ok(end) => end,
            // Nothing was recorded, so the run becomes an interrupted one.
            Err(e) => {
                tracing::error!(run = %self.run_id, error = %e, "the workflow runner stopped");
                RunEnd::LostOwnership
            }
        }
    }
}

/// What happened after a decision was stored.
#[derive(Debug)]
pub enum Decided {
    /// Another runner advances the run and picks the decision up.
    Stored,
    /// The run is interrupted. It uses the decision once someone resumes it.
    NeedsResume,
    /// This process now advances the run.
    Continued(RunHandle),
}

/// Where a run stands, as shown to a person.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum DisplayStatus {
    /// A live runner advances it.
    Running,
    /// It waits for a decision.
    Waiting,
    /// Nobody advances it, and only a resume continues it.
    Interrupted,
    /// Ended successfully.
    Completed,
    /// Ended by a failure.
    Failed,
    /// Ended by a cancel.
    Cancelled,
}

impl DisplayStatus {
    /// The lowercase name.
    #[must_use]
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::Running => "running",
            Self::Waiting => "waiting",
            Self::Interrupted => "interrupted",
            Self::Completed => "completed",
            Self::Failed => "failed",
            Self::Cancelled => "cancelled",
        }
    }
}

/// A run with everything known about it.
#[derive(Debug, Clone)]
pub struct RunReport {
    /// The stored run.
    pub run: WorkflowRunRow,
    /// Where it stands.
    pub status: DisplayStatus,
    /// Every attempt of every step, by start time.
    pub steps: Vec<WorkflowStepRow>,
    /// Ids of the approvals that wait for a decision.
    pub waiting: Vec<String>,
}

/// What a stored run needs to continue, read from its own records.
struct Plan {
    workflow: Arc<Workflow>,
    inputs: BTreeMap<String, String>,
}

/// Starts, continues and reports workflow runs.
pub struct WorkflowService {
    processor: Arc<SessionProcessor>,
    working_dir: PathBuf,
    timing: Timing,
}

impl WorkflowService {
    /// A service that looks for workflows and starts runs in `working_dir`.
    pub fn new(processor: Arc<SessionProcessor>, working_dir: PathBuf) -> Self {
        // Stored with each run, which can continue from another folder.
        let working_dir = std::path::absolute(&working_dir).unwrap_or(working_dir);
        Self {
            processor,
            working_dir,
            timing: Timing::default(),
        }
    }

    /// Replace the heartbeat times, so that a test need not wait for them.
    #[doc(hidden)]
    #[must_use]
    pub fn with_timing(mut self, timing: Timing) -> Self {
        self.timing = timing;
        self
    }

    /// The workflows found, and one line for each file that cannot be read.
    /// See [`list_workflows`].
    pub fn list(&self) -> (Vec<WorkflowInfo>, Vec<String>) {
        list_workflows(&self.working_dir)
    }

    /// Load and check the workflow called `name`.
    ///
    /// # Errors
    ///
    /// See [`load_workflow`].
    pub fn load(&self, name: &str) -> Result<LoadedWorkflow, WorkflowError> {
        load_workflow(
            name,
            &self.working_dir,
            &self.processor.load_config_cached(),
        )
    }

    /// Start a run.
    ///
    /// # Arguments
    ///
    /// * `loaded` - the workflow; the run keeps a copy of its text.
    /// * `inputs` - the values given for its inputs.
    /// * `starter` - the session that starts it, if any.
    /// * `prompts` - whether a command step may ask for permission.
    ///
    /// # Errors
    ///
    /// [`WorkflowError::Input`] when the inputs do not fit the workflow, or
    /// [`WorkflowError::Internal`] when storage fails.
    pub async fn start(
        &self,
        loaded: &LoadedWorkflow,
        inputs: BTreeMap<String, String>,
        starter: Option<&str>,
        prompts: PromptMode,
    ) -> Result<RunHandle, WorkflowError> {
        let inputs = resolve_inputs(&loaded.workflow, inputs)?;
        let inputs_json = serde_json::to_string(&inputs).context("cannot store the inputs")?;
        let sessions = Arc::clone(&self.processor.session_manager);
        let working_dir = self.working_dir.clone();
        let (name, source) = (loaded.workflow.name.clone(), loaded.source.clone());
        let starter = starter.map(str::to_string);
        let token = new_id();
        let owner = token.clone();
        let row = self
            .processor
            .storage_op(move |storage| {
                let folder = working_dir.display().to_string();
                let session = match &starter {
                    Some(starter) => {
                        sessions.create_child_session(working_dir, starter, SessionKind::Workflow)
                    }
                    None => sessions.create_session_of_kind(working_dir, SessionKind::Workflow),
                }?;
                let run = NewWorkflowRun {
                    id: new_id(),
                    name,
                    source,
                    inputs_json,
                    working_dir: folder,
                    run_session_id: session.id,
                    starter_session_id: starter,
                };
                storage.insert_workflow_run(&run, &owner, now_ms())?;
                storage
                    .workflow_run(&run.id)?
                    .context("the new run was not stored")
            })
            .await?;
        let plan = Plan {
            workflow: Arc::clone(&loaded.workflow),
            inputs,
        };
        Ok(self.launch(row, token, plan, prompts))
    }

    /// Approve or reject a waiting approval and, when nobody advances the run,
    /// continue it here. An interrupted run is not continued: that would
    /// repeat its unfinished steps.
    ///
    /// # Arguments
    ///
    /// * `run` - the run's id, or enough of its start to be unique.
    /// * `step` - the approval; needed only when several wait.
    /// * `approve` - `false` rejects.
    /// * `note` - what later steps read as the output of the approval.
    /// * `prompts` - as in [`Self::start`], for the steps that run here.
    ///
    /// # Errors
    ///
    /// [`WorkflowError::UnknownRun`] or [`WorkflowError::AmbiguousRun`] for the
    /// id, [`WorkflowError::Refused`] when there is no such decision to make,
    /// or [`WorkflowError::Internal`] when storage fails.
    pub async fn decide(
        &self,
        run: &str,
        step: Option<&str>,
        approve: bool,
        note: &str,
        prompts: PromptMode,
    ) -> Result<Decided, WorkflowError> {
        let report = self.report(self.find(run).await?).await?;
        let row = report.run;
        if row.status.is_final() {
            return Err(already_ended(&row));
        }
        // Before anything is stored, so that a stored decision can be used.
        let plan = plan(&row)?;
        let step = match (step, report.waiting.as_slice()) {
            (Some(step), _) => step.to_string(),
            (None, [only]) => only.clone(),
            (None, []) => {
                let why = format!("run `{}` is not waiting for a decision", row.id);
                return Err(WorkflowError::Refused(why));
            }
            (None, several) => {
                let why = format!("several steps wait; name one of: {}", several.join(", "));
                return Err(WorkflowError::Refused(why));
            }
        };
        let exit = if approve {
            Exit::Approved
        } else {
            Exit::Rejected
        };
        let (id, decided, note) = (row.id.clone(), step.clone(), note.to_string());
        let outcome = self
            .processor
            .storage_op(move |s| {
                s.decide_workflow_step(&id, &decided, exit.as_str(), &note, now_ms())
            })
            .await?;
        match outcome {
            DecideOutcome::Recorded => {}
            DecideOutcome::NotWaiting => {
                let why = format!("step `{step}` is not waiting for a decision");
                return Err(WorkflowError::Refused(why));
            }
            DecideOutcome::RunEnded => return Err(already_ended(&self.reread(&row.id).await?)),
        }

        // The decision is stored. A runner that parks at this moment either
        // saw it, or has parked by now and leaves the run to this process.
        let mut row = self.reread(&row.id).await?;
        if row.status == WorkflowRunStatus::Waiting {
            if let Some((row, token)) = self.claim(&row.id).await? {
                publish_update(
                    &self.processor,
                    &row,
                    Some(&step),
                    None,
                    exit.as_str(),
                    None,
                );
                return Ok(Decided::Continued(self.launch(row, token, plan, prompts)));
            }
            // Someone else decided too and claimed the run with both decisions.
            row = self.reread(&row.id).await?;
        }
        match row.status {
            WorkflowRunStatus::Running if !self.is_live(&row) => {
                publish_update(
                    &self.processor,
                    &row,
                    Some(&step),
                    None,
                    exit.as_str(),
                    None,
                );
                Ok(Decided::NeedsResume)
            }
            WorkflowRunStatus::Running
            | WorkflowRunStatus::Waiting
            | WorkflowRunStatus::Completed
            | WorkflowRunStatus::Failed => Ok(Decided::Stored),
            WorkflowRunStatus::Cancelled => Err(already_ended(&row)),
        }
    }

    /// Cancel a run. Its runner, in whichever process it is, stops the steps.
    ///
    /// # Errors
    ///
    /// [`WorkflowError::UnknownRun`] or [`WorkflowError::AmbiguousRun`] for the
    /// id, or [`WorkflowError::Internal`] when storage fails.
    pub async fn cancel(&self, run: &str) -> Result<CancelOutcome, WorkflowError> {
        let row = self.find(run).await?;
        let (id, stale_before) = (row.id.clone(), self.stale_before());
        let outcome = self
            .processor
            .storage_op(move |s| s.request_workflow_cancel(&id, now_ms(), stale_before))
            .await?;
        match outcome {
            // No runner is there to say so, or to stop agents that steps of
            // this process left in the background.
            CancelOutcome::Cancelled => {
                let cancelled = WorkflowRunStatus::Cancelled.as_str();
                publish_update(&self.processor, &row, None, None, cancelled, None);
                if let Some(manager) = self.processor.agent_manager.get() {
                    manager.cancel_tree(&row.run_session_id).await;
                }
            }
            CancelOutcome::Requested | CancelOutcome::AlreadyEnded => {}
        }
        Ok(outcome)
    }

    /// Continue an interrupted run. Its unfinished steps run again.
    ///
    /// Also continues a parked run with no approval left to decide: the
    /// process that stored the last decision died before it could go on.
    ///
    /// # Errors
    ///
    /// [`WorkflowError::UnknownRun`] or [`WorkflowError::AmbiguousRun`] for the
    /// id, [`WorkflowError::Refused`] when the run has ended, is still running
    /// or waits for a decision, or [`WorkflowError::Internal`] when storage
    /// fails.
    pub async fn resume(&self, run: &str, prompts: PromptMode) -> Result<RunHandle, WorkflowError> {
        let report = self.report(self.find(run).await?).await?;
        let id = report.run.id.clone();
        let live = || WorkflowError::Refused(format!("run `{id}` is still running"));
        match report.status {
            DisplayStatus::Interrupted => {}
            DisplayStatus::Running => return Err(live()),
            DisplayStatus::Waiting => {
                let waiting = report.waiting.join(", ");
                let why = format!("run `{id}` waits for a decision on: {waiting}");
                return Err(WorkflowError::Refused(why));
            }
            DisplayStatus::Completed | DisplayStatus::Failed | DisplayStatus::Cancelled => {
                return Err(already_ended(&report.run));
            }
        }
        let plan = plan(&report.run)?;
        // Someone else can have resumed or cancelled it since.
        match self.claim(&id).await? {
            Some((row, token)) => Ok(self.launch(row, token, plan, prompts)),
            None => {
                let row = self.reread(&id).await?;
                Err(if row.status.is_final() {
                    already_ended(&row)
                } else {
                    live()
                })
            }
        }
    }

    /// The `limit` newest runs of every folder, newest first.
    ///
    /// # Errors
    ///
    /// [`WorkflowError::Internal`] when storage fails.
    pub async fn runs(&self, limit: usize) -> Result<Vec<RunReport>, WorkflowError> {
        let stale_before = self.stale_before();
        let reports = self
            .processor
            .storage_op(move |s| {
                s.workflow_runs(limit)?
                    .into_iter()
                    .map(|row| read_report(s, row, stale_before))
                    .collect()
            })
            .await?;
        Ok(reports)
    }

    /// One run, by its id or enough of its start to be unique; `None` for the
    /// newest run that was started in this service's folder.
    ///
    /// # Errors
    ///
    /// [`WorkflowError::UnknownRun`] or [`WorkflowError::AmbiguousRun`] for the
    /// id, [`WorkflowError::Refused`] when this folder has no run, or
    /// [`WorkflowError::Internal`] when storage fails.
    pub async fn status(&self, run: Option<&str>) -> Result<RunReport, WorkflowError> {
        let row = match run {
            Some(run) => self.find(run).await?,
            None => {
                let folder = self.working_dir.display().to_string();
                self.processor
                    .storage_op(move |s| {
                        let mut runs = s.workflow_runs(usize::MAX)?.into_iter();
                        Ok(runs.find(|row| row.working_dir == folder))
                    })
                    .await?
                    .ok_or_else(|| {
                        let why = "no workflow has been started in this folder";
                        WorkflowError::Refused(why.to_string())
                    })?
            }
        };
        self.report(row).await
    }

    /// The run whose id is or starts with `run`.
    async fn find(&self, run: &str) -> Result<WorkflowRunRow, WorkflowError> {
        let unknown = || WorkflowError::UnknownRun(run.to_string());
        if run.is_empty() {
            return Err(unknown());
        }
        let prefix = run.to_string();
        let mut found = self
            .processor
            .storage_op(move |s| s.workflow_runs_by_prefix(&prefix))
            .await?;
        if found.len() > 1 {
            return Err(WorkflowError::AmbiguousRun(run.to_string()));
        }
        found.pop().ok_or_else(unknown)
    }

    /// The current state of the run `id`, which was just found.
    async fn reread(&self, id: &str) -> Result<WorkflowRunRow, WorkflowError> {
        let run = id.to_string();
        self.processor
            .storage_op(move |s| s.workflow_run(&run))
            .await?
            .ok_or_else(|| WorkflowError::UnknownRun(id.to_string()))
    }

    async fn report(&self, row: WorkflowRunRow) -> Result<RunReport, WorkflowError> {
        let stale_before = self.stale_before();
        let report = self
            .processor
            .storage_op(move |s| read_report(s, row, stale_before))
            .await?;
        Ok(report)
    }

    /// Make this process the owner of a run nobody advances. Returns the run
    /// and the owner token, or `None` when it has an owner or has ended.
    async fn claim(&self, id: &str) -> Result<Option<(WorkflowRunRow, String)>, WorkflowError> {
        let token = new_id();
        let (id, owner, stale_before) = (id.to_string(), token.clone(), self.stale_before());
        let row = self
            .processor
            .storage_op(move |s| {
                if s.claim_workflow_run(&id, &owner, now_ms(), stale_before)? {
                    s.workflow_run(&id)
                } else {
                    Ok(None)
                }
            })
            .await?;
        Ok(row.map(|row| (row, token)))
    }

    /// Advance `row`, which this process owns through `token`.
    fn launch(
        &self,
        row: WorkflowRunRow,
        token: String,
        plan: Plan,
        prompts: PromptMode,
    ) -> RunHandle {
        let env = StepEnv {
            processor: Arc::clone(&self.processor),
            working_dir: PathBuf::from(&row.working_dir),
            run_session_id: row.run_session_id.clone(),
            prompts,
        };
        let run_id = row.id.clone();
        let runner = Runner::new(env, row, token, plan.workflow, plan.inputs, self.timing);
        RunHandle {
            run_id,
            task: tokio::spawn(runner.run()),
        }
    }

    fn is_live(&self, row: &WorkflowRunRow) -> bool {
        is_live(row, self.stale_before())
    }

    /// The oldest heartbeat that a live runner can have now.
    fn stale_before(&self) -> i64 {
        let stale_after = i64::try_from(self.timing.stale_after.as_millis()).unwrap_or(i64::MAX);
        now_ms().saturating_sub(stale_after)
    }
}

fn new_id() -> String {
    uuid::Uuid::new_v4().to_string()
}

fn already_ended(row: &WorkflowRunRow) -> WorkflowError {
    WorkflowError::Refused(format!(
        "run `{}` has already ended: {}",
        row.id,
        row.status.as_str()
    ))
}

/// Whether a runner owns the run and was heard of since `stale_before`, the
/// same test as storage makes for a claim.
fn is_live(row: &WorkflowRunRow, stale_before: i64) -> bool {
    row.owner.is_some() && row.heartbeat_ms >= stale_before
}

/// Read what the run `row` needs to continue.
///
/// # Errors
///
/// [`WorkflowError::Refused`] when its folder is gone: its steps would fail
/// and end the run. [`WorkflowError::Internal`] when the records are broken.
fn plan(row: &WorkflowRunRow) -> Result<Plan, WorkflowError> {
    if !std::path::Path::new(&row.working_dir).is_dir() {
        return Err(WorkflowError::Refused(format!(
            "run `{}` works in {}, which does not exist",
            row.id, row.working_dir
        )));
    }
    let workflow = Workflow::parse(&row.source).context("cannot read the stored workflow")?;
    let inputs = serde_json::from_str(&row.inputs_json).context("cannot read the stored inputs")?;
    Ok(Plan {
        workflow: Arc::new(workflow),
        inputs,
    })
}

/// Read the steps of the run `row` and decide what to show for it.
fn read_report(
    storage: &Storage,
    row: WorkflowRunRow,
    stale_before: i64,
) -> anyhow::Result<RunReport> {
    let steps = storage.workflow_steps(&row.id)?;
    let waiting: Vec<String> = steps
        .iter()
        .filter(|step| step.status == WorkflowStepStatus::Waiting)
        .map(|step| step.step.clone())
        .collect();
    let status = match row.status {
        WorkflowRunStatus::Running if is_live(&row, stale_before) => DisplayStatus::Running,
        WorkflowRunStatus::Running => DisplayStatus::Interrupted,
        // Every decision is made, but nobody went on with the run.
        WorkflowRunStatus::Waiting if waiting.is_empty() => DisplayStatus::Interrupted,
        WorkflowRunStatus::Waiting => DisplayStatus::Waiting,
        WorkflowRunStatus::Completed => DisplayStatus::Completed,
        WorkflowRunStatus::Failed => DisplayStatus::Failed,
        WorkflowRunStatus::Cancelled => DisplayStatus::Cancelled,
    };
    Ok(RunReport {
        run: row,
        status,
        steps,
        waiting,
    })
}

/// Split the words typed after `approve <run>` into a step and a note.
///
/// The first word is the step only when it is one of the `waiting` steps;
/// otherwise all words are the note.
pub fn split_note<'a>(waiting: &[String], words: &'a str) -> (Option<&'a str>, &'a str) {
    let words = words.trim();
    let (first, rest) = words.split_once(char::is_whitespace).unwrap_or((words, ""));
    if waiting.iter().any(|step| step == first) {
        (Some(first), rest.trim_start())
    } else {
        (None, words)
    }
}

//! What frontends do with workflows: list, start, decide, cancel and resume.
//!
//! [`WorkflowService`] checks a request, stores it and, when this process is
//! to advance the run, claims the run and starts a runner for it. Every state
//! is read from storage, so a service sees the runs of all processes and
//! several services can work side by side.
//!
//! Dependencies: [`super::discovery`] and [`super::files`] (files), `super::runner` (advancing a
//! run), `super::progress` (rebuilding a run from its records),
//! `codemason-storage` (run records), `codemason-workflow` (inputs).

use std::collections::{BTreeMap, BTreeSet};
use std::path::PathBuf;
use std::sync::Arc;

use anyhow::Context;
use codemason_storage::{
    CancelOutcome, DecideOutcome, NewWorkflowRun, SessionKind, Storage, TreeCost, WorkflowPart,
    WorkflowPartRow, WorkflowPartStatus, WorkflowRunRow, WorkflowRunStatus, WorkflowStepRow,
    WorkflowStepStatus,
};
use codemason_workflow::{Exit, Field, Outcome, Step, Workflow, answers_json, resolve_inputs};
use tokio::task::JoinHandle;

use super::discovery::{
    LoadedWorkflow, WorkflowError, WorkflowInfo, list_workflows, load_workflow,
};
use super::files::{self, WorkflowFile};
use super::live::LiveRun;
use super::progress::Progress;
use super::runner::{Claim, RunEnd, Runner, Timing, now_ms, publish_update};
use super::steps::{PromptMode, StepEnv};
use super::team_step;
use super::team_step::TeamPart;
use crate::agent::ModelRef;
use crate::cost::PriceBook;
use crate::session::processor::SessionProcessor;
use crate::team::blueprint::Blueprint;
use crate::team::leader::TEAM_LEADER_AGENT;

/// A run that this process is advancing. Dropping it does not stop the run.
#[derive(Debug)]
pub struct RunHandle {
    /// The run's id.
    pub run_id: String,
    /// Proves to storage that this process owns the run.
    token: String,
    task: JoinHandle<RunEnd>,
}

impl RunHandle {
    /// Wait until this process stops advancing the run.
    pub async fn wait(mut self) -> RunEnd {
        self.ended().await
    }

    /// Like [`Self::wait`], for a caller that may stop waiting and needs the
    /// handle again, for [`WorkflowService::interrupt`]. Do not call it again
    /// once it has returned.
    pub async fn ended(&mut self) -> RunEnd {
        match (&mut self.task).await {
            Ok(end) => end,
            // Nothing was recorded, so the run becomes an interrupted one.
            Err(e) => {
                tracing::error!(run = %self.run_id, error = %e, "the workflow runner stopped");
                // A panic is nobody's report: the caller has to tell it.
                if e.is_panic() {
                    RunEnd::Panicked
                } else {
                    RunEnd::LostOwnership
                }
            }
        }
    }

    /// A handle for the already spawned `task` of the run `run_id`, so that a
    /// test can end a run's runner in a way no real runner does.
    #[doc(hidden)]
    pub fn for_task(run_id: &str, task: JoinHandle<RunEnd>) -> Self {
        Self {
            run_id: run_id.to_string(),
            token: String::new(),
            task,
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

/// What a person does with the form of an Ask step.
#[derive(Clone, PartialEq, Eq)]
pub enum Reply {
    /// Send it, with what was typed in each field, by the name of the field.
    Answers(BTreeMap<String, String>),
    /// Send no answers.
    Decline,
}

/// Without the answers, which belong in no log.
impl std::fmt::Debug for Reply {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::Answers(typed) => write!(f, "Answers({} fields)", typed.len()),
            Self::Decline => f.write_str("Decline"),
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
    /// The approvals and forms that wait for a person.
    pub waiting: Vec<WaitingApproval>,
    /// What all sessions of the run have cost so far.
    pub cost: TreeCost,
    /// The items of every For each step, in order and without their outputs.
    pub parts: Vec<WorkflowPartRow>,
}

/// How far the items of a For each step are.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct PartCount {
    /// All items of the list.
    pub total: u32,
    /// Those that ended well.
    pub done: u32,
    /// Those that failed.
    pub failed: u32,
    /// Those that were started and have not ended.
    pub running: u32,
}

impl RunReport {
    /// The items of one attempt of a step, in order.
    pub fn parts_of(&self, step: &str, attempt: u32) -> impl Iterator<Item = &WorkflowPartRow> {
        let parts = self.parts.iter();
        parts.filter(move |part| part.step == step && part.attempt == attempt)
    }

    /// Whether `step` is a Team step of this run's workflow.
    pub fn is_team(&self, step: &str) -> bool {
        let workflow = serde_json::from_str::<Workflow>(&self.run.source);
        workflow.is_ok_and(|workflow| matches!(workflow.steps.get(step), Some(Step::Team { .. })))
    }

    /// The parts of one attempt of a Team step with what they are: the leader, then
    /// the teammates, then the tasks, each in its order. Parts that cannot be read
    /// are left out.
    pub fn team_parts(&self, step: &str, attempt: u32) -> Vec<(TeamPart, &WorkflowPartRow)> {
        let mut parts: Vec<(u8, TeamPart, &WorkflowPartRow)> = self
            .parts_of(step, attempt)
            .filter_map(|row| {
                let part: TeamPart = serde_json::from_str(&row.item).ok()?;
                let rank = match part {
                    TeamPart::Leader { .. } => 0,
                    TeamPart::Teammate { .. } => 1,
                    TeamPart::Task { .. } => 2,
                };
                Some((rank, part, row))
            })
            .collect();
        parts.sort_by_key(|(rank, _, row)| (*rank, row.number));
        parts
            .into_iter()
            .map(|(_, part, row)| (part, row))
            .collect()
    }

    /// How far the items of one attempt of a step are, or `None` when it has none.
    /// Of a Team step these are its tasks, or its teammates when it has no tasks.
    pub fn part_count(&self, step: &str, attempt: u32) -> Option<PartCount> {
        if !self.is_team(step) {
            return count_of(self.parts_of(step, attempt));
        }
        let team = self.team_parts(step, attempt);
        let is_task = |part: &TeamPart| matches!(part, TeamPart::Task { .. });
        let tasks: Vec<&WorkflowPartRow> = team
            .iter()
            .filter(|(part, _)| is_task(part))
            .map(|(_, row)| *row)
            .collect();
        if !tasks.is_empty() {
            return count_of(tasks.into_iter());
        }
        let teammates = team
            .iter()
            .filter(|(part, _)| matches!(part, TeamPart::Teammate { .. }))
            .map(|(_, row)| *row);
        count_of(teammates)
    }
}

/// The counts of the parts in `rows`, or `None` when there are none.
fn count_of<'a>(rows: impl Iterator<Item = &'a WorkflowPartRow>) -> Option<PartCount> {
    let mut count = PartCount::default();
    for part in rows {
        count.total += 1;
        match part.status {
            WorkflowPartStatus::Finished if part.exit.as_deref() == Some("done") => {
                count.done += 1;
            }
            WorkflowPartStatus::Finished => count.failed += 1,
            WorkflowPartStatus::Running => count.running += 1,
            WorkflowPartStatus::Pending
            | WorkflowPartStatus::Interrupted
            | WorkflowPartStatus::Cancelled => {}
        }
    }
    (count.total > 0).then_some(count)
}

/// A run as shown in a list of runs.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct RunHead {
    /// The run's id.
    pub id: String,
    /// Workflow name.
    pub name: String,
    /// Folder the steps run in.
    pub working_dir: String,
    /// Where it stands.
    pub status: DisplayStatus,
    /// When the run was created, in epoch milliseconds.
    pub started_ms: i64,
}

/// An approval that waits for a decision.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct WaitingApproval {
    /// Id of the step.
    pub step: String,
    /// What the person is asked, with the templates filled in. When that text
    /// cannot be rebuilt from the stored run, this says why.
    pub message: String,
}

/// The step ids of `waiting`, for a message.
fn step_list(waiting: &[WaitingApproval]) -> String {
    let steps: Vec<&str> = waiting.iter().map(|w| w.step.as_str()).collect();
    steps.join(", ")
}

/// Starts, continues and reports workflow runs.
pub struct WorkflowService {
    processor: Arc<SessionProcessor>,
    working_dir: PathBuf,
    timing: Timing,
    job_runs_of_any_folder: bool,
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
            job_runs_of_any_folder: false,
        }
    }

    /// Also continue the runs that jobs started in other folders. They go by the
    /// rules of their own folder wherever they are advanced; see
    /// [`crate::session::job_rules`].
    #[must_use]
    pub fn with_job_runs_of_any_folder(mut self) -> Self {
        self.job_runs_of_any_folder = true;
        self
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

    /// The models that the agents of `workflow` would use now and that have no
    /// known price, by name. `limits.cost_usd` does not cover them. The agents of
    /// Team and desktop steps are left out; see [`Self::unpriced_in`].
    pub fn unpriced_models(&self, workflow: &Workflow) -> Vec<String> {
        self.unpriced(&role_agents(workflow))
    }

    /// [`Self::unpriced_models`] of `loaded`, with the leaders and teammates of its
    /// Team steps, and the default agent if it has a desktop step.
    pub fn unpriced_in(&self, loaded: &LoadedWorkflow) -> Vec<String> {
        let mut agents = role_agents(&loaded.workflow);
        for step in loaded.workflow.steps.values() {
            let Step::Team {
                blueprint, model, ..
            } = step
            else {
                continue;
            };
            agents.push((TEAM_LEADER_AGENT.to_string(), model.clone()));
            let blueprint = loaded.blueprints.get(blueprint);
            let teammates = blueprint.map(Blueprint::teammates).unwrap_or_default();
            agents.extend(teammates.into_iter().map(|mate| {
                let model = mate.model.or_else(|| model.clone());
                (mate.agent, model)
            }));
        }
        let mut steps = loaded.workflow.steps.values();
        if steps.any(|step| matches!(step, Step::Desktop { .. })) {
            let config = self.processor.load_config_cached();
            agents.push((config.default_agent.clone(), None));
        }
        self.unpriced(&agents)
    }

    /// The models without a known price that `agents` would use, each given by name
    /// and with the model that is set for it.
    fn unpriced(&self, agents: &[(String, Option<String>)]) -> Vec<String> {
        let config = self.processor.load_config_cached();
        let prices = PriceBook::new(&config);
        let models: BTreeSet<String> = agents
            .iter()
            .filter_map(|(agent, model)| {
                let model = match self.processor.agent_manager.get() {
                    Some(manager) => manager.resolve_subagent_model(
                        agent,
                        model.as_deref(),
                        &self.working_dir,
                        &config,
                        "workflow step",
                    ),
                    None => model.clone(),
                };
                let model = ModelRef::split_slash_or_colon(&model?)?;
                let is_known = prices.covers(&model.provider_id, &model.model_id);
                (!is_known).then_some(model.model_id)
            })
            .collect();
        models.into_iter().collect()
    }

    /// Find the workflow called `name` as [`Self::load`] does, and read it.
    ///
    /// # Returns
    ///
    /// The file and its exact text, which need not be a valid workflow.
    ///
    /// # Errors
    ///
    /// [`WorkflowError::InvalidName`], [`WorkflowError::NotFound`] or
    /// [`WorkflowError::Io`].
    pub fn open_file(&self, name: &str) -> Result<(WorkflowFile, String), WorkflowError> {
        files::open(name, &self.working_dir)
    }

    /// Where a new workflow called `name` is to be saved: in the nearest
    /// project's `.codemason/workflows`, or in that folder under this
    /// service's folder. Writes nothing; [`files::save_file`] does.
    ///
    /// # Errors
    ///
    /// [`WorkflowError::InvalidName`], or [`WorkflowError::Refused`] when the
    /// name is used there or a save would refuse the folder. A user file of
    /// that name is no obstacle.
    pub fn new_file(&self, name: &str) -> Result<WorkflowFile, WorkflowError> {
        files::new(name, &self.working_dir)
    }

    /// Load and check `text` for a run, provided that it is what
    /// [`Self::load`] would run under this name.
    ///
    /// # Errors
    ///
    /// [`WorkflowError::Refused`] when the name now leads to another file or
    /// to none, or when the file does not hold exactly `text`. Otherwise as
    /// [`load_workflow`].
    pub fn load_file(
        &self,
        file: &WorkflowFile,
        text: &str,
    ) -> Result<LoadedWorkflow, WorkflowError> {
        files::load(
            file,
            text,
            &self.working_dir,
            &self.processor.load_config_cached(),
        )
    }

    /// Check that a run started here under the name of `file` would use this
    /// same file, whatever it holds.
    ///
    /// # Errors
    ///
    /// [`WorkflowError::Refused`] when the name leads to another file or to
    /// none. Otherwise as [`Self::open_file`].
    pub fn finds_file(&self, file: &WorkflowFile) -> Result<(), WorkflowError> {
        files::find_same(file, &self.working_dir).map(|_| ())
    }

    /// The names a role can use as its agent, sorted: built-in, configured and
    /// custom. A custom agent named like a built-in one is `custom:<name>`.
    ///
    /// Ask [`Self::is_agent_name`] whether a name is one of them: a role can also
    /// write `custom:<name>` for any other custom agent, which is not listed twice.
    pub fn agent_names(&self) -> Vec<String> {
        let config = self.processor.load_config_cached();
        let (agents, _) = crate::agent::load_all_agents(&self.working_dir);
        let names: std::collections::BTreeSet<String> = agents
            .iter()
            .map(|agent| agent.name.clone())
            .chain(config.agent.keys().cloned())
            .collect();
        names.into_iter().collect()
    }

    /// Whether a role can use `name` as its agent, given the `names` from
    /// [`Self::agent_names`]. For [`super::check`], without I/O.
    ///
    /// Answers as [`crate::agent::agent_exists`], with one exception: the list
    /// does not say which names are only configured, so `custom:<name>` is
    /// accepted for those too. [`Self::load_file`] still refuses it.
    pub fn is_agent_name(names: &[String], name: &str) -> bool {
        let listed = |name: &str| names.iter().any(|n| n == name);
        // `custom:` in front of a built-in name means a custom agent of that
        // name, which is listed in that form.
        listed(name)
            || name.strip_prefix("custom:").is_some_and(|custom| {
                !custom.starts_with("custom:")
                    && !crate::agent::builtin_agents()
                        .iter()
                        .any(|a| a.name == custom)
                    && listed(custom)
            })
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
        let started = self.create(loaded, inputs, starter, |storage, run, owner| {
            storage.insert_workflow_run(run, owner, now_ms())?;
            Ok(true)
        });
        let (claim, progress) = started.await?.context("the new run was not stored")?;
        Ok(self.launch(claim, progress, prompts))
    }

    /// Start the run that `job_run`, a recorded run of a job, is to do. It works
    /// in the folder of this service, under the rules of that folder alone, and
    /// never asks for permission.
    ///
    /// # Arguments
    ///
    /// * `loaded` - the workflow, checked against the config of the folder
    ///   ([`codemason_config::Config::load_own`]) and not with [`Self::load`],
    ///   which takes that of the process.
    /// * `inputs` - the values given for its inputs.
    /// * `job_run` - the run of the job, which has no workflow run yet.
    /// * `job_owner` - who owns `job_run`.
    ///
    /// # Returns
    ///
    /// `None`, with nothing started, when `job_run` has ended or belongs to
    /// another owner by now.
    ///
    /// # Errors
    ///
    /// As [`Self::start`].
    pub async fn start_for_job(
        &self,
        loaded: &LoadedWorkflow,
        inputs: BTreeMap<String, String>,
        job_run: &str,
        job_owner: &str,
    ) -> Result<Option<RunHandle>, WorkflowError> {
        let (job_run, job_owner) = (job_run.to_string(), job_owner.to_string());
        let started = self.create(loaded, inputs, None, move |storage, run, owner| {
            storage.insert_job_workflow_run(run, owner, &job_run, &job_owner, now_ms())
        });
        let started = started.await?;
        Ok(started.map(|(claim, progress)| self.launch(claim, progress, PromptMode::Never)))
    }

    /// Create a run, owned by this process, and its session. `insert` stores the
    /// run for the given owner; when it returns `false` or fails, the session is
    /// removed again.
    async fn create(
        &self,
        loaded: &LoadedWorkflow,
        inputs: BTreeMap<String, String>,
        starter: Option<&str>,
        insert: impl FnOnce(&Storage, &NewWorkflowRun, &str) -> anyhow::Result<bool> + Send + 'static,
    ) -> Result<Option<(Claim, Progress)>, WorkflowError> {
        let inputs = resolve_inputs(&loaded.workflow, inputs)?;
        let inputs_json = serde_json::to_string(&inputs).context("cannot store the inputs")?;
        let blueprints = loaded.blueprints.clone();
        let blueprints_json = (!blueprints.is_empty())
            .then(|| serde_json::to_string(&blueprints))
            .transpose()
            .context("cannot store the blueprints")?;
        let sessions = Arc::clone(&self.processor.session_manager);
        let working_dir = self.working_dir.clone();
        let (name, source) = (loaded.workflow.name.clone(), loaded.source.clone());
        let starter = starter.map(str::to_string);
        let (id, token) = (new_id(), new_id());
        // Before the run is stored: from then on others can judge it.
        let live = self.mark_live(&id, &token);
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
                    id,
                    name,
                    source,
                    inputs_json,
                    blueprints_json,
                    working_dir: folder,
                    run_session_id: session.id,
                    starter_session_id: starter,
                };
                let inserted = insert(storage, &run, &owner);
                if !matches!(inserted, Ok(true))
                    && let Err(e) = sessions.delete_session(&run.run_session_id)
                {
                    tracing::warn!(error = %e, "the session of a refused run was not removed");
                }
                if !inserted? {
                    return Ok(None);
                }
                let row = storage.workflow_run(&run.id)?;
                row.context("the new run was not stored").map(Some)
            })
            .await?;
        let Some(row) = row else {
            return Ok(None);
        };
        let progress = Progress::new(Arc::clone(&loaded.workflow), inputs, blueprints);
        let claim = Claim {
            row,
            token,
            last_order: 0,
            live,
        };
        Ok(Some((claim, progress)))
    }

    /// Approve or reject a waiting approval and, when nobody advances the run,
    /// continue it here. An interrupted run is not continued: that would
    /// repeat its unfinished steps.
    ///
    /// # Arguments
    ///
    /// * `run` - the run's id, or enough of its start to be unique.
    /// * `step` - the approval; needed only when several wait.
    /// * `attempt` - the attempt of `step` whose question the person saw. The
    ///   decision is refused when another one waits by now. `None` decides
    ///   whichever attempt waits.
    /// * `approve` - `false` rejects.
    /// * `note` - what later steps read as the output of the approval.
    /// * `prompts` - as in [`Self::start`], for the steps that run here.
    ///
    /// # Errors
    ///
    /// [`WorkflowError::UnknownRun`] or [`WorkflowError::AmbiguousRun`] for the
    /// id, [`WorkflowError::Refused`] when there is no such decision to make or
    /// the run belongs to another folder, or [`WorkflowError::Internal`] when
    /// storage fails.
    pub async fn decide(
        &self,
        run: &str,
        step: Option<&str>,
        attempt: Option<u32>,
        approve: bool,
        note: &str,
        prompts: PromptMode,
    ) -> Result<Decided, WorkflowError> {
        let (exit, note) = if approve {
            (Exit::Approved, note.to_string())
        } else {
            (Exit::Rejected, note.to_string())
        };
        self.settle(run, step, attempt, prompts, |step, kind| match kind {
            Some(Step::Ask { .. }) => Err(WorkflowError::Refused(format!(
                "step `{step}` asks for information; use `answer` or `decline`"
            ))),
            _ => Ok((exit, note)),
        })
        .await
    }

    /// Answer or decline the form of the waiting Ask step `step` of `run`, and go
    /// on with the run as [`Self::decide`] does. Only a person may cause this call.
    ///
    /// # Arguments
    ///
    /// * `run`, `step`, `attempt` and `prompts` - as in [`Self::decide`].
    /// * `reply` - what the person typed, or that they declined.
    ///
    /// # Errors
    ///
    /// As for [`Self::decide`], and [`WorkflowError::Refused`] when the form does
    /// not accept an answer. Nothing is stored then.
    pub async fn answer(
        &self,
        run: &str,
        step: Option<&str>,
        attempt: Option<u32>,
        reply: Reply,
        prompts: PromptMode,
    ) -> Result<Decided, WorkflowError> {
        self.settle(run, step, attempt, prompts, |step, kind| match kind {
            Some(Step::Ask { fields, .. }) => match reply {
                Reply::Answers(typed) => Ok((Exit::Answered, accepted(fields, &typed)?)),
                Reply::Decline => Ok((Exit::Declined, String::new())),
            },
            Some(Step::Approval { .. }) => Err(WorkflowError::Refused(format!(
                "step `{step}` asks for an approval; use `approve` or `reject`"
            ))),
            _ => Err(not_waiting(step)),
        })
        .await
    }

    /// Store what a person said to a waiting step and go on with the run.
    ///
    /// # Arguments
    ///
    /// * `reply` - gives the exit and the output to store, from the id of the step
    ///   and the step in the run's own copy of the workflow. Its error stores nothing.
    async fn settle(
        &self,
        run: &str,
        step: Option<&str>,
        attempt: Option<u32>,
        prompts: PromptMode,
        reply: impl FnOnce(&str, Option<&Step>) -> Result<(Exit, String), WorkflowError>,
    ) -> Result<Decided, WorkflowError> {
        let report = self.report(self.find(run).await?).await?;
        self.ensure_own_folder(&report.run)?;
        let before = report.run;
        let id = before.id.clone();
        if before.status.is_final() {
            return Err(already_ended(&before));
        }
        if report.waiting.is_empty() && report.status == DisplayStatus::Interrupted {
            return Err(WorkflowError::Refused(format!(
                "run `{id}` has nothing left to decide but was interrupted; continue it with `resume`"
            )));
        }
        // Before anything is stored, so that a stored decision can be used.
        let progress = stored_progress(&before)?;
        let step = match (step, report.waiting.as_slice()) {
            (Some(step), _) => step.to_string(),
            (None, [only]) => only.step.clone(),
            (None, []) => {
                let why = format!("run `{id}` is not waiting for a decision");
                return Err(WorkflowError::Refused(why));
            }
            (None, several) => {
                let why = format!("several steps wait; name one of: {}", step_list(several));
                return Err(WorkflowError::Refused(why));
            }
        };
        let (exit, output) = reply(&step, progress.workflow.steps.get(&step))?;
        let outcome = {
            let (id, step) = (id.clone(), step.clone());
            self.processor
                .storage_op(move |s| {
                    s.decide_workflow_step(&id, &step, attempt, exit.as_str(), &output, now_ms())
                })
                .await?
        };
        match outcome {
            DecideOutcome::Recorded => {}
            DecideOutcome::NotWaiting => {
                return Err(match attempt {
                    Some(attempt) => WorkflowError::Refused(format!(
                        "the question you saw (attempt {attempt} of step `{step}`) is not \
                         waiting for a decision any more; look at the run again"
                    )),
                    None => not_waiting(&step),
                });
            }
            DecideOutcome::RunEnded => return Err(already_ended(&self.reread(&id).await?)),
        }

        // The decision is stored. A runner that parks at this moment either
        // saw it, or has parked by now and leaves the run to this process.
        let row = self.reread(&id).await?;
        if row.status.is_final() && !self.was_used(&row, &step).await? {
            return Err(already_ended(&row));
        }
        // A runner tells what was decided since it claimed the run. It is the
        // same runner as before the decision, or this process has to tell.
        let told = report.status == DisplayStatus::Running
            && (row.owner == before.owner || row.status.is_final());
        if !told {
            let exit = exit.as_str();
            publish_update(&self.processor, &row, Some(&step), None, exit, None);
        }
        let row = if row.status == WorkflowRunStatus::Waiting {
            if let Some(claim) = self.claim(&id).await? {
                let handle = self.launch(claim, progress, prompts);
                return Ok(Decided::Continued(handle));
            }
            // Someone else claimed the run with this decision, or ended it.
            let row = self.reread(&id).await?;
            if row.status.is_final() && !self.was_used(&row, &step).await? {
                return Err(already_ended(&row));
            }
            row
        } else {
            row
        };
        Ok(match row.status {
            WorkflowRunStatus::Running if !self.is_live(&row) => Decided::NeedsResume,
            WorkflowRunStatus::Running
            | WorkflowRunStatus::Waiting
            | WorkflowRunStatus::Completed
            | WorkflowRunStatus::Failed
            | WorkflowRunStatus::Cancelled => Decided::Stored,
        })
    }

    /// Whether the decision on `step` counted in the ended run `row`. It did
    /// not when the run was cancelled, reached a limit or had failed before.
    async fn was_used(&self, row: &WorkflowRunRow, step: &str) -> Result<bool, WorkflowError> {
        match row.status {
            // Completed only after every approval that was asked.
            WorkflowRunStatus::Completed => return Ok(true),
            WorkflowRunStatus::Failed => {}
            WorkflowRunStatus::Running
            | WorkflowRunStatus::Waiting
            | WorkflowRunStatus::Cancelled => return Ok(false),
        }
        let id = row.id.clone();
        let finished = self
            .processor
            .storage_op(move |s| s.finished_workflow_steps(&id, 0))
            .await?;
        let mut progress = Progress::from_run(row)?;
        let mut used = false;
        for finished in finished {
            if finished.step == step {
                used = progress.state.outcome().is_none();
            }
            progress.apply(finished)?;
        }
        let failed = matches!(progress.state.outcome(), Some(Outcome::Failed { .. }));
        Ok(used && failed)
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
                team_step::remove_teams_of(&self.processor, &row).await;
            }
            CancelOutcome::Requested | CancelOutcome::AlreadyEnded => {}
        }
        Ok(outcome)
    }

    /// Take a run away from the runner of this process, for a process that is
    /// about to exit. The run is then interrupted and can be resumed at once.
    ///
    /// The runner can record nothing more. It stops its steps when it notices,
    /// at its next heartbeat, and ends with [`RunEnd::LostOwnership`].
    ///
    /// # Returns
    ///
    /// `false`, changing nothing, when the runner does not own the run any
    /// more: the run has ended or waits for a decision, or someone else
    /// continued it.
    ///
    /// # Errors
    ///
    /// [`WorkflowError::Internal`] when storage fails.
    pub async fn interrupt(&self, handle: &RunHandle) -> Result<bool, WorkflowError> {
        let (id, token) = (handle.run_id.clone(), handle.token.clone());
        let released = self
            .processor
            .storage_op(move |s| s.release_workflow_run(&id, &token))
            .await?;
        Ok(released)
    }

    /// Continue an interrupted run. Its unfinished steps run again.
    ///
    /// Also continues a parked run with no approval left to decide: the
    /// process that stored the last decision died before it could go on.
    ///
    /// # Errors
    ///
    /// [`WorkflowError::UnknownRun`] or [`WorkflowError::AmbiguousRun`] for the
    /// id, [`WorkflowError::Refused`] when the run has ended, is still running,
    /// waits for a decision or belongs to another folder, or
    /// [`WorkflowError::Internal`] when storage fails.
    pub async fn resume(&self, run: &str, prompts: PromptMode) -> Result<RunHandle, WorkflowError> {
        let report = self.report(self.find(run).await?).await?;
        self.ensure_own_folder(&report.run)?;
        let id = report.run.id.clone();
        match report.status {
            DisplayStatus::Interrupted => {}
            DisplayStatus::Running => return Err(self.still_running(&report.run)),
            DisplayStatus::Waiting => {
                let waiting = step_list(&report.waiting);
                let why = format!("run `{id}` waits for a decision on: {waiting}");
                return Err(WorkflowError::Refused(why));
            }
            DisplayStatus::Completed | DisplayStatus::Failed | DisplayStatus::Cancelled => {
                return Err(already_ended(&report.run));
            }
        }
        let progress = stored_progress(&report.run)?;
        // Someone else can have resumed or cancelled it since.
        match self.claim(&id).await? {
            Some(claim) => Ok(self.launch(claim, progress, prompts)),
            None => {
                let row = self.reread(&id).await?;
                Err(if row.status.is_final() {
                    already_ended(&row)
                } else {
                    self.still_running(&row)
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

    /// Like [`Self::runs`], but with only what a list shows, so that it can
    /// be asked often.
    ///
    /// # Errors
    ///
    /// [`WorkflowError::Internal`] when storage fails.
    pub async fn run_heads(&self, limit: usize) -> Result<Vec<RunHead>, WorkflowError> {
        let stale_before = self.stale_before();
        let heads = self
            .processor
            .storage_op(move |s| s.workflow_run_heads(None, limit))
            .await?;
        Ok(heads
            .into_iter()
            .map(|head| RunHead {
                status: display_status(
                    head.status,
                    is_live(head.owner.as_deref(), head.heartbeat_ms, stale_before),
                    head.has_waiting_step,
                ),
                id: head.id,
                name: head.name,
                working_dir: head.working_dir,
                started_ms: head.started_ms,
            })
            .collect())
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
                    .storage_op(
                        move |s| match s.workflow_run_heads(Some(&folder), 1)?.first() {
                            Some(head) => s.workflow_run(&head.id),
                            None => Ok(None),
                        },
                    )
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
    async fn claim(&self, id: &str) -> Result<Option<Claim>, WorkflowError> {
        let token = new_id();
        let live = self.mark_live(id, &token);
        let (id, owner, stale_before) = (id.to_string(), token.clone(), self.stale_before());
        let claimed = self
            .processor
            .storage_op(move |s| {
                let last_order = s.claim_workflow_run(&id, &owner, now_ms(), stale_before)?;
                Ok(match last_order {
                    Some(last_order) => s.workflow_run(&id)?.map(|row| (row, last_order)),
                    None => None,
                })
            })
            .await?;
        Ok(claimed.map(|(row, last_order)| Claim {
            row,
            token,
            last_order,
            live,
        }))
    }

    /// Mark the run `id` as alive in this process while its owner is `token`.
    fn mark_live(&self, id: &str, token: &str) -> Option<LiveRun> {
        let manager = self.processor.agent_manager.get()?;
        Some(manager.live_workflow_runs.begin(id, token))
    }

    /// Advance the run of `claim`. One that a job started never asks, whatever
    /// `prompts` says: nobody looks at its sessions.
    fn launch(&self, claim: Claim, progress: Progress, prompts: PromptMode) -> RunHandle {
        let row = &claim.row;
        let prompts = if row.from_job {
            PromptMode::Never
        } else {
            prompts
        };
        let env = StepEnv {
            processor: Arc::clone(&self.processor),
            working_dir: PathBuf::from(&row.working_dir),
            run_session_id: row.run_session_id.clone(),
            prompts,
        };
        let (run_id, token) = (row.id.clone(), claim.token.clone());
        let runner = Runner::new(env, claim, progress, self.timing);
        RunHandle {
            run_id,
            token,
            task: tokio::spawn(runner.run()),
        }
    }

    fn is_live(&self, row: &WorkflowRunRow) -> bool {
        is_live(row.owner.as_deref(), row.heartbeat_ms, self.stale_before())
    }

    /// Whether `folder`, as stored with a run, is the folder of this service. See
    /// [`Self::may_continue`] for whether the run can be continued here.
    #[must_use]
    pub fn owns_folder(&self, folder: &str) -> bool {
        // Canonical paths, so that links and a Windows `\\?\` prefix do not
        // make one folder look like two. A folder that cannot be resolved is
        // compared as stored.
        let canonical = |path: &std::path::Path| {
            std::fs::canonicalize(path).unwrap_or_else(|_| path.to_path_buf())
        };
        canonical(std::path::Path::new(folder)) == canonical(&self.working_dir)
    }

    /// All that one item of a For each step wrote; `None` when it has not finished.
    ///
    /// # Errors
    ///
    /// [`WorkflowError::Internal`] when storage fails.
    pub async fn item_output(
        &self,
        run_id: &str,
        step: &str,
        attempt: u32,
        number: u32,
    ) -> Result<Option<String>, WorkflowError> {
        let (run_id, step) = (run_id.to_string(), step.to_string());
        let read = move |storage: &Storage| {
            storage.workflow_part_output(&WorkflowPart {
                run_id: &run_id,
                step: &step,
                attempt,
                number,
            })
        };
        Ok(self.processor.storage_op(read).await?)
    }

    /// Whether this service can continue `run`: when it belongs to its folder, or
    /// a job started it and [`Self::with_job_runs_of_any_folder`] was asked for.
    #[must_use]
    pub fn may_continue(&self, run: &WorkflowRunRow) -> bool {
        (self.job_runs_of_any_folder && run.from_job) || self.owns_folder(&run.working_dir)
    }

    /// Refuse a request that would continue `row` from another folder. The
    /// steps of a run take the config, the permission rules and the agents of
    /// the folder of the process that advances them, so a run advanced from a
    /// folder other than its own would run under another project's rules. Only
    /// the run of a job has rules of its own.
    fn ensure_own_folder(&self, row: &WorkflowRunRow) -> Result<(), WorkflowError> {
        if self.may_continue(row) {
            return Ok(());
        }
        Err(WorkflowError::Refused(format!(
            "This run belongs to {}. Run this command there.",
            row.working_dir
        )))
    }

    /// The refusal to resume `row`. Its process can have died a moment ago:
    /// only an old heartbeat shows that.
    fn still_running(&self, row: &WorkflowRunRow) -> WorkflowError {
        let silent_ms = now_ms().saturating_sub(row.heartbeat_ms).max(0);
        let left_ms = row.heartbeat_ms.saturating_sub(self.stale_before()).max(0);
        WorkflowError::Refused(format!(
            "run `{}` counts as still running: it was last heard of {} seconds ago. If its \
             process may have stopped, `resume` works in {} seconds",
            row.id,
            silent_ms / 1000,
            left_ms / 1000 + 1
        ))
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

fn not_waiting(step: &str) -> WorkflowError {
    WorkflowError::Refused(format!("step `{step}` is not waiting for a decision"))
}

/// The output of a form that was answered with `typed`.
///
/// The error names every field that was not accepted, but not what was typed.
fn accepted(fields: &[Field], typed: &BTreeMap<String, String>) -> Result<String, WorkflowError> {
    let unknown = typed
        .keys()
        .find(|name| !fields.iter().any(|field| field.name == **name));
    if let Some(name) = unknown {
        let why = format!("the form has no field `{name}`");
        return Err(WorkflowError::Refused(why));
    }
    answers_json(fields, typed).map_err(|bad| {
        let bad: Vec<String> = bad
            .iter()
            .map(|(name, why)| format!("`{name}` {why}"))
            .collect();
        WorkflowError::Refused(bad.join("; "))
    })
}

/// The fields of `step`, when it is a form in the copy of the workflow that `run`
/// keeps. `None` when that copy cannot be read.
pub fn form_of(run: &WorkflowRunRow, step: &str) -> Option<Vec<Field>> {
    let mut workflow = serde_json::from_str::<Workflow>(&run.source).ok()?;
    match workflow.steps.remove(step)? {
        Step::Ask { fields, .. } => Some(fields),
        _ => None,
    }
}

/// Whether a runner owns the run and was heard of since `stale_before`, the
/// same test as storage makes for a claim.
fn is_live(owner: Option<&str>, heartbeat_ms: i64, stale_before: i64) -> bool {
    owner.is_some() && heartbeat_ms >= stale_before
}

/// Where a run stored as `status` stands. `live` is what [`is_live`] says and
/// `has_waiting_step` whether an approval waits.
fn display_status(status: WorkflowRunStatus, live: bool, has_waiting_step: bool) -> DisplayStatus {
    match status {
        WorkflowRunStatus::Running if live => DisplayStatus::Running,
        WorkflowRunStatus::Running => DisplayStatus::Interrupted,
        // Every decision is made, but nobody went on with the run.
        WorkflowRunStatus::Waiting if !has_waiting_step => DisplayStatus::Interrupted,
        WorkflowRunStatus::Waiting => DisplayStatus::Waiting,
        WorkflowRunStatus::Completed => DisplayStatus::Completed,
        WorkflowRunStatus::Failed => DisplayStatus::Failed,
        WorkflowRunStatus::Cancelled => DisplayStatus::Cancelled,
    }
}

/// Read what the run `row` needs to continue.
///
/// # Errors
///
/// [`WorkflowError::Refused`] when its folder is gone: its steps would fail
/// and end the run. [`WorkflowError::Internal`] when the records are broken.
fn stored_progress(row: &WorkflowRunRow) -> Result<Progress, WorkflowError> {
    if !std::path::Path::new(&row.working_dir).is_dir() {
        return Err(WorkflowError::Refused(format!(
            "run `{}` works in {}, which does not exist",
            row.id, row.working_dir
        )));
    }
    Ok(Progress::from_run(row)?)
}

/// Read the steps of the run `row` and decide what to show for it.
fn read_report(
    storage: &Storage,
    row: WorkflowRunRow,
    stale_before: i64,
) -> anyhow::Result<RunReport> {
    let steps = storage.workflow_steps(&row.id)?;
    let waiting = waiting_approvals(&row, &steps);
    let status = display_status(
        row.status,
        is_live(row.owner.as_deref(), row.heartbeat_ms, stale_before),
        !waiting.is_empty(),
    );
    let cost = storage.session_tree_cost(&row.run_session_id)?;
    let parts = storage.workflow_parts(&row.id)?;
    Ok(RunReport {
        cost,
        parts,
        run: row,
        status,
        steps,
        waiting,
    })
}

/// The approvals among `steps` that wait, with their texts.
fn waiting_approvals(run: &WorkflowRunRow, steps: &[WorkflowStepRow]) -> Vec<WaitingApproval> {
    let waiting: Vec<&str> = steps
        .iter()
        .filter(|step| step.status == WorkflowStepStatus::Waiting)
        .map(|step| step.step.as_str())
        .collect();
    // Most reports are of runs that wait for nothing and need no replay.
    if waiting.is_empty() {
        return Vec::new();
    }
    let progress = Progress::replay(run, steps).map_err(|e| format!("{e:#}"));
    waiting
        .into_iter()
        .map(|step| {
            let text = match &progress {
                Ok(progress) => progress.approval_text(step).map_err(|e| format!("{e:#}")),
                Err(e) => Err(e.clone()),
            };
            WaitingApproval {
                step: step.to_string(),
                message: text.unwrap_or_else(|e| {
                    format!("(the text of this approval cannot be shown: {e})")
                }),
            }
        })
        .collect()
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

/// The agent and the model that is set for it, of each step that has a role.
fn role_agents(workflow: &Workflow) -> Vec<(String, Option<String>)> {
    let used = workflow.steps.values().filter_map(|step| match step {
        Step::Agent { role, .. } => Some(role),
        Step::Check {
            role, run: None, ..
        }
        | Step::Foreach {
            role, run: None, ..
        } => role.as_ref(),
        Step::Check { run: Some(_), .. }
        | Step::Foreach { run: Some(_), .. }
        | Step::Command { .. }
        | Step::Team { .. }
        | Step::Desktop { .. }
        | Step::Condition { .. }
        | Step::Ask { .. }
        | Step::Approval { .. } => None,
    });
    let roles = used.filter_map(|name| workflow.roles.get(name));
    let agents = roles.map(|role| (role.agent.clone(), role.model.clone()));
    agents.collect()
}

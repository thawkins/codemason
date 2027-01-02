//! Scheduled jobs: the job created in the app ([`AppJob`]), and the records of
//! runs: where a job comes from, what started a run, how it ended and the
//! record kept of it.
//!
//! The durable store lives in `codemason-storage`
//! (`Storage::start_scheduled_run` et al.). Timestamps are stored as RFC 3339
//! (UTC) strings in SQLite and carried here as [`chrono::DateTime<Utc>`].
//! Depends on `chrono`, `serde` and the schedule grammar of [`crate::schedule`].

use std::collections::BTreeMap;

use chrono::{DateTime, Utc};
use serde::{Deserialize, Serialize};

use crate::schedule::{Schedule, ScheduleParseError, parse_schedule};

/// Where a job is defined.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum JobSource {
    /// Created in the app.
    App,
    /// Declared in the user config.
    Config,
}

impl JobSource {
    /// The stable lowercase label persisted and rendered.
    #[must_use]
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::App => "app",
            Self::Config => "config",
        }
    }

    /// Parse a stored label back into a source, defaulting to [`Self::Config`]
    /// for an unrecognised value so a corrupt row never fails a read.
    #[must_use]
    pub fn from_label(label: &str) -> Self {
        match label {
            "app" => Self::App,
            _ => Self::Config,
        }
    }
}

impl std::fmt::Display for JobSource {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(self.as_str())
    }
}

/// What started a run.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum RunTrigger {
    /// An inbound webhook POST.
    Webhook,
    /// The job's due time was reached.
    Schedule,
    /// A person asked for the run.
    Manual,
}

impl RunTrigger {
    /// The stable lowercase label persisted and rendered.
    #[must_use]
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::Webhook => "webhook",
            Self::Schedule => "schedule",
            Self::Manual => "manual",
        }
    }

    /// Parse a stored label back into a trigger, defaulting to [`Self::Manual`]
    /// for an unrecognised value so a corrupt row never fails a read.
    #[must_use]
    pub fn from_label(label: &str) -> Self {
        match label {
            "webhook" => Self::Webhook,
            "schedule" => Self::Schedule,
            _ => Self::Manual,
        }
    }
}

impl std::fmt::Display for RunTrigger {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(self.as_str())
    }
}

/// How a run ended.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum RunOutcome {
    /// The run completed successfully.
    Success,
    /// The run failed (agent error, provisioning failure, or dispatch error).
    Error,
    /// The run was cancelled before completion.
    Cancelled,
    /// The run never started because an earlier one was still going.
    Skipped,
}

impl RunOutcome {
    /// The stable lowercase label persisted and rendered.
    #[must_use]
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::Success => "success",
            Self::Error => "error",
            Self::Cancelled => "cancelled",
            Self::Skipped => "skipped",
        }
    }

    /// Parse a stored label back into an outcome, defaulting to [`Self::Error`]
    /// for an unrecognised value so a corrupt row never reads as a success.
    #[must_use]
    pub fn from_label(label: &str) -> Self {
        match label {
            "success" => Self::Success,
            "cancelled" => Self::Cancelled,
            "skipped" => Self::Skipped,
            _ => Self::Error,
        }
    }
}

impl std::fmt::Display for RunOutcome {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(self.as_str())
    }
}

/// What a step of a workflow waits for a person to do.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum WaitKind {
    /// Approve or reject.
    Approval,
    /// Fill in a form.
    Answer,
}

/// How the workflow run that a job started stands.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum RunStanding {
    /// A process runs it, or takes it up after an answer.
    Running,
    /// It waits for a person to decide on an approval. It can wait for the answers to
    /// a form as well.
    Waiting,
    /// It waits for a person to fill in a form, and for no approval.
    WaitingForAnswer,
    /// It has not ended, but nobody runs it.
    Interrupted,
    /// It is over.
    Ended(RunOutcome),
}

/// The durable record of one run of a scheduled job.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ScheduledRun {
    /// Unique run identifier.
    pub id: String,
    /// Where the job is defined.
    pub source: JobSource,
    /// The job this run belongs to.
    pub job_id: String,
    /// Folder the run works in.
    pub directory: String,
    /// What started the run.
    pub trigger: RunTrigger,
    /// When the run started (UTC).
    pub started_at: DateTime<Utc>,
    /// When the run ended (UTC), or `None` while running.
    pub ended_at: Option<DateTime<Utc>>,
    /// How the run ended, or `None` while running.
    pub outcome: Option<RunOutcome>,
    /// The execution backend the run's agent worked in.
    pub backend: String,
    /// A reference to the run output: a child session id or an output-file path.
    pub output_ref: Option<String>,
    /// The session the run's agent works in.
    pub session_id: Option<String>,
    /// Why the run ended that way, if a reason was given.
    pub detail: Option<String>,
    /// The run is paused, so it does not hold back the next one.
    pub suspended: bool,
    /// The workflow it runs; `None` for a run of an agent.
    pub workflow: Option<String>,
    /// The workflow run it started, once there is one.
    pub workflow_run_id: Option<String>,
    /// How that workflow run stands, where a reader has looked it up. Never
    /// stored, and `None` as read from storage.
    pub standing: Option<RunStanding>,
}

impl ScheduledRun {
    /// Create a run record started now with no terminal state yet.
    ///
    /// Takes the run `id`, the job's `source` and `job_id`, the run folder
    /// `directory`, what started it and the execution `backend`.
    #[must_use]
    pub fn start(
        id: String,
        source: JobSource,
        job_id: String,
        directory: String,
        trigger: RunTrigger,
        backend: String,
    ) -> Self {
        Self {
            id,
            source,
            job_id,
            directory,
            trigger,
            started_at: Utc::now(),
            ended_at: None,
            outcome: None,
            backend,
            output_ref: None,
            session_id: None,
            detail: None,
            suspended: false,
            workflow: None,
            workflow_run_id: None,
            standing: None,
        }
    }

    /// Whether the run has reached a terminal state.
    #[must_use]
    pub const fn is_terminal(&self) -> bool {
        self.ended_at.is_some()
    }
}

/// The workflow a job runs and the values of its inputs, by name.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct JobWorkflow {
    /// The name of the workflow.
    pub name: String,
    /// The value of each input that is given.
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    pub inputs: BTreeMap<String, String>,
}

/// What a job created in the app does. A type of its own, so that no reader can
/// take the missing prompt of a workflow job for an empty one.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum JobWork {
    /// An agent is asked to do something.
    Agent {
        /// The agent that runs it.
        agent: String,
        /// What the agent is asked to do.
        prompt: String,
    },
    /// A workflow runs.
    Workflow(JobWorkflow),
}

/// A job created in the app.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct AppJob {
    /// The job's id, unique over all folders.
    pub id: String,
    /// What it does.
    pub work: JobWork,
    /// The folder of the project the job belongs to.
    pub directory: String,
    /// The schedule as typed.
    pub schedule: String,
    /// What the clock time of the schedule meant when the job was created; the
    /// text read again on a later day would give another one.
    pub start_at: Option<DateTime<Utc>>,
    /// The session the runs live in, once there is one.
    pub session_id: Option<String>,
    /// Whether the schedule starts it.
    pub enabled: bool,
    /// Whether it carries loop state from one run to the next.
    pub stateful: bool,
    /// Whether each run restarts its session.
    pub reset_session: bool,
    /// When it is next due.
    pub next_due: DateTime<Utc>,
    /// Start time of the last run the schedule started.
    pub last_fired: Option<DateTime<Utc>>,
    /// When the job was created.
    pub created_at: DateTime<Utc>,
}

impl AppJob {
    /// A new job: enabled, not stateful, restarting its session, bound to
    /// none.
    ///
    /// Takes the job's `id`, the `agent` and `prompt` it runs, the project
    /// folder `directory`, the `schedule` as typed and the current time `now`.
    ///
    /// # Errors
    ///
    /// Returns [`ScheduleParseError`] if `schedule` cannot be read.
    pub fn new(
        id: String,
        agent: String,
        prompt: String,
        directory: String,
        schedule: &str,
        now: DateTime<Utc>,
    ) -> Result<Self, ScheduleParseError> {
        let work = JobWork::Agent { agent, prompt };
        Self::with_work(id, work, directory, schedule, now)
    }

    /// [`Self::new`] for a job that runs `workflow`. It never has a session and
    /// is not stateful.
    ///
    /// # Errors
    ///
    /// Returns [`ScheduleParseError`] if `schedule` cannot be read.
    pub fn for_workflow(
        id: String,
        workflow: JobWorkflow,
        directory: String,
        schedule: &str,
        now: DateTime<Utc>,
    ) -> Result<Self, ScheduleParseError> {
        let work = JobWork::Workflow(workflow);
        Self::with_work(id, work, directory, schedule, now)
    }

    /// The agent that runs it; `None` for a job that runs a workflow.
    #[must_use]
    pub fn agent(&self) -> Option<&str> {
        match &self.work {
            JobWork::Agent { agent, .. } => Some(agent),
            JobWork::Workflow(_) => None,
        }
    }

    /// The new job that does `work`.
    fn with_work(
        id: String,
        work: JobWork,
        directory: String,
        schedule: &str,
        now: DateTime<Utc>,
    ) -> Result<Self, ScheduleParseError> {
        let parsed = parse_schedule(schedule, now)?;
        Ok(Self {
            id,
            work,
            directory,
            schedule: schedule.to_string(),
            start_at: parsed.schedule.start_at,
            session_id: None,
            enabled: true,
            stateful: false,
            reset_session: true,
            next_due: parsed.next_due,
            last_fired: None,
            created_at: now,
        })
    }

    /// The schedule text parsed again, with [`Self::start_at`] put back.
    ///
    /// # Errors
    ///
    /// Returns [`ScheduleParseError`] if the stored text cannot be read.
    pub fn parsed_schedule(&self) -> Result<Schedule, ScheduleParseError> {
        let mut schedule = parse_schedule(&self.schedule, self.created_at)?.schedule;
        schedule.start_at = self.start_at;
        Ok(schedule)
    }
}

//! Adding, pausing and resuming the jobs created in the app: the rules that
//! every caller shares.
//!
//! The functions block on the database and the file system; async callers go
//! through [`SessionProcessor::storage_op`].
//!
//! Depends on `codemason-storage` and the schedule grammar of `codemason-types`.
//!
//! [`SessionProcessor::storage_op`]: crate::session::processor::SessionProcessor::storage_op

use std::path::Path;

use chrono::{DateTime, Utc};
use codemason_storage::Storage;
use codemason_types::schedule::{JOB_ID_MAX_LEN, ScheduleParseError, valid_job_id};
use codemason_types::{AppJob, JobWorkflow};

use super::job::canonical;

/// What a new job is made of, as typed.
#[derive(Debug, Clone, Copy)]
pub struct NewAppJob<'a> {
    /// The job's id, unique over all folders.
    pub id: &'a str,
    /// The agent that runs it.
    pub agent: &'a str,
    /// When it runs.
    pub schedule: &'a str,
    /// What the agent is asked to do.
    pub prompt: &'a str,
    /// The folder of the project it runs in.
    pub folder: &'a Path,
    /// Whether each run restarts the job's session.
    pub reset_session: bool,
}

/// What a new job that runs a workflow is made of.
#[derive(Debug, Clone)]
pub struct NewAppWorkflow<'a> {
    /// The job's id, unique over all folders.
    pub id: &'a str,
    /// When it runs.
    pub schedule: &'a str,
    /// The folder of the project it runs in.
    pub folder: &'a Path,
    /// The workflow and the values of its inputs.
    pub workflow: JobWorkflow,
}

/// Why a job was not added or switched.
#[derive(Debug, thiserror::Error)]
pub enum AppJobError {
    /// The id cannot be used.
    #[error(
        "`{0}` is not a usable name: use letters, digits, - _ or . (at most {JOB_ID_MAX_LEN} \
         characters)"
    )]
    BadId(String),
    /// No agent was given.
    #[error("An agent is required: it is what runs the prompt.")]
    NoAgent,
    /// No prompt was given.
    #[error("A prompt is required: it is what the agent is asked to do.")]
    NoPrompt,
    /// No workflow was named.
    #[error("A workflow is required: it is what the job runs.")]
    NoWorkflow,
    /// The schedule cannot be read.
    #[error("`{text}` is not a schedule: {reason}")]
    BadSchedule {
        /// The schedule as typed.
        text: String,
        /// What is wrong with it.
        reason: String,
    },
    /// Another job has this id.
    #[error("A scheduled job named `{id}` already exists (in {folder}).")]
    Taken {
        /// The id.
        id: String,
        /// The folder of the job that has it.
        folder: String,
    },
    /// No job has this id.
    #[error("No scheduled job is named `{0}`.")]
    Unknown(String),
    /// The only time of this one-shot has passed.
    #[error("The time of `{0}` has passed. Add it again with a new time.")]
    TimePassed(String),
    /// The database failed.
    #[error(transparent)]
    Storage(#[from] anyhow::Error),
}

/// Stores the job `new`, created at `now`, and returns it.
///
/// # Errors
///
/// Returns the first rule that `new` breaks, or the error of the database.
pub fn add_app_job(
    storage: &Storage,
    new: &NewAppJob<'_>,
    now: DateTime<Utc>,
) -> Result<AppJob, AppJobError> {
    let id = checked_id(new.id)?;
    let prompt = new.prompt.trim();
    if prompt.is_empty() {
        return Err(AppJobError::NoPrompt);
    }
    let agent = new.agent.trim();
    if agent.is_empty() {
        return Err(AppJobError::NoAgent);
    }
    let schedule = new.schedule.trim();
    let folder = canonical(new.folder.to_path_buf());
    let mut job = AppJob::new(
        id.to_string(),
        agent.to_string(),
        prompt.to_string(),
        folder.display().to_string(),
        schedule,
        now,
    )
    .map_err(|e| bad_schedule(schedule, &e))?;
    job.reset_session = new.reset_session;
    insert(storage, job)
}

/// [`add_app_job`] for a job that runs a workflow. Whether the workflow exists
/// and its inputs fit is checked by each run.
///
/// # Errors
///
/// Returns the first rule that `new` breaks, or the error of the database.
pub fn add_app_workflow(
    storage: &Storage,
    new: &NewAppWorkflow<'_>,
    now: DateTime<Utc>,
) -> Result<AppJob, AppJobError> {
    let id = checked_id(new.id)?;
    let mut workflow = new.workflow.clone();
    workflow.name = workflow.name.trim().to_string();
    if workflow.name.is_empty() {
        return Err(AppJobError::NoWorkflow);
    }
    let schedule = new.schedule.trim();
    let folder = canonical(new.folder.to_path_buf());
    let job = AppJob::for_workflow(
        id.to_string(),
        workflow,
        folder.display().to_string(),
        schedule,
        now,
    )
    .map_err(|e| bad_schedule(schedule, &e))?;
    insert(storage, job)
}

/// `id` without the space around it, if a job can have it.
fn checked_id(id: &str) -> Result<&str, AppJobError> {
    let id = id.trim();
    if !valid_job_id(id) {
        return Err(AppJobError::BadId(id.to_string()));
    }
    Ok(id)
}

/// Stores `job` unless another one has its id.
fn insert(storage: &Storage, job: AppJob) -> Result<AppJob, AppJobError> {
    loop {
        if storage.insert_app_job(&job)? {
            return Ok(job);
        }
        // The insert decides, so two processes cannot both add the id. If the
        // other job is deleted before it is read here, the id is free again.
        if let Some(other) = storage.app_job(&job.id)? {
            return Err(AppJobError::Taken {
                id: job.id,
                folder: other.directory,
            });
        }
    }
}

/// Switches job `id` on or off at `now` and returns it.
///
/// Switching a job on never starts it for a time it was off: a repeating job
/// goes on at its next time, and a one-shot whose time has passed is refused,
/// because one that has run is stored as switched off too. A job that is on
/// already is left as it is.
///
/// # Errors
///
/// Returns [`AppJobError::Unknown`], [`AppJobError::TimePassed`],
/// [`AppJobError::BadSchedule`] when the stored text cannot be read any more,
/// or the error of the database.
pub fn set_app_job_enabled(
    storage: &Storage,
    id: &str,
    enabled: bool,
    now: DateTime<Utc>,
) -> Result<AppJob, AppJobError> {
    let id = id.trim();
    let unknown = || AppJobError::Unknown(id.to_string());
    let mut job = storage.app_job(id)?.ok_or_else(unknown)?;
    if job.enabled == enabled {
        return Ok(job);
    }
    let mut moved_to = None;
    if enabled && job.next_due <= now {
        let schedule = job
            .parsed_schedule()
            .map_err(|e| bad_schedule(&job.schedule, &e))?;
        let next = schedule
            .advance_next_due(job.next_due, now)
            .ok_or_else(|| AppJobError::TimePassed(id.to_string()))?;
        job.next_due = next;
        moved_to = Some(next);
    }
    if !storage.set_app_job_enabled(id, enabled, moved_to)? {
        return Err(unknown());
    }
    job.enabled = enabled;
    Ok(job)
}

/// The error for the schedule `text` that could not be read.
fn bad_schedule(text: &str, reason: &ScheduleParseError) -> AppJobError {
    AppJobError::BadSchedule {
        text: text.to_string(),
        reason: reason.to_string(),
    }
}

//! The columns in which `/scheduled` and `cdmn scheduled` show jobs and runs.
//!
//! Both commands take their cells from here and add only their layout: the app
//! a Markdown table, the shell aligned columns. Times are shown on the reader's
//! own clock. The cells are plain text as stored, so a caller that writes to a
//! terminal must take control characters out of them.
//!
//! Depends on `codemason-agent` (the jobs as listed), `codemason-types` (runs)
//! and [`crate::scheduled_panel`] (the words for times).

use chrono::{DateTime, FixedOffset, Utc};
use codemason_agent::scheduled::{JobDefinition, ListedJob, run_state};
use codemason_types::ScheduledRun;

use crate::scheduled_panel::{display_instant, due_in_words, local_zone};

/// How many runs the `log` sub-command shows.
pub const LOG_SHOWN: usize = 100;

/// The columns of a list of jobs, in the order of [`job_cells`].
pub const JOB_COLUMNS: [&str; 8] = [
    "Id", "Source", "Agent", "Starts", "State", "Next due", "Folder", "Notes",
];

/// The place of the job's id in [`JOB_COLUMNS`].
pub(crate) const JOB_ID_COLUMN: usize = 0;

/// The columns of a list of runs, in the order of [`run_cells`].
pub const RUN_COLUMNS: [&str; 7] = [
    "Started", "Job", "Source", "Trigger", "Outcome", "Backend", "Reason",
];

/// The place of the job's id in [`RUN_COLUMNS`].
pub(crate) const RUN_JOB_COLUMN: usize = 1;

/// The cells of `job` under [`JOB_COLUMNS`], with waits measured from `now`.
#[must_use]
pub fn job_cells(job: &ListedJob, now: DateTime<Utc>) -> [String; 8] {
    let zone = zone_of(job, now);
    [
        job.id().to_string(),
        job.source().to_string(),
        work(job),
        job.starts_on(zone),
        job.state().to_string(),
        next_due(job, now, zone),
        job.directory.clone(),
        notes(job),
    ]
}

/// The cells of `run` under [`RUN_COLUMNS`].
#[must_use]
pub fn run_cells(run: &ScheduledRun) -> [String; 7] {
    [
        display_instant(run.started_at, local_zone(run.started_at)),
        run.job_id.clone(),
        run.source.to_string(),
        run.trigger.as_str().to_string(),
        run_state(run).to_string(),
        run.backend.clone(),
        run_reason(run),
    ]
}

/// Why `run` ended as it did, after the workflow it ran; `-` when neither is
/// known.
fn run_reason(run: &ScheduledRun) -> String {
    let workflow = run.workflow.as_deref().map(of_workflow);
    let parts: Vec<_> = workflow.into_iter().chain(run.detail.clone()).collect();
    if parts.is_empty() {
        return "-".to_string();
    }
    parts.join("; ")
}

/// What the `log` sub-command says when there is no run: of the job `name`, or
/// without a `name` of any job.
#[must_use]
pub fn empty_log(name: Option<&str>) -> String {
    let of_job = name.map_or_else(String::new, |name| format!(" for job `{name}`"));
    format!("No execution log entries{of_job}.")
}

/// The reader's own zone at the time that is shown for `job`.
#[must_use]
pub fn zone_of(job: &ListedJob, now: DateTime<Utc>) -> FixedOffset {
    local_zone(job.next_due.unwrap_or(now))
}

/// The agent of `job`, or `default` when a job of the config names none; for a
/// job that runs a workflow, `Workflow: <name>`.
#[must_use]
pub fn work(job: &ListedJob) -> String {
    if let Some(workflow) = job.definition.workflow() {
        return of_workflow(&workflow.name);
    }
    let agent = match &job.definition {
        JobDefinition::App(job) => job.agent().unwrap_or_default(),
        JobDefinition::Config(job) => job.agent.as_deref().unwrap_or("default"),
    };
    agent.to_string()
}

fn of_workflow(name: &str) -> String {
    format!("Workflow: {name}")
}

/// When `job` runs next, or `-` when no schedule will start it.
pub(crate) fn next_due(job: &ListedJob, now: DateTime<Utc>, zone: FixedOffset) -> String {
    job.upcoming()
        .map_or_else(|| "-".to_string(), |due| due_in_words(due, now, zone))
}

/// What is special about `job`, or `-`.
pub(crate) fn notes(job: &ListedJob) -> String {
    let mut notes = Vec::new();
    if let Some(backend) = job.shown_backend() {
        notes.push(format!("backend {backend}"));
    }
    let kinds = job.notifications();
    if !kinds.is_empty() {
        notes.push(format!("notifies {}", kinds.join(", ")));
    }
    if job.waits_for_answer {
        notes.push("waiting for an answer".to_string());
    } else if job.waiting {
        notes.push("waiting for approval".to_string());
    } else if job.running {
        notes.push("running".to_string());
    }
    notes.extend(job.warnings());
    if notes.is_empty() {
        return "-".to_string();
    }
    notes.join("; ")
}

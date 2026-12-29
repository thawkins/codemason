//! One run of a scheduled job that runs a workflow, from its record until this
//! process stops advancing the workflow.
//!
//! The workflow, its agents and its rules are those of the job's folder, never
//! those of the process. Until the workflow run exists the run of the job is
//! kept alive and ended as that of an agent is. From then on it follows its
//! workflow run, which has a heartbeat of its own and can wait for days, be
//! answered elsewhere and be ended by another process, so from the link on the
//! run is only ever ended by settling it (see the `settle` module).
//!
//! Depends on [`WorkflowService`] to start and advance the workflow, and on
//! `codemason-workflow` to mark a payload as data.

use std::panic::AssertUnwindSafe;
use std::path::Path;
use std::sync::Arc;
use std::time::Duration;

use anyhow::Context as _;
use chrono::Utc;
use codemason_config::Config;
use codemason_storage::Settled;
use codemason_types::sanitize::redact_secrets;
use codemason_types::{JobWorkflow, RunOutcome, ScheduledRun};
use codemason_workflow::wrap_payload;
use futures::FutureExt;

use super::run::{conclude, lost, until_stored, unusable_folder, wait_for_mcp};
use super::settle::Settler;
use super::{FinishedRun, JobEngine, StartedRun, Work, app_run};
use crate::session::processor::SessionProcessor;
use crate::workflow::{
    LoadedWorkflow, RunEnd, RunHandle, WorkflowError, WorkflowService, load_workflow,
};

/// Puts the `payload` of a webhook, marked as data, in place of `{{payload}}` in
/// the input values of a config job. What was put in is never read again, here
/// or by the runner, so a payload cannot bring a template of its own.
pub(super) fn fill_payload(workflow: &mut JobWorkflow, payload: &str) {
    let payload = wrap_payload(payload);
    for value in workflow.inputs.values_mut() {
        *value = value.replace("{{payload}}", &payload);
    }
}

/// The label that a run of a workflow in `folder` is recorded with: the backend
/// of the project there, or else that of the folder's own config.
///
/// A config that cannot be read does not matter here: the run ends for that
/// reason before anything works in a backend.
pub(super) async fn backend_label(
    processor: &SessionProcessor,
    folder: &Path,
) -> anyhow::Result<String> {
    let folder = folder.to_path_buf();
    processor
        .storage_op(move |s| {
            let setting = s.new_session_backend(&folder.display().to_string())?;
            Ok(setting.unwrap_or_else(|| own_backend(&folder)))
        })
        .await
}

/// The label of the backend that the folder's own config sets.
pub(super) fn own_backend(folder: &Path) -> String {
    app_run::general_backend(&Config::load_own(folder).unwrap_or_default())
}

/// Loads and checks the workflow `name` as a job in `folder` runs it: with the
/// agents of the folder's own config. [`WorkflowService::load`] would look for
/// them in the config of the process. Reads files, so async callers go through
/// `spawn_blocking`.
///
/// # Errors
///
/// Returns why the config of `folder` or the workflow cannot be used.
pub fn load_job_workflow(name: &str, folder: &Path) -> Result<LoadedWorkflow, WorkflowError> {
    load_workflow(name, folder, &Config::load_own(folder)?)
}

/// How a recorded run got to its workflow run.
enum Beginning {
    /// The workflow run exists, is linked to the run and advances here.
    Linked(WorkflowService, RunHandle),
    /// No runner is known to advance one, for this reason.
    Failed(String),
    /// Another engine has ended the run.
    Lost,
}

/// Starts the workflow of a recorded run, waits until this process stops
/// advancing it, and closes the run if the workflow is over by then.
///
/// A run that waits for an approval comes back open, without an outcome.
///
/// # Errors
///
/// Returns an error when the database fails for longer than `patience`. Without
/// `patience` it waits for the database for ever.
pub(super) async fn execute(
    engine: Arc<JobEngine>,
    started: StartedRun,
    patience: Option<Duration>,
) -> anyhow::Result<FinishedRun> {
    let begun = AssertUnwindSafe(begin(&engine, &started)).catch_unwind();
    let begun = begun
        .await
        .unwrap_or_else(|_| Beginning::Failed("the run stopped unexpectedly".to_string()));
    match begun {
        Beginning::Linked(service, handle) => {
            follow(&engine, started, &service, handle, patience).await
        }
        Beginning::Failed(reason) => {
            let reason = redact_secrets(&reason);
            let mut run = started.run.clone();
            tracing::warn!(job = %run.job_id, run = %run.id, %reason, "scheduled run failed");
            // It may have failed after the link. Left as it is, the workflow run
            // would look alive and hold back the next start.
            let release = || release(&engine, &run.id);
            run.workflow_run_id = until_stored(&engine, &run.id, patience, release).await?;
            if run.workflow_run_id.is_some() {
                return settled(&engine, run, patience).await;
            }
            run.detail = Some(reason);
            if conclude(&engine, &started, &mut run, RunOutcome::Error, patience).await? {
                Ok(FinishedRun { run, reply: None })
            } else {
                Ok(lost(&engine, run).await)
            }
        }
        Beginning::Lost => Ok(lost(&engine, started.run).await),
    }
}

/// Everything up to the link between the run of `started` and its workflow run.
async fn begin(engine: &JobEngine, started: &StartedRun) -> Beginning {
    let (job, run) = (&started.job, &started.run.id);
    let workflow = match &job.work {
        Work::Workflow(workflow) => workflow,
        Work::Agent { .. } => return Beginning::Failed("the job runs an agent".to_string()),
    };
    if let Some(reason) = unusable_folder(&job.directory) {
        return Beginning::Failed(reason);
    }
    if !wait_for_mcp(engine, run).await {
        return Beginning::Lost;
    }
    // Read only now, and not when the run was recorded: the file as it is at the
    // start counts.
    let (name, folder) = (workflow.name.clone(), job.directory.clone());
    let loaded = tokio::task::spawn_blocking(move || load_job_workflow(&name, &folder))
        .await
        .context("the workflow could not be loaded");
    let loaded = match loaded {
        Ok(Ok(loaded)) => loaded,
        // The whole chain, which the text of this variant leaves out.
        Ok(Err(WorkflowError::Internal(e))) | Err(e) => {
            return Beginning::Failed(format!("{e:#}"));
        }
        Ok(Err(e)) => return Beginning::Failed(e.to_string()),
    };
    let service = WorkflowService::new(Arc::clone(&engine.processor), job.directory.clone())
        .with_timing(engine.timing.workflow);
    let inputs = workflow.inputs.clone();
    match service
        .start_for_job(&loaded, inputs, run, &engine.token)
        .await
    {
        Ok(Some(handle)) => Beginning::Linked(service, handle),
        Ok(None) => Beginning::Lost,
        // The whole chain, which the text of this variant leaves out.
        Err(WorkflowError::Internal(e)) => {
            Beginning::Failed(format!("could not start the workflow: {e:#}"))
        }
        Err(e) => Beginning::Failed(e.to_string()),
    }
}

/// Takes the workflow run of the run `id` from its runner, if there are any, and
/// returns its id.
async fn release(engine: &JobEngine, id: &str) -> anyhow::Result<Option<String>> {
    let (id, token) = (id.to_string(), engine.token.clone());
    engine
        .processor
        .storage_op(move |s| s.release_job_workflow_run(&id, &token))
        .await
}

/// Waits until the runner of `handle` stops, then settles the run of `started`.
async fn follow(
    engine: &JobEngine,
    started: StartedRun,
    service: &WorkflowService,
    mut handle: RunHandle,
    patience: Option<Duration>,
) -> anyhow::Result<FinishedRun> {
    let end = handle.ended().await;
    let run = ScheduledRun {
        workflow_run_id: Some(handle.run_id.clone()),
        ..started.run
    };
    match end {
        // A runner that panicked, or gave up because storage failed, leaves a run
        // that still looks alive. Changes nothing if another process has it.
        RunEnd::LostOwnership | RunEnd::Panicked => {
            let interrupt = || async { Ok(service.interrupt(&handle).await?) };
            until_stored(engine, &run.id, patience, interrupt).await?;
        }
        RunEnd::Completed | RunEnd::Failed { .. } | RunEnd::Cancelled | RunEnd::Waiting => {}
    }
    settled(engine, run, patience).await
}

/// Settles `run`, which is linked to its workflow run, now and returns how it
/// stands then.
async fn settled(
    engine: &JobEngine,
    run: ScheduledRun,
    patience: Option<Duration>,
) -> anyhow::Result<FinishedRun> {
    let settle = || async {
        let (config, now) = (engine.config(), Utc::now());
        engine
            .settle_run(&run, &config, now, Settler::Starter)
            .await
    };
    let (settled, message) = until_stored(engine, &run.id, patience, settle).await?;
    engine.publish_waiting().await;
    // The command line ends the process next.
    message.sent().await;
    let run = match settled {
        Settled::Closed(closed) => *closed,
        Settled::Open { .. } | Settled::Unchanged => run,
    };
    Ok(lost(engine, run).await)
}

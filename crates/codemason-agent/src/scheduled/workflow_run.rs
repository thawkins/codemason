//! One run of a scheduled job that runs a workflow, from its record until this
//! process stops advancing the workflow.
//!
//! The workflow, its agents and its rules are those of the job's folder, never
//! those of the process. Until the workflow run exists the run of the job is
//! kept alive and ended as that of an agent is. From then on it follows its
//! workflow run, which has a heartbeat of its own and can wait for days, be
//! answered elsewhere and be ended by another process (see `codemason-storage`,
//! `storage/job_workflows.rs`).
//!
//! Depends on [`WorkflowService`] to start and advance the workflow, and on
//! `codemason-workflow` to mark a payload as data.

use std::panic::AssertUnwindSafe;
use std::path::Path;
use std::sync::Arc;
use std::time::Duration;

use anyhow::Context as _;
use codemason_config::Config;
use codemason_storage::{SettleRule, Settled};
use codemason_types::sanitize::redact_secrets;
use codemason_types::{JobWorkflow, RunOutcome, ScheduledRun};
use codemason_workflow::wrap_payload;
use futures::FutureExt;

use super::run::{conclude, lost, prune, until_stored, unusable_folder, wait_for_mcp};
use super::{FinishedRun, JobEngine, StartedRun, Work, app_run, run_owner};
use crate::session::processor::SessionProcessor;
use crate::workflow::{RunEnd, RunHandle, WorkflowError, WorkflowService, load_workflow};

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
            Ok(setting.unwrap_or_else(|| {
                app_run::general_backend(&Config::load_own(&folder).unwrap_or_default())
            }))
        })
        .await
}

/// How a recorded run got to its workflow run.
enum Beginning {
    /// The workflow run exists, is linked to the run and advances here.
    Linked(WorkflowService, RunHandle),
    /// There is none, for this reason.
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
    // start counts. Not with `WorkflowService::load`, which looks for the agents
    // in the config of the process.
    let (name, folder) = (workflow.name.clone(), job.directory.clone());
    let loaded = tokio::task::spawn_blocking(move || {
        let config = Config::load_own(&folder)?;
        anyhow::Ok(load_workflow(&name, &folder, &config)?)
    })
    .await
    .context("the workflow could not be loaded")
    .and_then(|loaded| loaded);
    let loaded = match loaded {
        Ok(loaded) => loaded,
        Err(e) => return Beginning::Failed(format!("{e:#}")),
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

/// Waits until the runner of `handle` stops, then settles the run of `started`.
async fn follow(
    engine: &JobEngine,
    started: StartedRun,
    service: &WorkflowService,
    mut handle: RunHandle,
    patience: Option<Duration>,
) -> anyhow::Result<FinishedRun> {
    let end = handle.ended().await;
    let id = started.run.id.as_str();
    let handle = &handle;
    let settled = until_stored(engine, id, patience, || async {
        match &end {
            // A runner that panicked, or gave up because storage failed, leaves
            // a run that still looks alive. Changes nothing if another process
            // has it.
            RunEnd::LostOwnership | RunEnd::Panicked => {
                service.interrupt(handle).await?;
            }
            RunEnd::Completed | RunEnd::Failed { .. } | RunEnd::Cancelled | RunEnd::Waiting => {}
        }
        settle(engine, id).await
    })
    .await?;
    let run = match settled {
        Settled::Closed(run) => {
            prune(engine, &started.job, started.config.run_history_cap).await;
            *run
        }
        Settled::Open { .. } => with_standing(engine, lost(engine, started.run).await.run).await,
        Settled::Unchanged => return Ok(lost(engine, started.run).await),
    };
    Ok(FinishedRun { run, reply: None })
}

/// Closes the run `id` of a job if its workflow run is over.
async fn settle(engine: &JobEngine, id: &str) -> anyhow::Result<Settled> {
    let (id, token, stale) = (id.to_string(), engine.token.clone(), engine.timing.stale);
    engine
        .processor
        .storage_op(move |s| {
            let rule = SettleRule {
                at: run_owner(&token, stale),
                announce: false,
                ended_before_ms: None,
            };
            s.settle_job_run(&id, &rule)
        })
        .await
}

/// `run` with how its workflow run stands now, as far as that can be read.
async fn with_standing(engine: &JobEngine, mut run: ScheduledRun) -> ScheduledRun {
    let Some(workflow_run) = run.workflow_run_id.clone() else {
        return run;
    };
    let (token, stale) = (engine.token.clone(), engine.timing.stale);
    let standing = engine
        .processor
        .storage_op(move |s| s.run_standing(&workflow_run, run_owner(&token, stale)))
        .await;
    run.standing = standing.unwrap_or_else(|e| {
        tracing::warn!(run = %run.id, error = %e, "scheduled run: could not read its workflow");
        None
    });
    run
}

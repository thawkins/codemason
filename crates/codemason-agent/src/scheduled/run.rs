//! One run of a scheduled job, from its record to its outcome.
//!
//! The run's agent works in a new session. Two things are tied to its real end,
//! which is when the [`AgentManager`] releases the session, not when the task
//! first reads as finished: the backend setting is removed, and the outcome is
//! read. A force-killed task reads as failed while its agent may still work;
//! without the setting its next command would run on the host.
//!
//! An engine that finds its run ended by another one has lost it: it cancels
//! the agent and writes, stores and sends nothing.

use std::future::Future;
use std::panic::AssertUnwindSafe;
use std::sync::Arc;
use std::time::Instant;

use chrono::Utc;
use codemason_config::AutomationConfig;
use codemason_storage::SessionKind;
use codemason_types::sanitize::redact_secrets;
use codemason_types::{RunOutcome, ScheduledRun};
use futures::FutureExt;

use super::backend::{SessionBackendGuard, backend_descriptor};
use super::notify::notify;
use super::{FinishedRun, Job, JobEngine, StartedRun};
use crate::task::{AgentManager, TaskEntry, TaskStatus, agent_max_steps, incomplete_reply};

/// How the work of a run ended.
enum Ending {
    /// The agent gave its full reply.
    Success(String),
    /// The agent was cancelled.
    Cancelled,
    /// There is no usable reply, for this reason.
    Failed(String),
    /// Another engine has ended the run.
    Lost,
}

/// Runs the agent of a recorded run, then stores the outcome, tells the job's
/// targets and prunes its history.
pub(super) async fn execute(engine: Arc<JobEngine>, started: StartedRun) -> FinishedRun {
    let StartedRun {
        config,
        job,
        prompt,
        mut run,
    } = started;
    // A run left open by a panic would hold back its job until the process ends.
    let ending = AssertUnwindSafe(work(&engine, &job, &prompt, &mut run))
        .catch_unwind()
        .await
        .unwrap_or_else(|_| Ending::Failed("the run stopped unexpectedly".to_string()));

    let session = run.session_id.clone();
    let (outcome, detail, output_ref, reply) = match ending {
        Ending::Success(reply) => {
            let output = write_output(&config, &job, &run.id, &reply).await;
            (RunOutcome::Success, None, output, Some(reply))
        }
        Ending::Cancelled => (RunOutcome::Cancelled, None, session, None),
        Ending::Failed(reason) => {
            let reason = redact_secrets(&reason);
            tracing::warn!(job = %job.id, run = %run.id, %reason, "scheduled run failed");
            (RunOutcome::Error, Some(reason), session, None)
        }
        Ending::Lost => return lost(&engine, run).await,
    };
    run.outcome = Some(outcome);
    run.detail = detail;
    run.output_ref = output_ref;
    run.ended_at = Some(Utc::now());
    if !until_stored(&engine, &run.id, || store_outcome(&engine, &run, outcome)).await {
        return lost(&engine, run).await;
    }
    notify(&job.notify, &run).await;
    prune(&engine, &job, config.run_history_cap).await;
    FinishedRun { run, reply }
}

/// Starts the agent of `run` and waits until it has really ended.
async fn work(engine: &JobEngine, job: &Job, prompt: &str, run: &mut ScheduledRun) -> Ending {
    let folder = job.directory.as_path();
    if !folder.is_absolute() {
        let folder = folder.display();
        return Ending::Failed(format!("folder `{folder}` is not an absolute path"));
    }
    if !folder.is_dir() {
        return Ending::Failed(format!("folder `{}` does not exist", folder.display()));
    }
    let processor = &engine.processor;
    let config = processor.load_config_for(folder);
    let agent = job.agent.as_deref().unwrap_or(&config.default_agent);
    // Resolving an unknown name would silently give a blank agent.
    if !crate::agent::agent_exists(agent, &config, folder) {
        return Ending::Failed(format!("there is no agent `{agent}`"));
    }
    let max_steps = agent_max_steps(processor, &config, agent, folder);
    let Some(manager) = processor.agent_manager.get() else {
        return Ending::Failed("sub-agents are not available".to_string());
    };
    let session = match open_session(engine, job, &run.id).await {
        Ok(Some(session)) => session,
        Ok(None) => return Ending::Lost,
        Err(e) => return Ending::Failed(format!("could not create the session: {e:#}")),
    };
    run.session_id = Some(session.clone());

    let backend = SessionBackendGuard::install(&session, backend_descriptor(&config, &job.backend));
    // Nothing else uses this parent, so nobody else takes the finished task away.
    let parent = format!("scheduled-{}", run.id);
    let launched = async {
        let mut reservation = manager.reserve_session(&session)?;
        manager
            .spawn_in_session(&mut reservation, &parent, agent, prompt, None, folder)
            .await
    }
    .await;
    let task = match launched {
        Ok(task) => task.id,
        Err(e) => return Ending::Failed(format!("could not start the agent: {e:#}")),
    };
    let owned = watch(engine, manager, &run.id, &session, &task).await;
    let entry = manager.get_task(&task).await;
    manager.drain_completed(&parent).await;
    drop(backend);

    // Only the owner may go on to write the output.
    if !owned || !until_stored(engine, &run.id, || beat(engine, &run.id, false)).await {
        return Ending::Lost;
    }
    let Some(entry) = entry else {
        return Ending::Failed("the agent's result is missing".to_string());
    };
    match entry.status {
        TaskStatus::Cancelled => Ending::Cancelled,
        TaskStatus::Completed => match incomplete_reply(processor, &entry, max_steps) {
            None => Ending::Success(entry.result.as_deref().unwrap_or_default().to_string()),
            Some(reason) => Ending::Failed(reason),
        },
        TaskStatus::Failed
        | TaskStatus::TimedOut
        | TaskStatus::Running
        | TaskStatus::Suspended
        | TaskStatus::Terminating => Ending::Failed(failure_reason(&entry)),
    }
}

/// Why the agent of `entry` failed.
fn failure_reason(entry: &TaskEntry) -> String {
    entry.error.as_deref().map_or_else(
        || format!("the agent was {}", entry.status),
        ToString::to_string,
    )
}

/// Creates the session of run `run_id` and stores it on the run; `None` when
/// the run is lost.
async fn open_session(
    engine: &JobEngine,
    job: &Job,
    run_id: &str,
) -> anyhow::Result<Option<String>> {
    let sessions = Arc::clone(&engine.processor.session_manager);
    let folder = job.directory.clone();
    let (run_id, token) = (run_id.to_string(), engine.token.clone());
    engine
        .processor
        .storage_op(move |s| {
            let session = sessions.create_session_of_kind(folder, SessionKind::ScheduledRun)?;
            let owned = s.set_scheduled_run_session(&run_id, &token, &session.id)?;
            Ok(owned.then_some(session.id))
        })
        .await
}

/// Waits until the agent has released `session`, reporting the run as alive.
/// Returns `false` when the run was lost, after which the agent is cancelled
/// but still waited for.
async fn watch(
    engine: &JobEngine,
    manager: &AgentManager,
    run_id: &str,
    session: &str,
    task: &str,
) -> bool {
    let mut owned = true;
    let mut last_beat = Instant::now();
    while manager.suspend_flag_for_session(session).is_some() {
        tokio::time::sleep(engine.timing.poll).await;
        if !owned || last_beat.elapsed() < engine.timing.heartbeat {
            continue;
        }
        last_beat = Instant::now();
        let status = manager.get_task(task).await.map(|entry| entry.status);
        match beat(engine, run_id, status == Some(TaskStatus::Suspended)).await {
            Ok(true) => {}
            Ok(false) => {
                owned = false;
                tracing::warn!(run = %run_id, "scheduled run was taken over; cancelling its agent");
                if let Err(e) = manager.cancel_agent(task).await {
                    tracing::debug!(run = %run_id, error = %e, "the agent is already stopping");
                }
            }
            Err(e) => {
                tracing::warn!(run = %run_id, error = %e, "scheduled run: heartbeat failed");
            }
        }
    }
    owned
}

/// Reports the run as alive; `false` when this engine no longer owns it.
async fn beat(engine: &JobEngine, run_id: &str, suspended: bool) -> anyhow::Result<bool> {
    let (id, token) = (run_id.to_string(), engine.token.clone());
    engine
        .processor
        .storage_op(move |s| {
            s.heartbeat_scheduled_run(&id, &token, Utc::now().timestamp_millis(), suspended)
        })
        .await
}

/// Ends `run` in the database; `false` when this engine no longer owns it.
async fn store_outcome(
    engine: &JobEngine,
    run: &ScheduledRun,
    outcome: RunOutcome,
) -> anyhow::Result<bool> {
    let (run, token) = (run.clone(), engine.token.clone());
    engine
        .processor
        .storage_op(move |s| {
            let (detail, output) = (run.detail.as_deref(), run.output_ref.as_deref());
            s.finish_scheduled_run(&run.id, &token, outcome, detail, output)
        })
        .await
}

/// Repeats `write` until the database takes it, and returns its answer. Giving
/// up would leave a run open that holds back its job until the process ends.
async fn until_stored<F>(engine: &JobEngine, run_id: &str, write: impl Fn() -> F) -> bool
where
    F: Future<Output = anyhow::Result<bool>>,
{
    loop {
        match write().await {
            Ok(owned) => return owned,
            Err(e) => {
                tracing::warn!(run = %run_id, error = %e, "scheduled run: not stored; retrying");
                tokio::time::sleep(engine.timing.heartbeat).await;
            }
        }
    }
}

/// The answer for a run this engine has lost: the record as its new owner left it.
async fn lost(engine: &JobEngine, run: ScheduledRun) -> FinishedRun {
    let stored = engine.get_run(&run.id).await.unwrap_or_else(|e| {
        tracing::warn!(run = %run.id, error = %e, "scheduled run: could not read the record");
        None
    });
    FinishedRun {
        run: stored.unwrap_or(run),
        reply: None,
    }
}

/// Writes the reply to `<run id>.md` and returns its path, or `None`, logged,
/// when that fails.
async fn write_output(
    config: &AutomationConfig,
    job: &Job,
    run_id: &str,
    reply: &str,
) -> Option<String> {
    let dir = config
        .output_dir
        .clone()
        .unwrap_or_else(|| job.directory.join("log").join("automation"));
    let path = dir.join(format!("{run_id}.md"));
    let written = async {
        tokio::fs::create_dir_all(&dir).await?;
        tokio::fs::write(&path, reply).await
    }
    .await;
    match written {
        Ok(()) => Some(path.display().to_string()),
        Err(e) => {
            tracing::warn!(run = %run_id, path = %path.display(), error = %e, "scheduled run: could not write the output");
            None
        }
    }
}

/// Deletes the runs of `job` beyond its `keep` newest.
async fn prune(engine: &JobEngine, job: &Job, keep: usize) {
    let (source, id) = (job.source, job.id.clone());
    let pruned = engine
        .processor
        .storage_op(move |s| s.prune_scheduled_runs(source, &id, keep))
        .await;
    if let Err(e) = pruned {
        tracing::warn!(job = %job.id, error = %e, "scheduled run: could not prune the history");
    }
}

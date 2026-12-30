//! One run of a scheduled job, from its record to its outcome.
//!
//! The agent of a config job works in a new session, that of a job of the app in
//! the job's own one (see [`app_run`]). Two things are tied to its real end,
//! which is when the [`AgentManager`] releases the session, not when the task
//! first reads as finished: the backend setting is removed, and the outcome is
//! read. A force-killed task reads as failed while its agent may still work;
//! without the setting its next command would run on the host.
//!
//! The work of a handler has no session and no agent. It is polled while the
//! heartbeat goes on beside it.
//!
//! An engine that finds its run ended by another one has lost it: it cancels
//! the agent, or drops the handler's work, and writes, stores and sends nothing.

use std::future::Future;
use std::panic::AssertUnwindSafe;
use std::path::Path;
use std::sync::Arc;
use std::time::{Duration, Instant};

use chrono::Utc;
use codemason_config::{Config, ExecutionBackendKind, ScheduledConfig};
use codemason_storage::SessionKind;
use codemason_types::sanitize::redact_secrets;
use codemason_types::{JobSource, RunOutcome, ScheduledRun};
use futures::FutureExt;

use super::backend::{SessionBackendGuard, backend_descriptor, stored_label};
use super::notify::notify;
use super::{FinishedRun, Job, JobEngine, JobKind, Prepared, StartedRun, Work, app_run};
use crate::agent::resolve_agent_with_customs_and_model;
use crate::session::processor::SessionProcessor;
use crate::task::{
    AgentManager, JOB_RUN_PARENT_PREFIX, TaskEntry, TaskStatus, agent_max_steps, incomplete_reply,
};

/// The session a run works in.
pub(super) struct OpenedSession {
    /// The session's id.
    pub(super) id: String,
    /// Whether an earlier run has worked in it.
    pub(super) reused: bool,
}

/// How the work of a run ended.
enum Ending {
    /// The agent gave its full reply.
    Success(String),
    /// A handler did its work, with this to record.
    Handled(Option<String>),
    /// The agent was cancelled.
    Cancelled,
    /// There is no usable reply, for this reason.
    Failed(String),
    /// Another engine has ended the run.
    Lost,
    /// The database did not answer for as long as the caller waits.
    Unanswered(anyhow::Error),
}

/// Runs the agent of a recorded run, or the work `handled` of its handler, then
/// stores the outcome, tells the job's targets and prunes its history.
///
/// # Errors
///
/// Returns an error when the database fails for longer than `patience` after
/// the agent has ended. Without `patience` it waits for the database for ever.
pub(super) async fn execute(
    engine: Arc<JobEngine>,
    started: StartedRun,
    handled: Option<Prepared>,
    patience: Option<Duration>,
) -> anyhow::Result<FinishedRun> {
    let mut run = started.run.clone();
    let (job, config) = (&started.job, &started.config);
    // Held out here so that a panic in `work` does not remove the setting while
    // the agent still works.
    let mut backend = None;
    let worked = match handled {
        Some(prepared) => {
            let working = work_handled(&engine, job, &run.id, prepared);
            AssertUnwindSafe(working).catch_unwind().await
        }
        None => {
            let working = work(&engine, &started, patience, &mut run, &mut backend);
            AssertUnwindSafe(working).catch_unwind().await
        }
    };
    let ending = match worked {
        Ok(ending) => ending,
        Err(_) => recover(&engine, &run).await,
    };
    drop(backend);

    let session = run.session_id.clone();
    let (outcome, detail, output_ref, reply) = match ending {
        Ending::Success(reply) => {
            let output = match &job.kind {
                JobKind::Config { .. } => write_output(config, job, &run.id, &reply).await,
                JobKind::App { stateful, .. } => {
                    if *stateful {
                        app_run::save_notes(job, &reply).await;
                    }
                    session
                }
            };
            (RunOutcome::Success, None, output, Some(reply))
        }
        Ending::Handled(detail) => {
            let detail = detail.map(|detail| redact_secrets(&detail));
            (RunOutcome::Success, detail, None, None)
        }
        Ending::Cancelled => (RunOutcome::Cancelled, None, session, None),
        Ending::Failed(reason) => {
            let reason = redact_secrets(&reason);
            tracing::warn!(job = %job.id, run = %run.id, %reason, "scheduled run failed");
            (RunOutcome::Error, Some(reason), session, None)
        }
        Ending::Lost => return Ok(lost(&engine, run).await),
        Ending::Unanswered(e) => return Err(e),
    };
    run.detail = detail;
    run.output_ref = output_ref;
    let stored = conclude(&engine, &started, &mut run, outcome, patience).await;
    if !matches!(stored, Ok(true)) {
        if let (JobKind::Config { .. }, Some(_), Some(output)) =
            (&job.kind, &reply, &run.output_ref)
        {
            remove_output(&run.id, output).await;
        }
        stored?;
        return Ok(lost(&engine, run).await);
    }
    Ok(FinishedRun { run, reply })
}

/// Ends `run`, the record of `started`, now with `outcome`, tells the job's
/// targets and prunes its history. Returns `false`, having told nobody, when
/// this engine has lost the run.
///
/// # Errors
///
/// Returns an error when the database fails for longer than `patience`.
pub(super) async fn conclude(
    engine: &JobEngine,
    started: &StartedRun,
    run: &mut ScheduledRun,
    outcome: RunOutcome,
    patience: Option<Duration>,
) -> anyhow::Result<bool> {
    run.outcome = Some(outcome);
    run.ended_at = Some(Utc::now());
    let store = || store_outcome(engine, run, outcome);
    if !until_stored(engine, &run.id, patience, store).await? {
        return Ok(false);
    }
    match &started.job.kind {
        JobKind::Config {
            notify: targets, ..
        } => notify(targets, run).await,
        JobKind::App { .. } => {}
    }
    prune(engine, &started.job, started.config.run_history_cap).await;
    Ok(true)
}

/// Starts the agent of `started`, whose record is `run`, and waits until it has
/// really ended. Puts the guard of the run's backend setting into `backend`, for
/// the caller to drop. `patience` is that of [`execute`].
async fn work(
    engine: &JobEngine,
    started: &StartedRun,
    patience: Option<Duration>,
    run: &mut ScheduledRun,
    backend: &mut Option<SessionBackendGuard>,
) -> Ending {
    let job = &started.job;
    let folder = job.directory.as_path();
    if let Some(reason) = unusable_folder(folder) {
        return Ending::Failed(reason);
    }
    let processor = &engine.processor;
    let config = processor.load_config_for(folder);
    let agent = match &job.work {
        Work::Agent { agent, .. } => agent.as_deref().unwrap_or(&config.default_agent),
        // `workflow_run` does those.
        Work::Workflow(_) => return Ending::Failed("the job runs a workflow".to_string()),
    };
    let is_acp = is_acp_agent(processor, &config, agent, folder);
    // Resolving an unknown name would silently give a blank agent.
    if !crate::agent::agent_exists(agent, &config, folder) && !is_acp {
        return Ending::Failed(format!("there is no agent `{agent}`"));
    }
    // A job of the app uses the setting of its project, as any session does.
    let own_backend = match &job.kind {
        JobKind::App { .. } => None,
        JobKind::Config { backend, .. } => {
            // The session would fall back to the host for a kind it does not know.
            let descriptor = match backend_descriptor(&config, backend) {
                Ok(descriptor) => descriptor,
                Err(e) => return Ending::Failed(e.to_string()),
            };
            // Its turn is relayed before the session's backend is looked at.
            if is_acp && descriptor.kind_parsed() != Some(ExecutionBackendKind::Local) {
                return Ending::Failed(format!(
                    "agent `{agent}` is an external ACP agent, which works on this computer and \
                     not in backend `{backend}`"
                ));
            }
            Some((stored_label(backend, &descriptor), descriptor))
        }
    };
    let max_steps = agent_max_steps(processor, &config, agent, folder);
    let Some(manager) = processor.agent_manager.get() else {
        return Ending::Failed("sub-agents are not available".to_string());
    };
    if !wait_for_mcp(engine, &run.id).await {
        return Ending::Lost;
    }
    let (opened, descriptor) = match own_backend {
        Some((label, descriptor)) => {
            let opened = open_session(engine, job, &run.id, label).await;
            (opened, Some(descriptor))
        }
        None => {
            let opened = app_run::open_session(engine, job, &run.id).await;
            (opened, None)
        }
    };
    let OpenedSession {
        id: session,
        reused,
    } = match opened {
        Ok(Some(session)) => session,
        Ok(None) => return Ending::Lost,
        Err(e) => return Ending::Failed(format!("could not create the session: {e:#}")),
    };
    run.session_id = Some(session.clone());

    *backend = descriptor.map(|descriptor| SessionBackendGuard::install(&session, descriptor));
    let not_started = |e| Ending::Failed(format!("could not start the agent: {e:#}"));
    // Held from before the reset until the agent has the session.
    let mut reservation = match manager.reserve_session(&session) {
        Ok(reservation) => reservation,
        Err(e) => return not_started(e),
    };
    let restarts = matches!(
        job.kind,
        JobKind::App {
            reset_session: true,
            ..
        }
    );
    if reused && restarts {
        match app_run::reset_session(engine, &run.id, &session).await {
            Ok(true) => {}
            Ok(false) => return Ending::Lost,
            Err(e) => return Ending::Failed(format!("could not restart the session: {e:#}")),
        }
    }
    let prompt = match &job.kind {
        JobKind::App { stateful: true, .. } => {
            app_run::prompt_with_notes(job, &started.prompt).await
        }
        JobKind::App {
            stateful: false, ..
        }
        | JobKind::Config { .. } => started.prompt.clone(),
    };
    let parent = agent_parent(&run.id);
    let launched = manager
        .spawn_in_session(&mut reservation, &parent, agent, &prompt, None, folder)
        .await;
    let task = match launched {
        Ok(task) => task.id,
        Err(e) => return not_started(e),
    };
    let owned = watch(engine, manager, &run.id, &session, &task).await;
    let entry = manager.get_task(&task).await;
    manager.drain_completed(&parent).await;

    // Only the owner may go on to write the output.
    if !owned {
        return Ending::Lost;
    }
    match until_stored(engine, &run.id, patience, || beat(engine, &run.id, false)).await {
        Ok(true) => {}
        Ok(false) => return Ending::Lost,
        Err(e) => return Ending::Unanswered(e),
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

/// Why no run can work in `folder`, if none can.
pub(super) fn unusable_folder(folder: &Path) -> Option<String> {
    let shown = folder.display();
    if !folder.is_absolute() {
        return Some(format!("folder `{shown}` is not an absolute path"));
    }
    (!folder.is_dir()).then(|| format!("folder `{shown}` does not exist"))
}

/// Polls the work of the handler of run `run_id` until it ends, reporting the
/// run as alive. A lost run's work is dropped, not waited for.
async fn work_handled(engine: &JobEngine, job: &Job, run_id: &str, prepared: Prepared) -> Ending {
    if let Some(reason) = unusable_folder(&job.directory) {
        return Ending::Failed(reason);
    }
    let work = match prepared {
        Ok(work) => work,
        Err(reason) => return Ending::Failed(reason),
    };
    tokio::select! {
        done = work => match done {
            Ok(detail) => Ending::Handled(detail),
            Err(reason) => Ending::Failed(reason),
        },
        // Beside the work, which a slow database must not hold up.
        () = beat_until_lost(engine, run_id) => Ending::Lost,
    }
}

/// Reports the run as alive at every heartbeat; returns once it is lost.
async fn beat_until_lost(engine: &JobEngine, run_id: &str) {
    loop {
        tokio::time::sleep(engine.timing.heartbeat).await;
        match beat(engine, run_id, false).await {
            Ok(true) => {}
            Ok(false) => return,
            Err(e) => {
                tracing::warn!(run = %run_id, error = %e, "scheduled run: heartbeat failed");
            }
        }
    }
}

/// Waits until the MCP servers of the launch config are connected or given up,
/// but no longer than [`EngineTiming::mcp_wait`](super::EngineTiming::mcp_wait),
/// reporting the run as alive. An agent gets its tools when it starts, and a
/// missed job starts together with the process. Returns `false` when the run was
/// lost.
pub(super) async fn wait_for_mcp(engine: &JobEngine, run_id: &str) -> bool {
    let settled = engine.processor.mcp_launch.settled();
    let limit = tokio::time::sleep(engine.timing.mcp_wait);
    tokio::pin!(settled, limit);
    loop {
        tokio::select! {
            biased;
            () = &mut settled => return true,
            () = &mut limit => {
                tracing::warn!(
                    run = %run_id,
                    "scheduled run: starting without the MCP servers that are still connecting"
                );
                return true;
            }
            () = tokio::time::sleep(engine.timing.heartbeat) => {}
        }
        match beat(engine, run_id, false).await {
            Ok(true) => {}
            Ok(false) => return false,
            Err(e) => {
                tracing::warn!(run = %run_id, error = %e, "scheduled run: heartbeat failed");
            }
        }
    }
}

/// Ends the agent of `run` after a panic in [`work`], and waits for it as usual.
async fn recover(engine: &JobEngine, run: &ScheduledRun) -> Ending {
    let parent = agent_parent(&run.id);
    if let (Some(session), Some(manager)) = (
        run.session_id.as_deref(),
        engine.processor.agent_manager.get(),
    ) && let Some(task) = manager.list_agents(&parent).await.pop()
    {
        if manager.suspend_flag_for_session(session).is_some() {
            cancel(manager, &run.id, &task.id).await;
        }
        // The panic may have come from the watch and come again. It is resumed
        // until the agent has ended; it sleeps in every round, so this does not spin.
        let owned = loop {
            let watched = watch(engine, manager, &run.id, session, &task.id);
            if let Ok(owned) = AssertUnwindSafe(watched).catch_unwind().await {
                break owned;
            }
        };
        manager.drain_completed(&parent).await;
        if !owned {
            return Ending::Lost;
        }
    }
    Ending::Failed("the run stopped unexpectedly".to_string())
}

/// The parent id the agent of run `run_id` is registered under. Nothing else
/// uses it, so nobody else takes the finished task away.
fn agent_parent(run_id: &str) -> String {
    format!("{JOB_RUN_PARENT_PREFIX}{run_id}")
}

/// Whether a run in `folder` finds `agent` there, by the rule of [`work`].
pub(super) fn has_agent(processor: &SessionProcessor, agent: &str, folder: &Path) -> bool {
    let config = processor.load_config_for(folder);
    crate::agent::agent_exists(agent, &config, folder)
        || is_acp_agent(processor, &config, agent, folder)
}

/// Whether the turn of `agent`, resolved as the run does it with the `config`
/// of `folder`, goes to an external ACP agent. The dispatch decides that by the
/// config of the process, so this does too.
fn is_acp_agent(processor: &SessionProcessor, config: &Config, agent: &str, folder: &Path) -> bool {
    let registry = &processor.provider_registry;
    resolve_agent_with_customs_and_model(agent, config, folder, registry)
        // The run itself resolves the agent next and reports the error.
        .is_ok_and(|agent| processor.acp_agent_for_active(&agent).is_some())
}

/// Why the agent of `entry` failed.
fn failure_reason(entry: &TaskEntry) -> String {
    entry.error.as_deref().map_or_else(
        || format!("the agent was {}", entry.status),
        ToString::to_string,
    )
}

/// Creates the session of run `run_id` of a config job and stores it on the
/// run; `None` when the run is lost. `backend` is stored with the session, for
/// its sub-agents.
async fn open_session(
    engine: &JobEngine,
    job: &Job,
    run_id: &str,
    backend: String,
) -> anyhow::Result<Option<OpenedSession>> {
    let sessions = Arc::clone(&engine.processor.session_manager);
    let folder = job.directory.clone();
    let (run_id, token) = (run_id.to_string(), engine.token.clone());
    engine
        .processor
        .storage_op(move |s| {
            let session = sessions.create_session_of_kind(folder, SessionKind::ScheduledRun)?;
            s.set_session_backend(&session.id, Some(&backend))?;
            let owned = s.set_scheduled_run_session(&run_id, &token, &session.id)?;
            Ok(owned.then_some(OpenedSession {
                id: session.id,
                reused: false,
            }))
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
        let suspended = status == Some(TaskStatus::Suspended);
        tracing::trace!(run = %run_id, suspended, "scheduled run: heartbeat");
        match beat(engine, run_id, suspended).await {
            Ok(true) => {}
            Ok(false) => {
                owned = false;
                tracing::warn!(run = %run_id, "scheduled run was taken over; cancelling its agent");
                cancel(manager, run_id, task).await;
            }
            Err(e) => {
                tracing::warn!(run = %run_id, error = %e, "scheduled run: heartbeat failed");
            }
        }
    }
    owned
}

/// Asks the agent of run `run_id` to stop.
async fn cancel(manager: &AgentManager, run_id: &str, task: &str) {
    if let Err(e) = manager.cancel_agent(task).await {
        tracing::debug!(run = %run_id, error = %e, "the agent is already stopping");
    }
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
/// up leaves a run open that holds back its job until this engine is silent for
/// long enough, so only a caller with `patience` gets the error, after that time.
pub(super) async fn until_stored<T, F>(
    engine: &JobEngine,
    run_id: &str,
    patience: Option<Duration>,
    write: impl Fn() -> F,
) -> anyhow::Result<T>
where
    F: Future<Output = anyhow::Result<T>>,
{
    let since = Instant::now();
    loop {
        match write().await {
            Ok(answer) => return Ok(answer),
            Err(e) if patience.is_some_and(|limit| since.elapsed() >= limit) => {
                return Err(e.context("the end of the run could not be stored"));
            }
            Err(e) => {
                tracing::warn!(run = %run_id, error = %e, "scheduled run: not stored; retrying");
                tokio::time::sleep(engine.timing.heartbeat).await;
            }
        }
    }
}

/// The answer for a run that is stored without this engine's record of it: one
/// that it has lost, as the new owner left it, or one that was settled.
pub(super) async fn lost(engine: &JobEngine, run: ScheduledRun) -> FinishedRun {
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
    config: &ScheduledConfig,
    job: &Job,
    run_id: &str,
    reply: &str,
) -> Option<String> {
    let dir = config
        .output_dir
        .clone()
        .unwrap_or_else(|| job.directory.join("log").join("scheduled"));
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

/// Deletes the output of a run that was lost while it was being written.
async fn remove_output(run_id: &str, path: &str) {
    if let Err(e) = tokio::fs::remove_file(path).await {
        tracing::warn!(run = %run_id, %path, error = %e, "scheduled run: could not delete the output");
    }
}

/// Deletes the runs of `job` beyond its `keep` newest.
pub(super) async fn prune(engine: &JobEngine, job: &Job, keep: usize) {
    prune_runs(engine, job.source(), &job.id, keep).await;
}

/// [`prune`] for a job that is known by its id only.
pub(super) async fn prune_runs(engine: &JobEngine, source: JobSource, job_id: &str, keep: usize) {
    let id = job_id.to_string();
    let pruned = engine
        .processor
        .storage_op(move |s| s.prune_scheduled_runs(source, &id, keep))
        .await;
    if let Err(e) = pruned {
        tracing::warn!(job = %job_id, error = %e, "scheduled run: could not prune the history");
    }
}

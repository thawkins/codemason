//! Scheduled jobs: starts the jobs of the user config and those created in the
//! app, watches their agents and records how every run ended.
//!
//! The engine's loop looks for due jobs at every tick. When a job is due is
//! stored in the database, where several engines can share it: each due time is
//! claimed there, so one engine starts it, and it survives a restart.
//! A repeating config job without a folder of its own has a timer, and so a run,
//! for each folder an engine was launched in.
//!
//! Engines may work with different configs, since a server keeps the one it was
//! started with. An engine therefore writes a timer only when the job's schedule
//! changes in its own config, and leaves the job alone while the stored schedule
//! is another one. If it wrote whenever the two differ, two engines would reset
//! each other's timer for ever and the job would never run.
//!
//! The job may also be switched off in one config and on in another. So an
//! engine that has it off leaves a due time to the others for a while before it
//! moves the timer on, and never uses up the only time of a one-shot.
//!
//! A job created in the app is stored in the database, with its folder, its due
//! time and its switch, so none of this applies to it: every engine sees the
//! same job, and any of them may start it.
//!
//! A job of the app can also be work that is no agent turn, which a
//! [`JobHandler`] of its process runs (see [`handler`]).
//!
//! A job of either source can run a workflow in place of an agent. Its run then
//! follows a workflow run, which can outlive this process (see the
//! `workflow_run` module). Every tick looks after such runs, whoever started
//! them (see the `settle` module).
//!
//! A run is recorded in the database before its agent starts and is owned by
//! the engine that recorded it. While the agent works the engine reports that
//! it is alive; an engine that stopped doing so loses the run to the next one
//! that starts a job (see `codemason-storage`, `storage/scheduled.rs`).
//!
//! Depends on [`SessionProcessor`] for config, storage and the
//! [`AgentManager`](crate::task::AgentManager) that runs the agents.

pub mod app_job;
mod app_run;
pub mod backend;
pub mod handler;
pub mod job;
mod listing;
pub mod notify;
mod run;
mod settle;
mod view_config;
mod workflow_run;

use std::collections::{HashMap, HashSet};
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::time::{Duration, Instant};

use anyhow::Context as _;
use chrono::{DateTime, Utc};
use codemason_config::{Config, ConfigJob, ExecutionBackendKind, ScheduledConfig};
use codemason_storage::{
    AppJobClaim, ClaimOutcome, DamagedAppJob, Hold, RunOwner, Storage, TimerClaim,
};
use codemason_types::sanitize::redact_secrets;
use codemason_types::schedule::{ParsedSchedule, parse_schedule};
use codemason_types::{AppJob, JobSource, JobWork, RunTrigger, ScheduledRun};
use parking_lot::Mutex;
use tokio::sync::watch;

use crate::session::processor::SessionProcessor;
use crate::workflow;
use crate::workflow::live::LiveRuns;
use handler::{HandlerRun, JobHandler, RESEARCH_AGENT};
use settle::Message;
use view_config::ViewConfig;

pub use app_job::{
    AppJobError, NewAppJob, NewAppWorkflow, add_app_job, add_app_workflow, set_app_job_enabled,
};
pub use job::{ConfigSource, Job, JobKind, Work, service_config};
pub use listing::{
    JobDefinition, JobStart, ListedJob, NameError, WebhookSecret, find_job, run_state,
};
pub use workflow_run::load_job_workflow;

/// A due time passes without a run once an engine that has the job switched off
/// has seen it overdue in this many ticks, and for at least [`PAUSED_GRACE`].
const PAUSED_TICKS: u32 = 3;

/// How long a tick waits for the list of app jobs. When the database is busy
/// for longer, they are left to the next tick.
const APP_JOBS_WAIT: Duration = Duration::from_secs(1);

/// See [`PAUSED_TICKS`].
const PAUSED_GRACE: Duration = Duration::from_secs(60);

/// How often an engine looks after its runs.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct EngineTiming {
    /// How often a run is reported as alive.
    pub heartbeat: Duration,
    /// A run of another engine that was silent for longer is interrupted.
    pub stale: Duration,
    /// How often a run's agent is checked for having ended.
    pub poll: Duration,
    /// How long a run waits at most for the MCP servers of the launch config,
    /// whose tools its agent would otherwise lack. It is reported as alive
    /// meanwhile.
    pub mcp_wait: Duration,
    /// For how long [`JobEngine::read_jobs`] remembers the backend that the
    /// config of a folder sets, and a launch config that could not be loaded.
    pub folder_backend: Duration,
    /// How long a tick waits for what there is to settle. When the database is
    /// busy for longer, that is left to the next tick.
    pub read_wait: Duration,
    /// The heartbeat of the workflows that jobs run.
    pub workflow: workflow::Timing,
}

impl Default for EngineTiming {
    fn default() -> Self {
        Self {
            heartbeat: Duration::from_secs(10),
            stale: Duration::from_secs(60),
            poll: Duration::from_millis(250),
            mcp_wait: Duration::from_secs(30),
            folder_backend: Duration::from_secs(30),
            read_wait: Duration::from_millis(500),
            workflow: workflow::Timing::default(),
        }
    }
}

/// Which config of a folder tells the backend of a job there.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
enum FolderConfig {
    /// What the agent of a job uses, which can depend on how the process was
    /// launched.
    OfProcess,
    /// The folder's own, which a workflow uses.
    Own,
}

/// Why a job was not started.
#[derive(Debug, thiserror::Error)]
pub enum StartError {
    /// The service is off in the config.
    #[error("scheduled jobs are switched off")]
    Disabled,
    /// No enabled config job, or no job of the app, has this id.
    #[error("no enabled job `{0}`")]
    UnknownJob(String),
    /// A run of this job is live: of a config job in the same folder, of a job of
    /// the app in any. The webhook run of an agent does not count.
    #[error("`{0}` is already running")]
    AlreadyRunning(String),
    /// The last run of this job waits for a person to answer an approval.
    #[error("`{0}` waits for an approval: answer it or cancel its run first")]
    WaitsForApproval(String),
    /// Its run waits for a person to fill in a form.
    #[error("`{0}` waits for an answer: answer it or cancel its run first")]
    WaitsForAnswer(String),
    /// What the job needs is not to be had now, for this reason.
    #[error("{0}")]
    Refused(String),
    /// The name does not lead to one job.
    #[error(transparent)]
    Name(#[from] NameError),
    /// The run could not be recorded.
    #[error(transparent)]
    Storage(#[from] anyhow::Error),
}

/// A run that was waited for.
#[derive(Debug, Clone)]
pub struct FinishedRun {
    /// The run's record.
    pub run: ScheduledRun,
    /// The agent's reply, when the run succeeded.
    pub reply: Option<String>,
}

/// Keeps the engine's loop going until [`Self::stop`] is called or it is
/// dropped. Runs that have started go on either way.
#[derive(Debug)]
#[must_use = "dropping the handle stops the loop"]
pub struct EngineHandle {
    stop: watch::Sender<()>,
}

impl EngineHandle {
    /// Asks the loop to stop and returns at once. The loop looks for this
    /// before each start, so at most one job, whose start is being recorded at
    /// this moment, still starts. Runs that have started go on; if the process
    /// ends before they do, the next engine closes them as interrupted.
    pub fn stop(&self) {
        self.stop.send_replace(());
    }
}

/// Names a timer: the job id in lower case, as the storage finds it in any ASCII
/// letter case, and the timer's folder.
type TimerKey = (String, String);

/// A due time that was overdue while the job was switched off.
struct PausedDue {
    due: DateTime<Utc>,
    /// The time of the first tick that saw it.
    since: DateTime<Utc>,
    /// How many ticks saw it.
    ticks: u32,
}

/// Runs the scheduled jobs of one process.
pub struct JobEngine {
    processor: Arc<SessionProcessor>,
    source: ConfigSource,
    launch_dir: PathBuf,
    timing: EngineTiming,
    /// Names this engine as the owner of its runs.
    token: String,
    /// The schedule this engine last read for each timer.
    schedules: Mutex<HashMap<TimerKey, String>>,
    /// The due times this engine saw overdue while the job was switched off.
    paused: Mutex<HashMap<TimerKey, PausedDue>>,
    /// The warnings already logged, so that a tick does not repeat them.
    warned: Mutex<HashSet<String>>,
    /// The approvals this engine has published an event for: workflow run, step
    /// and attempt.
    published: Mutex<HashSet<(String, String, u32)>>,
    /// The backends that [`Self::read_jobs`] looked up in the configs of
    /// folders, and when.
    folder_backends: Mutex<HashMap<(String, FolderConfig), (Instant, String)>>,
    /// The config for [`Self::view_config`].
    view_config: ViewConfig,
    /// The handlers, by the agent name of the jobs they run.
    handlers: Mutex<HashMap<String, Arc<dyn JobHandler>>>,
}

/// What [`JobHandler::prepare`] gave for a run: its work, or why it cannot run.
type Prepared = Result<HandlerRun, String>;

/// A recorded run and what it needs to go on.
struct StartedRun {
    config: ScheduledConfig,
    /// The job; the input values of a workflow have the payload in them.
    job: Job,
    /// What its agent is asked to do; empty for a workflow.
    prompt: String,
    run: ScheduledRun,
}

impl StartedRun {
    /// Prepares a run of the config job `def`, which is still to be recorded.
    /// It works in `folder` if the job has no folder of its own.
    ///
    /// # Errors
    ///
    /// Returns an error if the backend of the folder of a workflow cannot be
    /// looked up.
    async fn of_config_job(
        processor: &SessionProcessor,
        config: &ScheduledConfig,
        def: &ConfigJob,
        folder: &Path,
        trigger: RunTrigger,
        payload: &str,
    ) -> anyhow::Result<Self> {
        let mut job = Job::from_config(def, folder);
        let (prompt, backend) = match &mut job.work {
            Work::Agent { prompt, .. } => (
                job::render_prompt(prompt, payload),
                def.backend_label().to_string(),
            ),
            Work::Workflow(workflow) => {
                workflow_run::fill_payload(workflow, payload);
                let backend = workflow_run::backend_label(processor, &job.directory).await?;
                (String::new(), backend)
            }
        };
        Ok(Self {
            config: config.clone(),
            prompt,
            run: new_run(&job, trigger, backend),
            job,
        })
    }

    /// Prepares a run of a job of the app that a handler does. Such a run has
    /// no session and works on this computer.
    fn of_handled_job(config: ScheduledConfig, job: &AppJob, trigger: RunTrigger) -> Self {
        let backend = ExecutionBackendKind::Local.as_str().to_string();
        Self::of_app_job(config, job, backend, trigger)
    }

    /// Prepares a run of a job of the app, to be recorded with the label
    /// `backend`.
    fn of_app_job(
        config: ScheduledConfig,
        job: &AppJob,
        backend: String,
        trigger: RunTrigger,
    ) -> Self {
        let job = Job::from_app(job);
        Self {
            config,
            prompt: match &job.work {
                Work::Agent { prompt, .. } => prompt.clone(),
                Work::Workflow(_) => String::new(),
            },
            run: new_run(&job, trigger, backend),
            job,
        }
    }
}

impl JobEngine {
    /// Builds the engine of a process that was launched in `launch_dir`.
    #[must_use]
    pub fn new(
        processor: Arc<SessionProcessor>,
        source: ConfigSource,
        launch_dir: PathBuf,
    ) -> Arc<Self> {
        Self::with_timing(processor, source, launch_dir, EngineTiming::default())
    }

    /// [`Self::new`] with other intervals, so that tests need not wait.
    #[doc(hidden)]
    #[must_use]
    pub fn with_timing(
        processor: Arc<SessionProcessor>,
        source: ConfigSource,
        launch_dir: PathBuf,
        timing: EngineTiming,
    ) -> Arc<Self> {
        Arc::new(Self {
            processor,
            source,
            launch_dir,
            timing,
            token: uuid::Uuid::new_v4().to_string(),
            schedules: Mutex::default(),
            paused: Mutex::default(),
            warned: Mutex::default(),
            published: Mutex::default(),
            folder_backends: Mutex::default(),
            view_config: ViewConfig::default(),
            handlers: Mutex::default(),
        })
    }

    /// Lets `handler` run the jobs of the app that have its agent name. Call it
    /// before [`Self::start`].
    pub fn register(&self, handler: Arc<dyn JobHandler>) {
        let agent = handler.agent().to_string();
        self.handlers.lock().insert(agent, handler);
    }

    /// Starts the loop that runs due jobs: it ticks at once and then every
    /// `scheduler_tick_secs` of the config. The returned handle stops it.
    pub fn start(self: &Arc<Self>) -> EngineHandle {
        let (stop, mut stopped) = watch::channel(());
        let engine = Arc::clone(self);
        tokio::spawn(async move {
            // A tick is never aborted, only ended before a start: a run it has
            // just recorded would stay open without an agent.
            while !is_stopped(&stopped) {
                engine.tick_until(Utc::now(), || is_stopped(&stopped)).await;
                let pause = Duration::from_secs(engine.config().scheduler_tick_secs.max(1));
                tokio::select! {
                    _ = stopped.changed() => break,
                    () = tokio::time::sleep(pause) => {}
                }
            }
        });
        EngineHandle { stop }
    }

    /// Ends the runs of engines that are gone, then starts the jobs due at
    /// `now`. While there are no jobs, it only looks after the runs that jobs left
    /// behind (see the `settle` module). What fails is logged and tried again at
    /// the next tick.
    ///
    /// Then waits until the messages of this tick were sent, which the loop does not
    /// do.
    #[doc(hidden)]
    pub async fn tick(self: &Arc<Self>, now: DateTime<Utc>) {
        for message in self.tick_and_send(now, || false).await {
            message.sent().await;
        }
    }

    /// This engine as the owner of its runs at this moment, for a caller that
    /// asks the storage which runs are alive.
    #[must_use]
    pub fn run_owner(&self) -> RunOwner<'_> {
        run_owner(&self.token, self.timing.stale)
    }

    /// Every job of both sources, with its next time and live state: those of
    /// the app by next time, then those of the config in their order. A config
    /// job is shown for the folder this process was launched in.
    ///
    /// A job of the app that cannot be read is left out; see
    /// [`Self::damaged_jobs`]. Only reads, so a view may call it as often as it
    /// likes.
    ///
    /// # Errors
    ///
    /// Returns an error if a query fails.
    pub fn read_jobs(&self, storage: &Storage) -> anyhow::Result<Vec<ListedJob>> {
        let mut jobs = self.read_app_jobs(storage)?;
        jobs.extend(self.read_config_jobs(storage)?);
        Ok(jobs)
    }

    /// [`Self::read_jobs`] for async callers.
    ///
    /// # Errors
    ///
    /// Returns an error if a query fails.
    pub async fn jobs(self: &Arc<Self>) -> anyhow::Result<Vec<ListedJob>> {
        let engine = Arc::clone(self);
        self.processor
            .storage_op(move |s| engine.read_jobs(s))
            .await
    }

    /// The jobs of the app that cannot be read, which never run.
    ///
    /// # Errors
    ///
    /// Returns an error if the query fails.
    pub async fn damaged_jobs(&self) -> anyhow::Result<Vec<DamagedAppJob>> {
        self.processor
            .storage_op(|s| Ok(s.list_readable_app_jobs()?.1))
            .await
    }

    /// The jobs of the config alone, as [`Self::read_jobs`] shows them. The
    /// jobs of the app are not read, so one that cannot be read does no harm.
    ///
    /// # Errors
    ///
    /// Returns an error if a query fails.
    pub async fn config_jobs(self: &Arc<Self>) -> anyhow::Result<Vec<ListedJob>> {
        let engine = Arc::clone(self);
        self.processor
            .storage_op(move |s| engine.read_config_jobs(s))
            .await
    }

    /// The part of [`Self::read_jobs`] that lists the jobs of the app.
    fn read_app_jobs(&self, storage: &Storage) -> anyhow::Result<Vec<ListedJob>> {
        let owner = self.run_owner();
        let mut listed = Vec::new();
        for job in storage.list_readable_app_jobs()?.0 {
            // As in `of_handled_job`: this work is done on this computer.
            let handled = job
                .agent()
                .is_some_and(|agent| agent == RESEARCH_AGENT || self.handler_for(agent).is_some());
            let backend = if handled {
                ExecutionBackendKind::Local.as_str().to_string()
            } else if matches!(job.work, JobWork::Workflow(_)) {
                self.workflow_backend(storage, &job.directory)?
            } else if let Some(setting) = app_run::project_setting(storage, &job)? {
                setting
            } else {
                self.folder_backend(&job.directory, FolderConfig::OfProcess)
            };
            let source = JobSource::App;
            let last_run = storage.last_scheduled_start(source, &job.id)?;
            let hold = storage.holding_run(source, &job.id, &job.directory, owner)?;
            listed.push(ListedJob {
                directory: job.directory.clone(),
                next_due: job.parsed_schedule().ok().map(|_| job.next_due),
                last_run: last_run.max(job.last_fired),
                switched_on: job.enabled,
                running: hold.is_some(),
                waiting: matches!(hold, Some(Hold::Waiting | Hold::WaitingForAnswer)),
                waits_for_answer: hold == Some(Hold::WaitingForAnswer),
                repeated: false,
                backend,
                webhook_secret: None,
                definition: JobDefinition::App(job),
            });
        }
        Ok(listed)
    }

    /// The label that a run of a workflow in `folder` would be recorded with
    /// now, as `workflow_run::backend_label` finds it.
    fn workflow_backend(&self, storage: &Storage, folder: &str) -> anyhow::Result<String> {
        let setting = storage.new_session_backend(folder)?;
        Ok(setting.unwrap_or_else(|| self.folder_backend(folder, FolderConfig::Own)))
    }

    /// The label of the backend that `config` of `folder` sets, as looked up
    /// in the last [`EngineTiming::folder_backend`]. A view may ask every
    /// second, and a config that cannot be read is read, and logged, each time.
    fn folder_backend(&self, folder: &str, config: FolderConfig) -> String {
        let key = (folder.to_string(), config);
        {
            let mut known = self.folder_backends.lock();
            known.retain(|_, (read_at, _)| read_at.elapsed() < self.timing.folder_backend);
            if let Some((_, backend)) = known.get(&key) {
                return backend.clone();
            }
        }
        // Not locked meanwhile: this reads files.
        let directory = Path::new(folder);
        let backend = match config {
            FolderConfig::Own => workflow_run::own_backend(directory),
            FolderConfig::OfProcess if SessionProcessor::has_launch_config(directory) => {
                app_run::general_backend(&self.read_launch_config())
            }
            FolderConfig::OfProcess => {
                app_run::general_backend(&self.processor.load_config_for(directory))
            }
        };
        let entry = (Instant::now(), backend.clone());
        self.folder_backends.lock().insert(key, entry);
        backend
    }

    /// The part of [`Self::read_jobs`] that lists the jobs of the config.
    fn read_config_jobs(&self, storage: &Storage) -> anyhow::Result<Vec<ListedJob>> {
        let now = Utc::now();
        let config = self.view_config();
        let service_on = config.is_enabled();
        let owner = self.run_owner();
        let mut ids = HashSet::new();
        let mut listed = Vec::new();
        for def in config.jobs {
            let job = Job::from_config(&def, &self.launch_dir);
            let directory = job.directory.display().to_string();
            let repeated = !ids.insert(def.id.to_ascii_lowercase());
            let timer_folder = def
                .trigger
                .schedule()
                .filter(|_| !repeated)
                .and_then(|text| parse_schedule(text, now).ok())
                .map(|parsed| job::timer_folder(&parsed.schedule, &job));
            let timer = match timer_folder {
                Some(folder) => storage.scheduled_timer(&job.id, &folder)?,
                None => None,
            };
            let next_due = timer
                .filter(|timer| {
                    !timer.done
                        && def.trigger.schedule() == Some(timer.schedule.as_str())
                        && def.conflict().is_none()
                })
                .map(|timer| timer.next_due);
            let last_run = if repeated {
                None
            } else {
                storage.last_scheduled_start(job.source(), &job.id)?
            };
            let hold = if repeated {
                None
            } else {
                storage.holding_run(job.source(), &job.id, &directory, owner)?
            };
            let backend = if def.workflow.is_some() {
                self.workflow_backend(storage, &directory)?
            } else {
                def.backend_label().to_string()
            };
            listed.push(ListedJob {
                directory,
                next_due,
                last_run,
                switched_on: service_on && def.enabled,
                running: hold.is_some(),
                waiting: matches!(hold, Some(Hold::Waiting | Hold::WaitingForAnswer)),
                waits_for_answer: hold == Some(Hold::WaitingForAnswer),
                repeated,
                backend,
                webhook_secret: WebhookSecret::of(&def),
                definition: JobDefinition::Config(def),
            });
        }
        Ok(listed)
    }

    /// The job that `name` means, as [`find_job`] finds it, without the queries
    /// that a list needs.
    ///
    /// # Errors
    ///
    /// [`StartError::Name`] when `name` does not lead to one job, and
    /// [`StartError::Storage`] if the query fails.
    pub fn find_definition(
        &self,
        storage: &Storage,
        name: &str,
    ) -> Result<JobDefinition, StartError> {
        find_definition_in(storage, self.config(), name)
    }

    /// The config the engine works with now.
    #[must_use]
    pub fn config(&self) -> ScheduledConfig {
        match &self.source {
            ConfigSource::Live => service_config(&self.processor.load_config_cached()),
            ConfigSource::Fixed(config) => config.clone(),
        }
    }

    /// The file that the jobs of the config come from, as far as they come from
    /// one. It is read as [`Self::read_jobs`] does.
    #[must_use]
    pub fn config_file(&self) -> Option<PathBuf> {
        self.view_config().file
    }

    /// The launch config for a view, which asks every second.
    fn read_launch_config(&self) -> Arc<Config> {
        self.view_config
            .read(&self.processor, self.timing.folder_backend)
    }

    /// [`Self::config`] for a view: a config that has not changed is not read
    /// again, and one that cannot be read is not logged every second.
    fn view_config(&self) -> ScheduledConfig {
        match &self.source {
            ConfigSource::Live => service_config(&self.read_launch_config()),
            ConfigSource::Fixed(config) => config.clone(),
        }
    }

    /// The enabled job `id` as the config declares it.
    #[must_use]
    pub fn definition(&self, id: &str) -> Option<ConfigJob> {
        enabled_definition(&self.config(), id).cloned()
    }

    /// Starts job `id` by hand and returns its run, which goes on in the
    /// background. A job without a folder of its own runs in `folder`.
    ///
    /// # Errors
    ///
    /// See [`StartError`].
    pub async fn run_manual(
        self: &Arc<Self>,
        id: &str,
        folder: &Path,
    ) -> Result<ScheduledRun, StartError> {
        let started = self.start_run(id, folder, RunTrigger::Manual, "").await?;
        Ok(self.run_in_background(started, None))
    }

    /// Starts job `id` for a webhook request, whose body `payload` is put into
    /// the prompt, or into the inputs of its workflow. An agent starts even while
    /// another run of the job is live, so no payload is lost. A workflow does
    /// not; that start is recorded as skipped.
    ///
    /// # Errors
    ///
    /// See [`StartError`]; [`StartError::AlreadyRunning`] and
    /// [`StartError::WaitsForApproval`] only for a workflow.
    pub async fn run_webhook(
        self: &Arc<Self>,
        id: &str,
        folder: &Path,
        payload: &str,
    ) -> Result<ScheduledRun, StartError> {
        let started = self
            .start_run(id, folder, RunTrigger::Webhook, payload)
            .await?;
        Ok(self.run_in_background(started, None))
    }

    /// Starts the job of either source that `name` means, as [`find_job`] finds
    /// it, by hand, and returns its run, which goes on in the background. An app
    /// job runs in its own folder, also when it is paused. A config job without
    /// a folder of its own runs in `folder`.
    ///
    /// # Errors
    ///
    /// [`StartError::Name`] when `name` does not lead to one job,
    /// [`StartError::Refused`] for a config job that is off, and else as
    /// [`Self::run_app_job`] or [`Self::run_manual`].
    pub async fn run_by_name(
        self: &Arc<Self>,
        name: &str,
        folder: &Path,
    ) -> Result<ScheduledRun, StartError> {
        let (started, handled) = self.start_by_name(name, folder).await?;
        Ok(self.run_in_background(started, handled))
    }

    /// Starts a job as [`Self::run_by_name`] and waits for its end. The work of
    /// a handler and a workflow succeed without a reply.
    ///
    /// A workflow is waited for only until it waits for an approval itself: the
    /// run then has no outcome, and its [`ScheduledRun::standing`] says so.
    ///
    /// # Errors
    ///
    /// As [`Self::run_by_name`]. A run that fails is not an error: its record
    /// tells. When the database stays broken after the work has ended, this
    /// gives up with [`StartError::Storage`]; the run then counts as
    /// interrupted. Two writes end a run, and each is tried again for
    /// [`EngineTiming::stale`], so the wait can be about twice as long.
    pub async fn run_by_name_to_end(
        self: &Arc<Self>,
        name: &str,
        folder: &Path,
    ) -> Result<FinishedRun, StartError> {
        let (started, handled) = self.start_by_name(name, folder).await?;
        self.wait_for(started, handled).await
    }

    /// Records a run of the job that `name` means, for [`Self::run_by_name`].
    async fn start_by_name(
        self: &Arc<Self>,
        name: &str,
        folder: &Path,
    ) -> Result<(StartedRun, Option<Prepared>), StartError> {
        let (engine, wanted) = (Arc::clone(self), name.to_string());
        let found = self
            .processor
            .storage_op(move |s| Ok(engine.find_definition(s, &wanted)))
            .await??;
        match found {
            JobDefinition::App(job) => {
                self.start_app_run(&job.id).await.map_err(|e| match e {
                    // Deleted since it was found.
                    StartError::UnknownJob(id) => NameError::Unknown(id).into(),
                    e => e,
                })
            }
            JobDefinition::Config(def) => {
                let started = self
                    .start_run(&def.id, folder, RunTrigger::Manual, "")
                    .await;
                let started = started.map_err(|e| match e {
                    // It is there, so it is switched off.
                    StartError::Disabled | StartError::UnknownJob(_) => {
                        StartError::Refused(format!("`{}` is off in the config", def.id))
                    }
                    e => e,
                })?;
                Ok((started, None))
            }
        }
    }

    /// Lets a recorded run go on, as [`Self::run_in_background`], and waits for
    /// its end.
    async fn wait_for(
        self: &Arc<Self>,
        started: StartedRun,
        handled: Option<Prepared>,
    ) -> Result<FinishedRun, StartError> {
        // A task of its own: a caller that stops waiting must not take the
        // watch, and with it the backend setting, away from a busy agent.
        let patience = Some(self.timing.stale);
        let finished = tokio::spawn(execute(Arc::clone(self), started, handled, patience))
            .await
            .context("the run was dropped")??;
        Ok(finished)
    }

    /// Starts job `id` of the app by hand, also when it is paused, and returns
    /// its run, which goes on in the background. Its schedule stays as it is.
    ///
    /// # Errors
    ///
    /// See [`StartError`]; never [`StartError::Disabled`]. A job whose folder
    /// does not have its agent is refused; no run is recorded.
    pub async fn run_app_job(self: &Arc<Self>, id: &str) -> Result<ScheduledRun, StartError> {
        let (started, handled) = self.start_app_run(id).await?;
        Ok(self.run_in_background(started, handled))
    }

    /// Records a run of the app job `id`, unless it may not start now, and
    /// returns it with the work of its handler, if it has one.
    async fn start_app_run(&self, id: &str) -> Result<(StartedRun, Option<Prepared>), StartError> {
        let job_id = id.to_string();
        let job = self
            .processor
            .storage_op(move |s| s.app_job(&job_id))
            .await?
            .ok_or_else(|| StartError::UnknownJob(id.to_string()))?;
        let Some(agent) = job.agent().map(str::to_string) else {
            let started = self.app_workflow(self.config(), &job, RunTrigger::Manual);
            return Ok((self.record_start(started.await?).await?, None));
        };
        let handler = self.handler_for(&agent);
        if handler.is_none() && agent == RESEARCH_AGENT {
            return Err(StartError::Refused(format!(
                "`{id}` is a research update, which this process cannot run"
            )));
        }
        let Some(handler) = handler else {
            let (processor, wanted) = (Arc::clone(&self.processor), agent.clone());
            let folder = PathBuf::from(&job.directory);
            let known =
                tokio::task::spawn_blocking(move || run::has_agent(&processor, &wanted, &folder))
                    .await
                    .context("could not look for the agent")?;
            if !known {
                return Err(StartError::Refused(format!(
                    "No agent named `{agent}` is available in this project."
                )));
            }
            let backend = app_run::backend_label(&self.processor, &job).await?;
            let started = StartedRun::of_app_job(self.config(), &job, backend, RunTrigger::Manual);
            return Ok((self.record_start(started).await?, None));
        };
        let started = StartedRun::of_handled_job(self.config(), &job, RunTrigger::Manual);
        // Before the record, so that a refusal leaves none. A refused record
        // drops the work, which releases what it holds.
        let work = handler
            .prepare(&started.job)
            .map_err(|reason| StartError::Refused(redact_secrets(&reason)))?;
        Ok((self.record_start(started).await?, Some(Ok(work))))
    }

    /// The `limit` newest runs of the config job `id`, in any ASCII letter
    /// case, newest first. Each says how its workflow run stands now, if it has one.
    ///
    /// # Errors
    ///
    /// Returns an error if the query fails.
    pub async fn list_runs(&self, id: &str, limit: usize) -> anyhow::Result<Vec<ScheduledRun>> {
        let (id, token, stale) = (id.to_string(), self.token.clone(), self.timing.stale);
        self.processor
            .storage_op(move |s| {
                let owner = run_owner(&token, stale);
                let runs = s.list_config_runs_any_case(&id, limit)?.into_iter();
                runs.map(|run| with_standing(s, run, owner)).collect()
            })
            .await
    }

    /// The `limit` newest runs, newest first: of the job that `name` means, as
    /// [`find_job`] finds it, or without a `name` of all jobs. A name that leads
    /// to no job gives the runs stored under that id, so the history of a
    /// deleted job stays readable: those of the source its prefix picks, or of
    /// both. The runs of config jobs are then found in any ASCII letter case.
    ///
    /// Each run says how its workflow run stands now, if it has one. Only reads,
    /// as [`Self::read_jobs`].
    ///
    /// # Errors
    ///
    /// Returns [`NameError::Shared`] as [`StartError::Name`], or
    /// [`StartError::Storage`] if a query fails.
    pub fn read_runs(
        &self,
        storage: &Storage,
        name: Option<&str>,
        limit: usize,
    ) -> Result<Vec<ScheduledRun>, StartError> {
        let owner = self.run_owner();
        let runs = self.stored_runs(storage, name, limit)?.into_iter();
        let runs = runs.map(|run| with_standing(storage, run, owner));
        Ok(runs.collect::<anyhow::Result<_>>()?)
    }

    /// [`Self::read_runs`] as they are stored.
    fn stored_runs(
        &self,
        storage: &Storage,
        name: Option<&str>,
        limit: usize,
    ) -> Result<Vec<ScheduledRun>, StartError> {
        let Some(name) = name else {
            return Ok(storage.list_recent_runs(None, limit)?);
        };
        match find_definition_in(storage, self.view_config(), name) {
            Ok(job) => {
                let runs = match job.source() {
                    JobSource::App => storage.list_scheduled_runs(JobSource::App, job.id(), limit),
                    // Also those from before the id changed its letter case.
                    JobSource::Config => storage.list_config_runs_any_case(job.id(), limit),
                };
                return Ok(runs?);
            }
            Err(StartError::Name(NameError::Unknown(_))) => {}
            Err(e) => return Err(e),
        }
        // No job has the name now: its history is found by the id, which
        // ignores case for a config job, as it did while the job was there.
        let (source, id) = match listing::split_name(name) {
            Some((source, id)) => (Some(source), id),
            None => (None, name),
        };
        let of_app = || storage.list_scheduled_runs(JobSource::App, id, limit);
        let of_config = || storage.list_config_runs_any_case(id, limit);
        let runs = match source {
            Some(JobSource::App) => of_app()?,
            Some(JobSource::Config) => of_config()?,
            None => {
                let mut runs = of_app()?;
                runs.extend(of_config()?);
                runs.sort_by_key(|run| std::cmp::Reverse(run.started_at));
                runs.truncate(limit);
                runs
            }
        };
        Ok(runs)
    }

    /// [`Self::read_runs`] for async callers.
    ///
    /// # Errors
    ///
    /// See [`Self::read_runs`].
    pub async fn runs(
        self: &Arc<Self>,
        name: Option<&str>,
        limit: usize,
    ) -> Result<Vec<ScheduledRun>, StartError> {
        let (engine, name) = (Arc::clone(self), name.map(str::to_string));
        self.processor
            .storage_op(move |s| Ok(engine.read_runs(s, name.as_deref(), limit)))
            .await?
    }

    /// One run by its id, with how its workflow run stands now, if it has one.
    ///
    /// # Errors
    ///
    /// Returns an error if the query fails.
    pub async fn get_run(&self, run_id: &str) -> anyhow::Result<Option<ScheduledRun>> {
        let id = run_id.to_string();
        let (token, stale) = (self.token.clone(), self.timing.stale);
        self.processor
            .storage_op(move |s| {
                let run = s.get_scheduled_run(&id)?;
                run.map(|run| with_standing(s, run, run_owner(&token, stale)))
                    .transpose()
            })
            .await
    }

    /// Records a run of the config job `id`, unless it may not start now.
    async fn start_run(
        &self,
        id: &str,
        folder: &Path,
        trigger: RunTrigger,
        payload: &str,
    ) -> Result<StartedRun, StartError> {
        let config = self.config();
        if !config.is_enabled() {
            return Err(StartError::Disabled);
        }
        let def = enabled_definition(&config, id)
            .ok_or_else(|| StartError::UnknownJob(id.to_string()))?;
        if let Some(conflict) = def.conflict() {
            return Err(StartError::Refused(never_runs(&def.id, &conflict)));
        }
        let processor = &self.processor;
        let started =
            StartedRun::of_config_job(processor, &config, def, folder, trigger, payload).await?;
        self.record_start(started).await
    }

    /// Prepares a run of `job` of the app, which runs a workflow.
    async fn app_workflow(
        &self,
        config: ScheduledConfig,
        job: &AppJob,
        trigger: RunTrigger,
    ) -> anyhow::Result<StartedRun> {
        let folder = Path::new(&job.directory);
        let backend = workflow_run::backend_label(&self.processor, folder).await?;
        Ok(StartedRun::of_app_job(config, job, backend, trigger))
    }

    /// Records the run `started`, unless another one holds it back.
    async fn record_start(&self, started: StartedRun) -> Result<StartedRun, StartError> {
        let run = started.run.clone();
        let (recorded, hold) = self
            .record(move |s, owner| {
                if s.start_scheduled_run(&run, owner)? {
                    return Ok((true, None));
                }
                let hold = s.holding_run(run.source, &run.job_id, &run.directory, owner)?;
                Ok((false, hold))
            })
            .await?;
        if recorded {
            return Ok(started);
        }
        if started.run.trigger == RunTrigger::Webhook {
            // It was recorded as skipped, and no run may end for days.
            run::prune(self, &started.job, started.config.run_history_cap).await;
        }
        Err(match hold {
            Some(Hold::Waiting) => StartError::WaitsForApproval(started.job.id),
            Some(Hold::WaitingForAnswer) => StartError::WaitsForAnswer(started.job.id),
            // `None`: it ended a moment ago.
            Some(Hold::Running | Hold::Suspended) | None => {
                StartError::AlreadyRunning(started.job.id)
            }
        })
    }

    /// Records a run with `write`, after ending the runs whose owner is gone.
    /// If such an owner only slept, it finds its run closed and stops.
    async fn record<T: Send + 'static>(
        &self,
        write: impl FnOnce(&Storage, RunOwner<'_>) -> anyhow::Result<T> + Send + 'static,
    ) -> anyhow::Result<T> {
        let (token, stale) = (self.token.clone(), self.timing.stale);
        let live = self.live_runs();
        self.processor
            .storage_op(move |s| {
                let owner = run_owner(&token, stale);
                // As when settling: a run that goes on here holds back the start.
                live.keep_alive(s, owner.now_ms)?;
                s.interrupt_stale_scheduled_runs(owner)?;
                write(s, owner)
            })
            .await
    }

    /// The workflow runs that this process is advancing, whether the engine started
    /// them or a person approved or resumed them here.
    fn live_runs(&self) -> LiveRuns {
        let manager = self.processor.agent_manager.get();
        manager.map_or_else(LiveRuns::default, |it| it.live_workflow_runs.clone())
    }

    /// A tick of the loop: [`Self::tick`], which starts no further job once
    /// `stopped` is true and does not wait for the messages.
    #[doc(hidden)]
    pub async fn tick_until(
        self: &Arc<Self>,
        now: DateTime<Utc>,
        stopped: impl Fn() -> bool + Send + Sync,
    ) {
        for message in self.tick_and_send(now, stopped).await {
            message.detach();
        }
    }

    /// [`Self::tick_until`], which returns the messages that are being sent.
    async fn tick_and_send(
        self: &Arc<Self>,
        now: DateTime<Utc>,
        stopped: impl Fn() -> bool + Send + Sync,
    ) -> Vec<Message> {
        // Also without jobs: the last one can be gone while its run waits.
        let messages = self.settle(now).await;
        self.start_due_jobs(now, stopped).await;
        messages
    }

    /// The part of [`Self::tick_until`] that starts the jobs due at `now`.
    async fn start_due_jobs(
        self: &Arc<Self>,
        now: DateTime<Utc>,
        stopped: impl Fn() -> bool + Send + Sync,
    ) {
        let config = self.config();
        let app_jobs = self.app_jobs().await;
        // The loop also runs in an app whose user has no jobs, where it only
        // waits for the first one.
        if config.jobs.is_empty() && app_jobs.is_empty() {
            return;
        }
        let (token, stale) = (self.token.clone(), self.timing.stale);
        let closed = self
            .processor
            .storage_op(move |s| s.interrupt_stale_scheduled_runs(run_owner(&token, stale)))
            .await;
        if let Err(e) = closed {
            tracing::warn!(error = %e, "scheduled jobs: could not close interrupted runs");
        }
        let mut ids = HashSet::new();
        for def in &config.jobs {
            if stopped() {
                return;
            }
            // As in `ScheduledConfig::get`, the first job of an id counts,
            // also when it has no schedule or is switched off.
            if !ids.insert(def.id.to_ascii_lowercase()) {
                self.warn_once(format!(
                    "scheduled job `{}` is ignored: an earlier job has the same id",
                    def.id
                ));
                continue;
            }
            if let Some(conflict) = def.conflict() {
                self.warn_once(never_runs(&def.id, &conflict));
            }
            let Some(text) = def.trigger.schedule() else {
                continue;
            };
            let parsed = match parse_schedule(text, now) {
                Ok(parsed) => parsed,
                Err(e) => {
                    self.warn_once(format!(
                        "scheduled job `{}` never runs: its schedule `{text}` is not valid: {e}",
                        def.id
                    ));
                    continue;
                }
            };
            let ticked = self.tick_job(&config, def, text, &parsed, now, &stopped);
            if let Err(e) = ticked.await {
                tracing::warn!(job = %def.id, error = %e, "scheduled job: retrying at the next tick");
            }
        }
        for job in app_jobs.iter().filter(|job| job.next_due <= now) {
            if stopped() {
                return;
            }
            if let Err(e) = self.tick_app_job(&config, job, now, &stopped).await {
                tracing::warn!(job = %job.id, error = %e, "scheduled job: retrying at the next tick");
            }
        }
    }

    /// Every job of the app that can be read, any other being logged once; none,
    /// logged, when the database does not answer.
    async fn app_jobs(&self) -> Vec<AppJob> {
        let listing = self.processor.storage_op(Storage::list_readable_app_jobs);
        let listed = tokio::time::timeout(APP_JOBS_WAIT, listing).await;
        let (jobs, damaged) = listed
            .unwrap_or_else(|_| Err(anyhow::anyhow!("the database is busy")))
            .unwrap_or_else(|e| {
                tracing::warn!(error = %e, "scheduled jobs: could not read those of the app");
                (Vec::new(), Vec::new())
            });
        for job in damaged {
            self.warn_once(damaged_job_warning(&job));
        }
        jobs
    }

    /// Starts the app job `job`, which is due at `now`, unless `stopped` is true
    /// by then. If it is paused, moves it on.
    async fn tick_app_job(
        self: &Arc<Self>,
        config: &ScheduledConfig,
        job: &AppJob,
        now: DateTime<Utc>,
        stopped: impl Fn() -> bool + Send + Sync,
    ) -> anyhow::Result<()> {
        let schedule = match job.parsed_schedule() {
            Ok(schedule) => schedule,
            Err(e) => {
                self.warn_once(format!(
                    "scheduled job `{}` never runs: its schedule `{}` is not valid: {e}",
                    job.id, job.schedule
                ));
                return Ok(());
            }
        };
        let due = job.next_due;
        let next_due = schedule.advance_next_due(due, now);
        if !job.enabled {
            // A one-shot has no other time. It stays as it is, and cannot be
            // resumed (see `set_app_job_enabled`).
            if let Some(next_due) = next_due {
                let id = job.id.clone();
                self.processor
                    .storage_op(move |s| s.pass_app_job(&id, due, next_due))
                    .await?;
            }
            return Ok(());
        }
        let handler = job.agent().and_then(|agent| self.handler_for(agent));
        // Left to an engine that can run it.
        if handler.is_none() && job.agent() == Some(RESEARCH_AGENT) {
            return Ok(());
        }
        let trigger = RunTrigger::Schedule;
        let mut started = match (&handler, &job.work) {
            (Some(_), _) => StartedRun::of_handled_job(config.clone(), job, trigger),
            (None, JobWork::Workflow(_)) => self.app_workflow(config.clone(), job, trigger).await?,
            (None, JobWork::Agent { .. }) => {
                let backend = app_run::backend_label(&self.processor, job).await?;
                StartedRun::of_app_job(config.clone(), job, backend, trigger)
            }
        };
        if stopped() {
            return Ok(());
        }
        // As in `tick_job`: the claim recognises a skipped run by it.
        started.run.started_at = now;
        // Before the claim, so that the work is there once the run is. A
        // failure ends the run that the claim records.
        let prepared = handler.map(|handler| handler.prepare(&started.job));
        let run = started.run.clone();
        let claimed = self
            .record(move |s, owner| {
                let claim = AppJobClaim {
                    run: &run,
                    expected_due: due,
                    next_due,
                };
                s.claim_app_job(&claim, owner)
            })
            .await?;
        match claimed {
            ClaimOutcome::Started => {
                self.run_in_background(started, prepared);
            }
            // No run ends that would do it, while the live one goes on.
            ClaimOutcome::Skipped => {
                run::prune(self, &started.job, config.run_history_cap).await;
            }
            ClaimOutcome::NotClaimed => {}
        }
        Ok(())
    }

    /// Starts the job `def` if it is due at `now`, unless `stopped` is true by
    /// then. Its schedule `text` was parsed at `now` as `parsed`.
    async fn tick_job(
        self: &Arc<Self>,
        config: &ScheduledConfig,
        def: &ConfigJob,
        text: &str,
        parsed: &ParsedSchedule,
        now: DateTime<Utc>,
        stopped: impl Fn() -> bool + Send + Sync,
    ) -> anyhow::Result<()> {
        let job = Job::from_config(def, &self.launch_dir);
        let folder = job::timer_folder(&parsed.schedule, &job);
        let key = (job.id.to_ascii_lowercase(), folder.clone());
        let known = self.schedules.lock().get(&key).is_some_and(|t| t == text);
        if !known {
            let (id, folder, schedule) = (job.id.clone(), folder.clone(), text.to_string());
            let first_due = parsed.next_due;
            self.processor
                .storage_op(move |s| s.set_scheduled_timer(&id, &folder, &schedule, first_due))
                .await?;
            self.schedules.lock().insert(key.clone(), text.to_string());
        }
        let (id, timer_folder) = (job.id.clone(), folder.clone());
        let timer = self
            .processor
            .storage_op(move |s| s.scheduled_timer(&id, &timer_folder))
            .await?;
        let Some(timer) = timer else {
            return Ok(());
        };
        if timer.schedule != text {
            self.warn_once(format!(
                "scheduled job `{}` is left to another process: its schedule is `{text}` here \
                 but `{}` there; restart the one with the old config",
                def.id, timer.schedule
            ));
            return Ok(());
        }
        if timer.done || timer.next_due > now {
            self.paused.lock().remove(&key);
            return Ok(());
        }
        let due = timer.next_due;
        let next_due = parsed.schedule.advance_next_due(due, now);
        // A job that cannot run is passed over as a switched-off one is, so that
        // it does not start for an old time once its config is put right.
        let switched_on = config.is_enabled() && def.enabled && def.conflict().is_none();
        let pass = if switched_on {
            // Switching a job on must not start it for a time it was off.
            let paused = self.paused.lock();
            paused.get(&key).is_some_and(|seen| seen.due == due)
        } else {
            // Another engine may have the job on. A one-shot has no other time,
            // and may be waiting there for a live run to end.
            self.paused_long_enough(&key, due, now) && !parsed.schedule.is_one_shot()
        };
        if pass {
            self.processor
                .storage_op(move |s| s.pass_scheduled_timer(&timer.id, &folder, due, next_due))
                .await?;
            self.paused.lock().remove(&key);
            return Ok(());
        }
        if !switched_on || stopped() {
            return Ok(());
        }
        let (processor, launch_dir) = (&self.processor, &self.launch_dir);
        let trigger = RunTrigger::Schedule;
        let started = StartedRun::of_config_job(processor, config, def, launch_dir, trigger, "");
        let mut started = started.await?;
        // Again, because that may have read files.
        if stopped() {
            return Ok(());
        }
        // Not before the due time, by which the claim recognises the skipped
        // run of a one-shot.
        started.run.started_at = now;
        let run = started.run.clone();
        let claimed = self
            .record(move |s, owner| {
                let claim = TimerClaim {
                    run: &run,
                    timer_directory: &folder,
                    schedule: &timer.schedule,
                    expected_due: due,
                    next_due,
                };
                s.claim_scheduled_timer(&claim, owner)
            })
            .await?;
        match claimed {
            ClaimOutcome::Started => {
                self.run_in_background(started, None);
            }
            // The skipped run is in the history, which no ending run prunes
            // while the live one goes on.
            ClaimOutcome::Skipped => {
                run::prune(self, &started.job, config.run_history_cap).await;
            }
            // Another engine has the job.
            ClaimOutcome::NotClaimed => {}
        }
        Ok(())
    }

    /// Notes that the timer `key` is overdue since `due` at a tick at `now`,
    /// while the job is switched off. Returns whether an engine that has it
    /// switched on has had time to start it.
    fn paused_long_enough(&self, key: &TimerKey, due: DateTime<Utc>, now: DateTime<Utc>) -> bool {
        let mut paused = self.paused.lock();
        // Counted from the first tick, not from the due time: after the computer
        // slept, that is old before any engine could start the job.
        let first = PausedDue {
            due,
            since: now,
            ticks: 0,
        };
        let seen = match paused.remove(key) {
            Some(seen) if seen.due == due => seen,
            Some(_) | None => first,
        };
        let seen = PausedDue {
            ticks: seen.ticks.saturating_add(1),
            ..seen
        };
        let waited = (now - seen.since).to_std().unwrap_or_default();
        let enough = seen.ticks >= PAUSED_TICKS && waited >= PAUSED_GRACE;
        paused.insert(key.clone(), seen);
        enough
    }

    /// Logs `message` as a warning, unless this engine has done so before.
    fn warn_once(&self, message: String) {
        let mut warned = self.warned.lock();
        if !warned.contains(&message) {
            tracing::warn!("{message}");
            warned.insert(message);
        }
    }

    /// The handler of the jobs of the app with agent name `agent`.
    fn handler_for(&self, agent: &str) -> Option<Arc<dyn JobHandler>> {
        self.handlers.lock().get(agent).cloned()
    }

    /// Lets a recorded run go on in a task of its own and returns its record.
    /// `handled` is the work of a run that a handler does.
    fn run_in_background(
        self: &Arc<Self>,
        started: StartedRun,
        handled: Option<Prepared>,
    ) -> ScheduledRun {
        let run = started.run.clone();
        // Without a limit it goes on until the outcome is stored.
        tokio::spawn(execute(Arc::clone(self), started, handled, None));
        run
    }
}

/// Does the work of a recorded run: its workflow, or else its agent or the work
/// `handled` of its handler. See [`run::execute`] and [`workflow_run::execute`].
async fn execute(
    engine: Arc<JobEngine>,
    started: StartedRun,
    handled: Option<Prepared>,
    patience: Option<Duration>,
) -> anyhow::Result<FinishedRun> {
    match &started.job.work {
        Work::Workflow(_) => workflow_run::execute(engine, started, patience).await,
        Work::Agent { .. } => run::execute(engine, started, handled, patience).await,
    }
}

/// Why the config job `id`, with this [`ConfigJob::conflict`], is not started.
fn never_runs(id: &str, conflict: &str) -> String {
    format!("scheduled job `{id}` never runs: it {conflict}")
}

/// What to tell about a job of the app that cannot be read.
#[must_use]
pub fn damaged_job_warning(job: &DamagedAppJob) -> String {
    let DamagedAppJob { id, reason } = job;
    format!(
        "scheduled job `{id}` cannot be read and never runs ({reason}): \
         delete it with `/scheduled remove app:{id}`"
    )
}

/// `run` with how its workflow run stands, as seen by `owner`.
fn with_standing(
    storage: &Storage,
    mut run: ScheduledRun,
    owner: RunOwner<'_>,
) -> anyhow::Result<ScheduledRun> {
    if let Some(workflow_run) = &run.workflow_run_id {
        run.standing = storage.run_standing(workflow_run, owner)?;
    }
    Ok(run)
}

/// The record of a run of `job` that starts now and works in `backend`.
fn new_run(job: &Job, trigger: RunTrigger, backend: String) -> ScheduledRun {
    let run = ScheduledRun::start(
        uuid::Uuid::new_v4().to_string(),
        job.source(),
        job.id.clone(),
        job.directory.display().to_string(),
        trigger,
        backend,
    );
    ScheduledRun {
        // Before there is a workflow run, only this tells that it holds back
        // every other start.
        workflow: match &job.work {
            Work::Workflow(workflow) => Some(workflow.name.clone()),
            Work::Agent { .. } => None,
        },
        ..run
    }
}

/// The definition of the job that `name` means, as [`find_job`] finds it among
/// the app jobs of `storage` and the jobs of `config`.
///
/// An app job that cannot be read keeps its id: that never means a config job.
fn find_definition_in(
    storage: &Storage,
    config: ScheduledConfig,
    name: &str,
) -> Result<JobDefinition, StartError> {
    let (app_jobs, damaged) = storage.list_readable_app_jobs()?;
    let is_damaged = |id: &str| damaged.iter().any(|job| job.id == id);
    if let Some((JobSource::App, id)) = listing::split_name(name)
        && is_damaged(id)
    {
        return Err(NameError::Unknown(name.to_string()).into());
    }
    let app_jobs = app_jobs.into_iter().map(JobDefinition::App);
    let config_jobs = config.jobs.into_iter().map(JobDefinition::Config);
    let jobs: Vec<_> = app_jobs.chain(config_jobs).collect();
    let found = listing::find_named(&jobs, |job| job, name)?;
    // Not after `config:`, which is no part of the id.
    if found.source() == JobSource::Config && found.has_id(name) && is_damaged(name) {
        return Err(NameError::Shared(name.to_string()).into());
    }
    Ok(found.clone())
}

/// The job `id` of `config`. The first of several jobs with one id counts, so
/// a disabled one is not replaced by a later one.
fn enabled_definition<'a>(config: &'a ScheduledConfig, id: &str) -> Option<&'a ConfigJob> {
    config.get(id).filter(|def| def.enabled)
}

/// Whether the handle on the other side of `stopped` has stopped the loop or is
/// gone.
fn is_stopped(stopped: &watch::Receiver<()>) -> bool {
    stopped.has_changed().unwrap_or(true)
}

/// The engine `token` as the writer of a run at this moment.
fn run_owner(token: &str, stale: Duration) -> RunOwner<'_> {
    let now_ms = Utc::now().timestamp_millis();
    let stale_ms = i64::try_from(stale.as_millis()).unwrap_or(i64::MAX);
    RunOwner {
        token,
        now_ms,
        stale_before_ms: now_ms.saturating_sub(stale_ms),
    }
}

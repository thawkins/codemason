//! Scheduled jobs: starts the jobs of the user config, watches their agents and
//! records how every run ended.
//!
//! A run is recorded in the database before its agent starts and is owned by
//! the engine that recorded it. While the agent works the engine reports that
//! it is alive; an engine that stopped doing so loses the run to the next one
//! that starts a job (see `codemason-storage`, `storage/scheduled.rs`).
//!
//! Depends on [`SessionProcessor`] for config, storage and the
//! [`AgentManager`](crate::task::AgentManager) that runs the agents.

pub mod backend;
pub mod job;
pub mod notify;
mod run;

use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::time::Duration;

use chrono::Utc;
use codemason_config::{AutomationConfig, AutomationDefinition};
use codemason_storage::RunOwner;
use codemason_types::{JobSource, RunTrigger, ScheduledRun};

use crate::session::processor::SessionProcessor;

pub use job::{ConfigSource, Job};

/// How often an engine looks after its runs.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct EngineTiming {
    /// How often a run is reported as alive.
    pub heartbeat: Duration,
    /// A run of another engine that was silent for longer is interrupted.
    pub stale: Duration,
    /// How often a run's agent is checked for having ended.
    pub poll: Duration,
}

impl Default for EngineTiming {
    fn default() -> Self {
        Self {
            heartbeat: Duration::from_secs(10),
            stale: Duration::from_secs(60),
            poll: Duration::from_millis(250),
        }
    }
}

/// Why a job was not started.
#[derive(Debug, thiserror::Error)]
pub enum StartError {
    /// The service is off in the config.
    #[error("scheduled jobs are switched off")]
    Disabled,
    /// No enabled job has this id.
    #[error("no enabled job `{0}`")]
    UnknownJob(String),
    /// A scheduled or manual run of this job is live in the same folder.
    #[error("`{0}` is already running")]
    AlreadyRunning(String),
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

/// Runs the scheduled jobs of one process.
pub struct JobEngine {
    processor: Arc<SessionProcessor>,
    source: ConfigSource,
    #[expect(dead_code, reason = "the tick loop runs due jobs in this folder")]
    launch_dir: PathBuf,
    timing: EngineTiming,
    /// Names this engine as the owner of its runs.
    token: String,
}

/// A recorded run and what it needs to go on.
struct StartedRun {
    config: AutomationConfig,
    job: Job,
    prompt: String,
    run: ScheduledRun,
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
        })
    }

    /// The config the engine works with now.
    #[must_use]
    pub fn config(&self) -> AutomationConfig {
        match &self.source {
            ConfigSource::Live => self.processor.load_config_cached().automation_config(),
            ConfigSource::Fixed(config) => config.clone(),
        }
    }

    /// The enabled job `id` as the config declares it.
    #[must_use]
    pub fn definition(&self, id: &str) -> Option<AutomationDefinition> {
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
        let started = self.start(id, folder, RunTrigger::Manual, "").await?;
        Ok(self.run_in_background(started))
    }

    /// Starts job `id` for a webhook request, whose body `payload` is put into
    /// the prompt. It starts even while another run of the job is live, so no
    /// payload is lost.
    ///
    /// # Errors
    ///
    /// See [`StartError`]; never [`StartError::AlreadyRunning`].
    pub async fn run_webhook(
        self: &Arc<Self>,
        id: &str,
        folder: &Path,
        payload: &str,
    ) -> Result<ScheduledRun, StartError> {
        let started = self.start(id, folder, RunTrigger::Webhook, payload).await?;
        Ok(self.run_in_background(started))
    }

    /// Starts job `id` by hand, as [`Self::run_manual`], and waits for its end.
    ///
    /// # Errors
    ///
    /// See [`StartError`]. A run that fails is not an error: its record tells.
    pub async fn run_to_end(
        self: &Arc<Self>,
        id: &str,
        folder: &Path,
    ) -> Result<FinishedRun, StartError> {
        let started = self.start(id, folder, RunTrigger::Manual, "").await?;
        // A task of its own: a caller that stops waiting must not take the
        // watch, and with it the backend setting, away from a busy agent.
        tokio::spawn(run::execute(Arc::clone(self), started))
            .await
            .map_err(|e| StartError::Storage(anyhow::anyhow!("the run was dropped: {e}")))
    }

    /// The `limit` newest runs of job `id`, newest first.
    ///
    /// # Errors
    ///
    /// Returns an error if the query fails.
    pub async fn list_runs(&self, id: &str, limit: usize) -> anyhow::Result<Vec<ScheduledRun>> {
        let id = id.to_string();
        self.processor
            .storage_op(move |s| s.list_scheduled_runs(JobSource::Config, &id, limit))
            .await
    }

    /// One run by its id.
    ///
    /// # Errors
    ///
    /// Returns an error if the query fails.
    pub async fn get_run(&self, run_id: &str) -> anyhow::Result<Option<ScheduledRun>> {
        let id = run_id.to_string();
        self.processor
            .storage_op(move |s| s.get_scheduled_run(&id))
            .await
    }

    /// Records a run of job `id`, unless it may not start now.
    async fn start(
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
        let job = enabled_definition(&config, id)
            .map(|def| Job::from_config(def, folder))
            .ok_or_else(|| StartError::UnknownJob(id.to_string()))?;
        let run = ScheduledRun::start(
            uuid::Uuid::new_v4().to_string(),
            job.source,
            job.id.clone(),
            job.directory.display().to_string(),
            trigger,
            job.backend.clone(),
        );
        let (record, token, stale) = (run.clone(), self.token.clone(), self.timing.stale);
        let recorded = self
            .processor
            .storage_op(move |s| {
                let owner = run_owner(&token, stale);
                // First end the runs whose owner is gone. If that owner only
                // slept, it finds its run closed and stops.
                s.interrupt_stale_scheduled_runs(owner)?;
                s.start_scheduled_run(&record, owner)
            })
            .await?;
        if !recorded {
            return Err(StartError::AlreadyRunning(job.id));
        }
        Ok(StartedRun {
            prompt: job::render_prompt(&job.prompt, payload),
            config,
            job,
            run,
        })
    }

    /// Lets a recorded run go on in a task of its own and returns its record.
    fn run_in_background(self: &Arc<Self>, started: StartedRun) -> ScheduledRun {
        let run = started.run.clone();
        tokio::spawn(run::execute(Arc::clone(self), started));
        run
    }
}

/// The job `id` of `config`. The first of several jobs with one id counts, so
/// a disabled one is not replaced by a later one.
fn enabled_definition<'a>(
    config: &'a AutomationConfig,
    id: &str,
) -> Option<&'a AutomationDefinition> {
    config.get(id).filter(|def| def.enabled)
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

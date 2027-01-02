//! The scheduled jobs of both sources: what the dialog, `/scheduled` and
//! `/research schedule` do with them.
//!
//! A job is named by its id, or by `app:<id>` or `config:<id>` when both
//! sources have one of that id (see [`codemason_agent::scheduled::find_job`]).
//! A job of the config can be listed and started here, but is changed only in
//! its file. A job of the app belongs to the project it was added in and runs
//! there, whatever project is open. The rules are those of [`codemason_agent::scheduled`],
//! shared with the `scheduled_*` tools; the engine of the process starts the runs.
//! The dialog passes values (a name, a schedule, a prompt) rather than command
//! text, so a prompt carrying quotes or a leading `--` is exactly the prompt it
//! names.
//!
//! Depends on `codemason-agent` (the rules and the engine) and
//! `codemason-types` (the jobs and their runs).

use std::path::Path;
use std::sync::Arc;

use chrono::Utc;
use codemason_agent::scheduled::handler::RESEARCH_AGENT;
use codemason_agent::scheduled::{
    AppJobError, ConfigSource, JobDefinition, JobEngine, ListedJob, NameError, NewAppJob,
    StartError, add_app_job, damaged_job_warning, find_job, set_app_job_enabled,
};
use codemason_agent::session::processor::SessionProcessor;
use codemason_config::ScheduledConfig;
use codemason_types::{AppJob, JobSource, ScheduledRun};

use super::research_job::ResearchUpdates;
use super::{App, LogLevel};
use crate::scheduled_panel::{display_instant, local_zone, session_behaviour};

/// Whether `a` and `b` are the same folder, however each is spelled.
///
/// # Returns
///
/// `true` when both name one folder. A folder that does not exist is compared
/// by its name.
#[must_use]
pub fn same_folder(a: &Path, b: &Path) -> bool {
    let spelled = |path: &Path| std::fs::canonicalize(path).unwrap_or_else(|_| path.into());
    a == b || spelled(a) == spelled(b)
}

/// What to tell about `error`: its own text, after `failed` when it is one of
/// the database.
pub(super) fn refusal(error: &AppJobError, failed: &str) -> String {
    match error {
        AppJobError::Storage(e) => format!("{failed}: {e}"),
        AppJobError::BadId(_)
        | AppJobError::NoAgent
        | AppJobError::NoPrompt
        | AppJobError::NoWorkflow
        | AppJobError::BadSchedule { .. }
        | AppJobError::Taken { .. }
        | AppJobError::Unknown(_)
        | AppJobError::TimePassed(_) => error.to_string(),
    }
}

/// What to tell about `error` of the engine: its own text, after `failed` when
/// it is one of the database.
fn start_refusal(error: &StartError, failed: &str) -> String {
    match error {
        StartError::Storage(e) => format!("{failed}: {e}"),
        StartError::Disabled
        | StartError::UnknownJob(_)
        | StartError::AlreadyRunning(_)
        | StartError::WaitsForApproval(_)
        | StartError::WaitsForAnswer(_)
        | StartError::Refused(_)
        | StartError::Name(_) => error.to_string(),
    }
}

/// The job engine of an app that was launched in `launch_dir`, with the handler
/// of research updates.
pub(super) fn job_engine(
    processor: &Arc<SessionProcessor>,
    source: ConfigSource,
    launch_dir: &Path,
) -> Arc<JobEngine> {
    let engine = JobEngine::new(Arc::clone(processor), source, launch_dir.to_path_buf());
    // Before the engine is started: without it a due update would fail.
    engine.register(Arc::new(ResearchUpdates::new(Arc::clone(processor))));
    engine
}

impl App {
    /// Takes the config jobs from `jobs`, the block of the file that `--config`
    /// names, instead of the config files. Call it before [`Self::run_startup`],
    /// which starts the engine.
    pub fn use_scheduled_config(&mut self, jobs: ScheduledConfig) {
        let source = ConfigSource::Fixed(jobs);
        self.job_engine = job_engine(&self.session_processor, source, &self.cwd_path);
    }

    /// Every scheduled job of both sources, of all projects: those of the app
    /// by next time, then those of the config in their order.
    ///
    /// # Errors
    ///
    /// Returns the database's message when the jobs cannot be read, so a dialog
    /// can report an unreadable table rather than an empty one.
    pub fn scheduled_jobs(&self) -> Result<Vec<ListedJob>, String> {
        self.job_engine
            .read_jobs(&self.storage)
            .map_err(|e| format!("failed to read the scheduled jobs: {e}"))
    }

    /// What to tell about each job of the app that cannot be read, which
    /// [`Self::scheduled_jobs`] leaves out.
    ///
    /// # Errors
    ///
    /// Returns the database's message when the jobs cannot be read at all.
    pub fn damaged_scheduled_jobs(&self) -> Result<Vec<String>, String> {
        let (_, damaged) = self
            .storage
            .list_readable_app_jobs()
            .map_err(|e| format!("failed to read the scheduled jobs: {e}"))?;
        Ok(damaged.iter().map(damaged_job_warning).collect())
    }

    /// The newest runs, newest first.
    ///
    /// # Arguments
    ///
    /// * `name` - the job whose runs are wanted, also one that is deleted;
    ///   `None` for the runs of all jobs.
    /// * `limit` - how many runs are returned at most.
    ///
    /// # Errors
    ///
    /// Returns a message when `name` is the id of two jobs or the read fails.
    pub fn scheduled_runs(
        &self,
        name: Option<&str>,
        limit: usize,
    ) -> Result<Vec<ScheduledRun>, String> {
        self.job_engine
            .read_runs(&self.storage, name.map(str::trim), limit)
            .map_err(|e| start_refusal(&e, "failed to read the runs"))
    }

    /// The job that `name` means.
    ///
    /// # Errors
    ///
    /// Returns a message when `name` does not lead to one job or the read
    /// fails.
    pub(super) fn scheduled_job(&self, name: &str) -> Result<ListedJob, String> {
        let name = name.trim();
        // The list leaves out a job that cannot be read, whose id still counts.
        self.job_engine
            .find_definition(&self.storage, name)
            .map_err(|e| start_refusal(&e, "failed to read the scheduled jobs"))?;
        let jobs = self.scheduled_jobs()?;
        let job = find_job(&jobs, name).map_err(|e| e.to_string())?;
        Ok(job.clone())
    }

    /// Where the jobs of the config are set up: the path of the file, as code,
    /// or `the config` when they come from no file.
    #[must_use]
    pub fn scheduled_config_place(&self) -> String {
        let file = self.job_engine.config_file();
        file.map_or_else(
            || "the config".to_string(),
            |file| format!("`{}`", file.display()),
        )
    }

    /// The id of the app job that `name` means, to change it.
    ///
    /// # Errors
    ///
    /// Returns a message when `name` does not lead to one job or the read
    /// fails, and for a job of the config a message that
    /// names the file to change it in.
    fn job_to_change(&self, name: &str) -> Result<String, String> {
        let found = self.job_engine.find_definition(&self.storage, name.trim());
        match found.map_err(|e| start_refusal(&e, "failed to read the scheduled jobs"))? {
            JobDefinition::App(job) => Ok(job.id),
            JobDefinition::Config(job) => {
                let place = self.scheduled_config_place();
                Err(format!(
                    "`{}` is set up in {place}: change it there",
                    job.id
                ))
            }
        }
    }

    /// The id of the app job that `name` means, if that job cannot be read. Its
    /// bare id does not mean it when a job of the config has that id too.
    fn damaged_job(&self, name: &str) -> Option<String> {
        let found = self.job_engine.find_definition(&self.storage, name);
        if !matches!(found, Err(StartError::Name(NameError::Unknown(_)))) {
            return None;
        }
        let id = name.strip_prefix("app:").unwrap_or(name);
        let (_, damaged) = self.storage.list_readable_app_jobs().ok()?;
        damaged
            .into_iter()
            .map(|job| job.id)
            .find(|damaged| damaged == id)
    }

    /// Stores a new job of the open project, for [`Self::scheduled_add`] and
    /// `/scheduled add`, which tell of it in different forms.
    pub(super) fn add_job(
        &mut self,
        id: &str,
        agent: &str,
        schedule: &str,
        prompt: &str,
        reset_session: bool,
    ) -> Result<AppJob, AppJobError> {
        let new = NewAppJob {
            id,
            agent,
            schedule,
            prompt,
            folder: &self.cwd_path,
            reset_session,
        };
        let job = add_app_job(&self.storage, &new, Utc::now())?;
        self.push_log_no_agent(
            LogLevel::Info,
            format!(
                "scheduled add: job {} agent={} schedule={} session={}",
                job.id,
                job.agent().unwrap_or_default(),
                job.schedule,
                if reset_session { "restart" } else { "continue" }
            ),
        );
        self.status = crate::status_text::SCHEDULED_ADDED.to_string();
        Ok(job)
    }

    /// Create a scheduled job of the open project, as `/scheduled add` does.
    ///
    /// # Arguments
    ///
    /// * `id` - the job's id, unique over the app jobs of all projects.
    /// * `agent` - the agent to run.
    /// * `schedule` - the schedule expression.
    /// * `prompt` - the initial prompt.
    /// * `reset_session` - whether every run restarts the job's own session from
    ///   an empty history (`true`) or continues the one its last run left
    ///   (`false`).
    ///
    /// # Returns
    ///
    /// A line naming what was created and when it first runs.
    ///
    /// # Errors
    ///
    /// Returns a message naming the first rule of [`add_app_job`] the request
    /// breaks, or the database's message when the insert fails.
    pub fn scheduled_add(
        &mut self,
        id: &str,
        agent: &str,
        schedule: &str,
        prompt: &str,
        reset_session: bool,
    ) -> Result<String, String> {
        let job = self
            .add_job(id, agent, schedule, prompt, reset_session)
            .map_err(|e| refusal(&e, "failed to store the scheduled job"))?;
        Ok(format!(
            "Scheduled job `{}` created; first due {}; it {}.",
            job.id,
            display_instant(job.next_due, local_zone(job.next_due)),
            session_behaviour(reset_session),
        ))
    }

    /// Pause or resume a job of the app, as `/scheduled disable` and
    /// `/scheduled enable` do.
    ///
    /// A resumed job goes on at its next time; it never starts for one it was
    /// paused at.
    ///
    /// # Arguments
    ///
    /// * `name` - the job's id or [`ListedJob::key`].
    /// * `enabled` - `true` to resume, `false` to pause.
    ///
    /// # Returns
    ///
    /// A line saying what the job is now.
    ///
    /// # Errors
    ///
    /// Returns a message when `name` does not lead to one job of the app, its
    /// only time has passed, or the write fails.
    pub fn scheduled_set_enabled(&mut self, name: &str, enabled: bool) -> Result<String, String> {
        let id = self.job_to_change(name)?;
        let (action, now) = if enabled {
            ("enable", "resumed")
        } else {
            ("disable", "paused")
        };
        set_app_job_enabled(&self.storage, &id, enabled, Utc::now())
            .map_err(|e| refusal(&e, &format!("failed to update `{id}`")))?;
        self.push_log_no_agent(LogLevel::Info, format!("scheduled {action}: job {id}"));
        self.status = format!("scheduled: {now}");
        Ok(format!("Scheduled job `{id}` {now}."))
    }

    /// Choose whether a job of the app restarts its session each time, as the
    /// dialog's option does.
    ///
    /// The choice is the job's own ([`AppJob::reset_session`]) and takes effect at
    /// its next run: a run that restarts deletes the session's history before it
    /// starts, and one that continues carries the history its last run left.
    /// Nothing is deleted now, so switching to "restart" does not throw away the
    /// transcript the reader may still be reading - the next run clears it.
    ///
    /// # Arguments
    ///
    /// * `name` - the job's id or [`ListedJob::key`].
    /// * `reset_session` - `true` to restart the session each run, `false` to
    ///   continue it.
    ///
    /// # Returns
    ///
    /// A line saying what the next run will start from.
    ///
    /// # Errors
    ///
    /// Returns a message when `name` does not lead to one job of the app or the
    /// write fails.
    pub fn scheduled_set_reset_session(
        &mut self,
        name: &str,
        reset_session: bool,
    ) -> Result<String, String> {
        let id = self.job_to_change(name)?;
        match self.storage.set_app_job_reset_session(&id, reset_session) {
            Ok(true) => {
                self.push_log_no_agent(
                    LogLevel::Info,
                    format!(
                        "scheduled session: job {id} {}",
                        if reset_session { "restart" } else { "continue" }
                    ),
                );
                self.status = "scheduled: session".to_string();
                Ok(format!(
                    "Scheduled job `{id}` {}.",
                    session_behaviour(reset_session)
                ))
            }
            Ok(false) => Err(AppJobError::Unknown(id).to_string()),
            Err(e) => Err(format!("failed to update `{id}`: {e}")),
        }
    }

    /// Delete a job of the app, as `/scheduled remove` does. Its runs stay in
    /// the log.
    ///
    /// # Arguments
    ///
    /// * `name` - the job's id or [`ListedJob::key`].
    ///
    /// # Returns
    ///
    /// A line saying the job is gone.
    ///
    /// # Errors
    ///
    /// Returns a message when `name` does not lead to one job of the app or the
    /// write fails.
    pub fn scheduled_delete(&mut self, name: &str) -> Result<String, String> {
        let id = match self.damaged_job(name.trim()) {
            Some(id) => id,
            None => self.job_to_change(name)?,
        };
        match self.storage.delete_app_job(&id) {
            Ok(true) => {
                self.push_log_no_agent(
                    LogLevel::Info,
                    format!("scheduled remove: deleted job {id}"),
                );
                self.status = crate::status_text::SCHEDULED_REMOVED.to_string();
                Ok(format!("Scheduled job `{id}` deleted."))
            }
            Ok(false) => Err(AppJobError::Unknown(id).to_string()),
            Err(e) => Err(format!("failed to delete `{id}`: {e}")),
        }
    }

    /// Run a job of either source now, once, leaving its schedule alone.
    ///
    /// A job of the app runs in the folder of its project, also when it is
    /// paused. One of the config without a folder of its own runs in the open
    /// project. The run is in `/scheduled log` like any other.
    ///
    /// # Arguments
    ///
    /// * `name` - the job's id or [`ListedJob::key`].
    ///
    /// # Returns
    ///
    /// A line naming the started run.
    ///
    /// # Errors
    ///
    /// Returns a message when `name` does not lead to one job, the job is off
    /// in the config, its project has no such agent, it is running already, or
    /// the run could not be recorded. A run that fails later is not an error
    /// here: the log tells.
    pub async fn scheduled_run_now(&mut self, name: &str) -> Result<String, String> {
        let name = name.trim();
        let run = self
            .job_engine
            .run_by_name(name, &self.cwd_path)
            .await
            .map_err(|e| start_refusal(&e, &format!("failed to start `{name}`")))?;
        let id = &run.job_id;
        self.push_log_no_agent(
            LogLevel::Info,
            format!("scheduled run: job {id} started as run {}", run.id),
        );
        // A research schedule runs its update directly, not as an agent.
        if self.is_research_update(&run).await {
            return Ok(format!(
                "Scheduled research update `{id}` started now; you are told when it finishes."
            ));
        }
        Ok(format!(
            "Scheduled job `{id}` started now (run `{}`).",
            run.id
        ))
    }

    /// Whether `run` is one of a research schedule. `false` when its job is
    /// gone or cannot be read, because the run itself has started.
    async fn is_research_update(&self, run: &ScheduledRun) -> bool {
        if run.source != JobSource::App {
            return false;
        }
        let id = run.job_id.clone();
        let job = self
            .session_processor
            .storage_op(move |s| s.app_job(&id))
            .await;
        matches!(job, Ok(Some(job)) if job.agent() == Some(RESEARCH_AGENT))
    }
}

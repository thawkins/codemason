//! The jobs created in the app: what the Cron dialog, `/cron` and
//! `/research schedule` do with them.
//!
//! A job belongs to the project it was added in and runs there, whatever
//! project is open. The rules are those of [`codemason_agent::scheduled`],
//! shared with the `cron_*` tools; the engine of the process starts the runs.
//! The dialog passes values (a name, a schedule, a prompt) rather than command
//! text, so a prompt carrying quotes or a leading `--` is exactly the prompt it
//! names.
//!
//! Depends on `codemason-agent` (the rules and the engine) and
//! `codemason-types` (the job).

use std::path::Path;

use chrono::Utc;
use codemason_agent::scheduled::handler::RESEARCH_AGENT;
use codemason_agent::scheduled::{
    AppJobError, NewAppJob, StartError, add_app_job, set_app_job_enabled,
};
use codemason_types::AppJob;

use super::{App, LogLevel};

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
fn refusal(error: &AppJobError, failed: &str) -> String {
    match error {
        AppJobError::Storage(e) => format!("{failed}: {e}"),
        AppJobError::BadId(_)
        | AppJobError::NoAgent
        | AppJobError::NoPrompt
        | AppJobError::BadSchedule { .. }
        | AppJobError::Taken { .. }
        | AppJobError::Unknown(_)
        | AppJobError::TimePassed(_) => error.to_string(),
    }
}

impl App {
    /// Every job of the app, of all projects.
    ///
    /// # Returns
    ///
    /// The stored jobs ordered by next-due, or the read error as its message.
    ///
    /// # Errors
    ///
    /// Returns the database's message when the rows cannot be read, so a dialog
    /// can report an unreadable table rather than an empty one.
    pub fn cron_events(&self) -> Result<Vec<AppJob>, String> {
        self.storage
            .list_app_jobs()
            .map_err(|e| format!("failed to read the scheduled runs: {e}"))
    }

    /// Create a scheduled run of the open project, as `/cron add` does.
    ///
    /// # Arguments
    ///
    /// * `id` - the run's name (`cronname`), unique over all projects.
    /// * `agent` - the agent to run.
    /// * `schedule` - the schedule expression.
    /// * `prompt` - the initial prompt.
    /// * `reset_session` - whether every run restarts the run's own session from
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
    pub fn cron_add(
        &mut self,
        id: &str,
        agent: &str,
        schedule: &str,
        prompt: &str,
        reset_session: bool,
    ) -> Result<String, String> {
        let new = NewAppJob {
            id,
            agent,
            schedule,
            prompt,
            folder: &self.cwd_path,
            reset_session,
        };
        let job = add_app_job(&self.storage, &new, Utc::now())
            .map_err(|e| refusal(&e, "failed to store the scheduled run"))?;
        // The row keeps `next_due` in UTC; the line a person reads names it on
        // their own clock, as every other time the dialog shows does.
        let first_due = job
            .next_due
            .with_timezone(&chrono::Local)
            .format("%Y-%m-%d %H:%M %:z");
        self.push_log_no_agent(
            LogLevel::Info,
            format!(
                "cron add: event {} agent={} schedule={} session={}",
                job.id,
                job.agent,
                job.schedule,
                if reset_session { "restart" } else { "continue" }
            ),
        );
        self.status = "cron: added".to_string();
        Ok(format!(
            "Scheduled run `{}` created; first due {first_due}; it {}.",
            job.id,
            crate::cron_panel::session_behaviour(reset_session),
        ))
    }

    /// Pause or resume a scheduled run, as `/cron disable` and `/cron enable`
    /// do.
    ///
    /// A resumed run goes on at its next time; it never starts for one it was
    /// paused at.
    ///
    /// # Arguments
    ///
    /// * `id` - the run's name.
    /// * `enabled` - `true` to resume, `false` to pause.
    ///
    /// # Returns
    ///
    /// A line saying what the run is now.
    ///
    /// # Errors
    ///
    /// Returns a message when no run has that name, its only time has passed, or
    /// the write fails.
    pub fn cron_set_enabled(&mut self, id: &str, enabled: bool) -> Result<String, String> {
        let id = id.trim();
        let verb = if enabled { "resumed" } else { "paused" };
        set_app_job_enabled(&self.storage, id, enabled, Utc::now())
            .map_err(|e| refusal(&e, &format!("failed to update `{id}`")))?;
        self.push_log_no_agent(
            LogLevel::Info,
            format!(
                "cron {}: event {id}",
                if enabled { "enable" } else { "disable" }
            ),
        );
        self.status = format!("cron: {verb}");
        Ok(format!("Scheduled run `{id}` {verb}."))
    }

    /// Choose whether a scheduled run restarts its session each time, as the
    /// Cron dialog's option does.
    ///
    /// The choice is the run's own ([`AppJob::reset_session`]) and takes effect at
    /// its next run: a run that restarts deletes the session's history before it
    /// starts, and one that continues carries the history its last run left.
    /// Nothing is deleted now, so switching to "restart" does not throw away the
    /// transcript the reader may still be reading - the next run clears it.
    ///
    /// # Arguments
    ///
    /// * `id` - the run's name.
    /// * `reset_session` - `true` to restart the session each run, `false` to
    ///   continue it.
    ///
    /// # Returns
    ///
    /// A line saying what the next run will start from.
    ///
    /// # Errors
    ///
    /// Returns a message when no run has that name or the write fails.
    pub fn cron_set_reset_session(
        &mut self,
        id: &str,
        reset_session: bool,
    ) -> Result<String, String> {
        let id = id.trim();
        match self.storage.set_app_job_reset_session(id, reset_session) {
            Ok(true) => {
                self.push_log_no_agent(
                    LogLevel::Info,
                    format!(
                        "cron session: event {id} {}",
                        if reset_session { "restart" } else { "continue" }
                    ),
                );
                self.status = "cron: session".to_string();
                Ok(format!(
                    "Scheduled run `{id}` {} each run.",
                    if reset_session {
                        "restarts its session"
                    } else {
                        "continues its session"
                    }
                ))
            }
            Ok(false) => Err(AppJobError::Unknown(id.to_string()).to_string()),
            Err(e) => Err(format!("failed to update `{id}`: {e}")),
        }
    }

    /// Delete a scheduled run, as `/cron remove` does.
    ///
    /// # Arguments
    ///
    /// * `id` - the run's name.
    ///
    /// # Returns
    ///
    /// A line saying the run is gone.
    ///
    /// # Errors
    ///
    /// Returns a message when no run has that name or the write fails.
    pub fn cron_delete(&mut self, id: &str) -> Result<String, String> {
        let id = id.trim();
        match self.storage.delete_app_job(id) {
            Ok(true) => {
                self.push_log_no_agent(LogLevel::Info, format!("cron remove: deleted event {id}"));
                self.status = "cron: removed".to_string();
                Ok(format!("Scheduled run `{id}` deleted."))
            }
            Ok(false) => Err(AppJobError::Unknown(id.to_string()).to_string()),
            Err(e) => Err(format!("failed to delete `{id}`: {e}")),
        }
    }

    /// Run a scheduled run now, once, leaving its schedule alone.
    ///
    /// It runs in the folder of its project, in its own session (listed in the
    /// Sessions pane with a clock, titled with the run's name), and is in
    /// `/cron log` like any other. When it is next due stays as it is, and a
    /// paused run can be started too.
    ///
    /// # Arguments
    ///
    /// * `id` - the run's name.
    ///
    /// # Returns
    ///
    /// A line naming the started run.
    ///
    /// # Errors
    ///
    /// Returns a message when no run has that name, its project has no such
    /// agent, it is running already, or the run could not be recorded. A run
    /// that fails later is not an error here: the log tells.
    pub async fn cron_run_now(&mut self, id: &str) -> Result<String, String> {
        let id = id.trim();
        let key = id.to_string();
        let job = self
            .session_processor
            .storage_op(move |s| s.app_job(&key))
            .await
            .map_err(|e| format!("failed to read `{id}`: {e}"))?
            .ok_or_else(|| AppJobError::Unknown(id.to_string()).to_string())?;
        let started = self.job_engine.run_app_job(id).await;
        let run = started.map_err(|error| match error {
            // The engine says "no enabled job", but a paused one can be started.
            StartError::UnknownJob(id) => AppJobError::Unknown(id).to_string(),
            StartError::Storage(e) => format!("failed to start `{id}`: {e}"),
            StartError::Disabled
            | StartError::AlreadyRunning(_)
            | StartError::Refused(_)
            | StartError::Name(_) => error.to_string(),
        })?;
        self.push_log_no_agent(
            LogLevel::Info,
            format!("cron run: event {id} started as run {}", run.id),
        );
        // A research schedule runs its update directly, not as an agent.
        Ok(if job.agent == RESEARCH_AGENT {
            format!("Scheduled research update `{id}` started now; you are told when it finishes.")
        } else {
            format!("Scheduled run `{id}` started now (run `{}`).", run.id)
        })
    }
}

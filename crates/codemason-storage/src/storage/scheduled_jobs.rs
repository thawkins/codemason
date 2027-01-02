//! The scheduled jobs created in the app: their table, the claim of a due time
//! and the session of each job.
//!
//! Their runs share the history of the config jobs (see the `scheduled`
//! module), and a due time is claimed the same way. Depends on `rusqlite`,
//! `chrono` and the connections of [`Storage`].

use std::collections::{BTreeMap, HashSet};

use anyhow::Result;
use chrono::{DateTime, Utc};
use codemason_types::{AppJob, JobSource, JobWork, JobWorkflow, ScheduledRun};
use rusqlite::types::Type;
use rusqlite::{Connection, OptionalExtension, Row, TransactionBehavior, params};

use super::Storage;
use super::job_workflows::{job_workflow_sessions_on, standing_sql};
use super::project_store::known_project_id_on;
use super::scheduled::{
    ClaimOutcome, Hold, RunOwner, record_claimed_run, required_time, time_column,
};

/// Column list for [`job_from_row`].
const JOB_COLUMNS: &str = "id, agent, prompt, directory, schedule, start_at, session_id, \
     enabled, stateful, reset_session, next_due, last_fired, created_at, workflow, \
     workflow_inputs";

/// A request to start the run of one due time of an app job.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct AppJobClaim<'a> {
    /// The run to record; its job id names the job.
    pub run: &'a ScheduledRun,
    /// The due time being claimed.
    pub expected_due: DateTime<Utc>,
    /// The due time after this one; `None` for a one-shot.
    pub next_due: Option<DateTime<Utc>>,
}

/// A stored app job that cannot be read, for example because of a broken time.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct DamagedAppJob {
    /// The id, by which it can be deleted.
    pub id: String,
    /// Why it cannot be read.
    pub reason: String,
}

impl Storage {
    /// Stores a new job. Returns `false`, changing nothing, when its id is
    /// taken.
    ///
    /// # Errors
    ///
    /// Returns an error if the write fails.
    pub fn insert_app_job(&self, job: &AppJob) -> Result<bool> {
        // A workflow job also gets an agent that does not exist, so that a
        // version that knows no `workflow` column fails it.
        let (agent, prompt, workflow, inputs) = match &job.work {
            JobWork::Agent { agent, prompt } => (agent.clone(), prompt.as_str(), None, None),
            JobWork::Workflow(workflow) => (
                format!("workflow:{}", workflow.name),
                "",
                Some(workflow.name.as_str()),
                Some(serde_json::to_string(&workflow.inputs)?),
            ),
        };
        let conn = lock_conn!(self)?;
        let changed = conn.execute(
            &format!(
                "INSERT INTO scheduled_jobs ({JOB_COLUMNS}) \
                 VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10, ?11, ?12, ?13, ?14, ?15) \
                 ON CONFLICT(id) DO NOTHING"
            ),
            params![
                job.id,
                agent,
                prompt,
                job.directory,
                job.schedule,
                job.start_at.map(|at| at.to_rfc3339()),
                job.session_id,
                job.enabled,
                job.stateful,
                job.reset_session,
                job.next_due.to_rfc3339(),
                job.last_fired.map(|at| at.to_rfc3339()),
                job.created_at.to_rfc3339(),
                workflow,
                inputs,
            ],
        )?;
        Ok(changed > 0)
    }

    /// The job `id`, if there is one.
    ///
    /// # Errors
    ///
    /// Returns an error if the query fails or a stored time cannot be read.
    pub fn app_job(&self, id: &str) -> Result<Option<AppJob>> {
        let conn = lock_conn_read!(self)?;
        let job = conn
            .query_row(
                &format!("SELECT {JOB_COLUMNS} FROM scheduled_jobs WHERE id = ?1"),
                params![id],
                job_from_row,
            )
            .optional()?;
        Ok(job)
    }

    /// Every job of every folder, the next due first.
    ///
    /// # Errors
    ///
    /// Returns an error if the query fails or a stored time cannot be read.
    pub fn list_app_jobs(&self) -> Result<Vec<AppJob>> {
        let conn = lock_conn_read!(self)?;
        let mut stmt = conn.prepare_cached(&format!(
            "SELECT {JOB_COLUMNS} FROM scheduled_jobs ORDER BY next_due, id"
        ))?;
        let jobs = stmt
            .query_map([], job_from_row)?
            .collect::<rusqlite::Result<Vec<_>>>()?;
        Ok(jobs)
    }

    /// [`Self::list_app_jobs`] that goes on after a job that cannot be read, so
    /// that it does not hide the others.
    ///
    /// # Returns
    ///
    /// The jobs, the next due first, and those that cannot be read.
    ///
    /// # Errors
    ///
    /// Returns an error if the query fails.
    pub fn list_readable_app_jobs(&self) -> Result<(Vec<AppJob>, Vec<DamagedAppJob>)> {
        let conn = lock_conn_read!(self)?;
        let mut stmt = conn.prepare_cached(&format!(
            "SELECT {JOB_COLUMNS} FROM scheduled_jobs ORDER BY next_due, id"
        ))?;
        let mut rows = stmt.query([])?;
        let (mut jobs, mut damaged) = (Vec::new(), Vec::new());
        while let Some(row) = rows.next()? {
            match job_from_row(row) {
                Ok(job) => jobs.push(job),
                Err(e) => damaged.push(DamagedAppJob {
                    id: row.get("id")?,
                    reason: e.to_string(),
                }),
            }
        }
        Ok((jobs, damaged))
    }

    /// The jobs whose runs live in session `session_id`, the next due first.
    ///
    /// # Errors
    ///
    /// Returns an error if the query fails or a stored time cannot be read.
    pub fn list_app_jobs_of_session(&self, session_id: &str) -> Result<Vec<AppJob>> {
        let conn = lock_conn_read!(self)?;
        let mut stmt = conn.prepare_cached(&format!(
            "SELECT {JOB_COLUMNS} FROM scheduled_jobs WHERE session_id = ?1 \
             ORDER BY next_due, id"
        ))?;
        let jobs = stmt
            .query_map(params![session_id], job_from_row)?
            .collect::<rusqlite::Result<Vec<_>>>()?;
        Ok(jobs)
    }

    /// The jobs of project `project_id`, paused ones and research updates
    /// included, the next due first.
    ///
    /// A job belongs to the project of its session. One without a stored
    /// session belongs to the project its folder is in, which is where its next
    /// run would open one. This neither records a project nor takes one out of
    /// the archive.
    ///
    /// # Errors
    ///
    /// Returns an error if a query fails or a stored time cannot be read.
    pub fn list_app_jobs_of_project(&self, project_id: &str) -> Result<Vec<AppJob>> {
        let conn = lock_conn_read!(self)?;
        let mut stmt = conn.prepare_cached(&format!(
            "SELECT {JOB_COLUMNS}, (SELECT project_id FROM sessions \
                 WHERE sessions.id = scheduled_jobs.session_id AND project_id != '') AS owner \
             FROM scheduled_jobs ORDER BY next_due, id"
        ))?;
        let jobs = stmt
            .query_map([], |row| Ok((job_from_row(row)?, row.get("owner")?)))?
            .collect::<rusqlite::Result<Vec<(AppJob, Option<String>)>>>()?;
        let mut of_project = Vec::new();
        for (job, owner) in jobs {
            let owner = match owner {
                Some(id) => Some(id),
                None => known_project_id_on(&conn, &job.directory)?,
            };
            if owner.as_deref() == Some(project_id) {
                of_project.push(job);
            }
        }
        Ok(of_project)
    }

    /// The first job that is running now, in this process or another, as seen by
    /// `owner`: one of the app's jobs `ids`, or any job, also one of the config,
    /// whose run works in one of `sessions`. A suspended run does not count. A
    /// run that started a workflow run counts for as long as that one runs or
    /// waits for an approval, also after it has ended itself.
    /// Returned with its source, as only a job of the app can be stopped by hand.
    ///
    /// # Errors
    ///
    /// Returns an error if the query fails.
    pub fn running_job(
        &self,
        ids: &[String],
        sessions: &[String],
        owner: RunOwner<'_>,
    ) -> Result<Option<(JobSource, String)>> {
        let conn = lock_conn_read!(self)?;
        let running = running_job_on(&conn, ids, sessions, owner)?;
        Ok(running.map(|(source, id, _)| (source, id)))
    }

    /// The first job whose run stands in the way of deleting project
    /// `project_id`, as seen by `owner`: one that [`Self::running_job`] finds with
    /// `ids`, `sessions` and the sessions of the workflows that jobs started in
    /// the project, or one that is still starting its workflow in a folder of
    /// the project.
    ///
    /// # Returns
    ///
    /// The source and id of the job, and whether its run waits for an approval
    /// or is running.
    ///
    /// # Errors
    ///
    /// Returns an error if a query fails.
    pub fn running_project_job(
        &self,
        project_id: &str,
        ids: &[String],
        sessions: &[String],
        owner: RunOwner<'_>,
    ) -> Result<Option<(JobSource, String, Hold)>> {
        let conn = lock_conn_read!(self)?;
        running_project_job_on(&conn, project_id, ids, sessions, owner)
    }

    /// Deletes the jobs `ids`, keeping their runs, unless one of them or a job in
    /// one of `sessions` is running (see [`Self::running_job`]).
    ///
    /// One transaction, so no engine can start one of them in between.
    ///
    /// # Returns
    ///
    /// The job that is running and its source, and then nothing was deleted; else
    /// `None`.
    ///
    /// # Errors
    ///
    /// Returns an error if the transaction fails; nothing is deleted then.
    pub fn delete_idle_app_jobs(
        &self,
        ids: &[String],
        sessions: &[String],
        owner: RunOwner<'_>,
    ) -> Result<Option<(JobSource, String)>> {
        let running =
            self.delete_jobs_unless(ids, |conn| running_job_on(conn, ids, sessions, owner))?;
        Ok(running.map(|(source, id, _)| (source, id)))
    }

    /// [`Self::delete_idle_app_jobs`] for the jobs `ids` of project `project_id`,
    /// which is to be deleted: they also stay while [`Self::running_project_job`]
    /// finds a job.
    ///
    /// # Returns
    ///
    /// What [`Self::running_project_job`] found, and then nothing was deleted;
    /// else `None`.
    ///
    /// # Errors
    ///
    /// Returns an error if the transaction fails; nothing is deleted then.
    pub fn delete_idle_project_jobs(
        &self,
        project_id: &str,
        ids: &[String],
        sessions: &[String],
        owner: RunOwner<'_>,
    ) -> Result<Option<(JobSource, String, Hold)>> {
        self.delete_jobs_unless(ids, |conn| {
            running_project_job_on(conn, project_id, ids, sessions, owner)
        })
    }

    /// Deletes the jobs `ids` unless `running` finds a job, in one transaction.
    fn delete_jobs_unless(
        &self,
        ids: &[String],
        running: impl FnOnce(&Connection) -> Result<Option<(JobSource, String, Hold)>>,
    ) -> Result<Option<(JobSource, String, Hold)>> {
        let mut conn = lock_conn!(self)?;
        let tx = conn.transaction_with_behavior(TransactionBehavior::Immediate)?;
        let running = running(&tx)?;
        if running.is_none() {
            tx.execute(
                "DELETE FROM scheduled_jobs WHERE id IN (SELECT value FROM json_each(?1))",
                params![serde_json::to_string(ids)?],
            )?;
            tx.commit()?;
        }
        Ok(running)
    }

    /// Deletes the job `id`, keeping its runs. Returns `false` if there is no
    /// such job.
    ///
    /// # Errors
    ///
    /// Returns an error if the delete fails.
    pub fn delete_app_job(&self, id: &str) -> Result<bool> {
        let conn = lock_conn!(self)?;
        let changed = conn.execute("DELETE FROM scheduled_jobs WHERE id = ?1", params![id])?;
        Ok(changed > 0)
    }

    /// Switches job `id` on or off, and sets its due time when `next_due` is
    /// given. Returns `false` if there is no such job.
    ///
    /// # Errors
    ///
    /// Returns an error if the update fails.
    pub fn set_app_job_enabled(
        &self,
        id: &str,
        enabled: bool,
        next_due: Option<DateTime<Utc>>,
    ) -> Result<bool> {
        let conn = lock_conn!(self)?;
        let changed = conn.execute(
            "UPDATE scheduled_jobs SET enabled = ?2, next_due = COALESCE(?3, next_due) \
             WHERE id = ?1",
            params![id, enabled, next_due.map(|due| due.to_rfc3339())],
        )?;
        Ok(changed > 0)
    }

    /// Sets whether each run of job `id` restarts its session. Returns `false`
    /// if there is no such job.
    ///
    /// # Errors
    ///
    /// Returns an error if the update fails.
    pub fn set_app_job_reset_session(&self, id: &str, reset: bool) -> Result<bool> {
        let conn = lock_conn!(self)?;
        let changed = conn.execute(
            "UPDATE scheduled_jobs SET reset_session = ?2 WHERE id = ?1",
            params![id, reset],
        )?;
        Ok(changed > 0)
    }

    /// Records the session the runs of job `id` live in. Returns `false` if
    /// there is no such job.
    ///
    /// # Errors
    ///
    /// Returns an error if the update fails.
    pub fn set_app_job_session(&self, id: &str, session_id: &str) -> Result<bool> {
        let conn = lock_conn!(self)?;
        let changed = conn.execute(
            "UPDATE scheduled_jobs SET session_id = ?2 WHERE id = ?1",
            params![id, session_id],
        )?;
        Ok(changed > 0)
    }

    /// The session of job `id`, if it still exists and is not archived.
    ///
    /// # Errors
    ///
    /// Returns an error if the query fails.
    pub fn open_app_job_session(&self, id: &str) -> Result<Option<String>> {
        let conn = lock_conn_read!(self)?;
        let session = conn
            .query_row(
                "SELECT sessions.id FROM scheduled_jobs \
                 JOIN sessions ON sessions.id = scheduled_jobs.session_id \
                 WHERE scheduled_jobs.id = ?1 AND sessions.archived_at IS NULL",
                params![id],
                |row| row.get(0),
            )
            .optional()?;
        Ok(session)
    }

    /// Moves the due time of a paused job on. Returns `false`, changing
    /// nothing, when the job is enabled or no longer has `expected_due`.
    ///
    /// # Errors
    ///
    /// Returns an error if the update fails.
    pub fn pass_app_job(
        &self,
        id: &str,
        expected_due: DateTime<Utc>,
        next_due: DateTime<Utc>,
    ) -> Result<bool> {
        let conn = lock_conn!(self)?;
        let changed = conn.execute(
            "UPDATE scheduled_jobs SET next_due = ?3 \
             WHERE id = ?1 AND next_due = ?2 AND enabled = 0",
            params![id, expected_due.to_rfc3339(), next_due.to_rfc3339()],
        )?;
        Ok(changed > 0)
    }

    /// Claims a due time for `owner`: records the run and moves the job on, or
    /// disables a one-shot.
    ///
    /// Returns [`ClaimOutcome::NotClaimed`] unless the job exists, is enabled
    /// and has the expected due time. While a run of the job is live, in any
    /// folder and also suspended, the result is [`ClaimOutcome::Skipped`] and
    /// the run is recorded as ended with outcome `skipped`; a repeating job
    /// moves on, while a one-shot stays due and only its first skip is
    /// recorded.
    ///
    /// # Errors
    ///
    /// Returns an error if the transaction fails.
    pub fn claim_app_job(
        &self,
        claim: &AppJobClaim<'_>,
        owner: RunOwner<'_>,
    ) -> Result<ClaimOutcome> {
        let run = claim.run;
        let expected_due = claim.expected_due.to_rfc3339();
        let next_due = claim.next_due.map(|due| due.to_rfc3339());
        let mut conn = lock_conn!(self)?;
        let tx = conn.transaction_with_behavior(TransactionBehavior::Immediate)?;
        let due: bool = tx.query_row(
            "SELECT EXISTS(SELECT 1 FROM scheduled_jobs \
             WHERE id = ?1 AND next_due = ?2 AND enabled = 1)",
            params![run.job_id, expected_due],
            |row| row.get(0),
        )?;
        if !due {
            return Ok(ClaimOutcome::NotClaimed);
        }
        let one_shot_due = next_due.is_none().then_some(expected_due.as_str());
        let outcome = record_claimed_run(&tx, run, one_shot_due, owner)?;
        match outcome {
            ClaimOutcome::Started => {
                tx.execute(
                    "UPDATE scheduled_jobs SET next_due = COALESCE(?2, next_due), \
                     enabled = ?2 IS NOT NULL, last_fired = ?3 WHERE id = ?1",
                    params![run.job_id, next_due, run.started_at.to_rfc3339()],
                )?;
            }
            ClaimOutcome::Skipped => {
                tx.execute(
                    "UPDATE scheduled_jobs SET next_due = COALESCE(?2, next_due) WHERE id = ?1",
                    params![run.job_id, next_due],
                )?;
            }
            ClaimOutcome::NotClaimed => {}
        }
        tx.commit()?;
        Ok(outcome)
    }

    /// The ids of the sessions of app jobs that are not archived.
    ///
    /// # Errors
    ///
    /// Returns an error if the query fails.
    pub fn scheduled_session_ids(&self) -> Result<HashSet<String>> {
        let conn = lock_conn_read!(self)?;
        let mut stmt = conn.prepare_cached(
            "SELECT id FROM sessions \
             WHERE kind = 'scheduled' AND parent_id IS NULL AND archived_at IS NULL",
        )?;
        let ids = stmt
            .query_map([], |row| row.get(0))?
            .collect::<std::result::Result<_, _>>()?;
        Ok(ids)
    }
}

/// See [`Storage::running_project_job`].
fn running_project_job_on(
    conn: &Connection,
    project_id: &str,
    ids: &[String],
    sessions: &[String],
    owner: RunOwner<'_>,
) -> Result<Option<(JobSource, String, Hold)>> {
    // First: without a transaction, a run that gets its workflow run meanwhile is
    // found below.
    if let Some((source, id)) = starting_job_on(conn, project_id, owner)? {
        return Ok(Some((source, id, Hold::Running)));
    }
    let mut sessions = sessions.to_vec();
    sessions.extend(job_workflow_sessions_on(conn, project_id)?);
    running_job_on(conn, ids, &sessions, owner)
}

/// The first job of any source with a live run in project `project_id` that has
/// yet to get its workflow run. It has no session, so its folder tells the
/// project.
fn starting_job_on(
    conn: &Connection,
    project_id: &str,
    owner: RunOwner<'_>,
) -> Result<Option<(JobSource, String)>> {
    let mut stmt = conn.prepare_cached(
        "SELECT source, job_id, directory FROM scheduled_runs \
         WHERE workflow IS NOT NULL AND workflow_run_id IS NULL AND ended_at IS NULL \
         AND (owner = ?1 OR heartbeat_ms >= ?2) ORDER BY started_at",
    )?;
    let runs = stmt
        .query_map(params![owner.token, owner.stale_before_ms], |row| {
            let source: String = row.get(0)?;
            Ok((JobSource::from_label(&source), row.get(1)?, row.get(2)?))
        })?
        .collect::<rusqlite::Result<Vec<(JobSource, String, String)>>>()?;
    for (source, id, folder) in runs {
        if known_project_id_on(conn, &folder)?.as_deref() == Some(project_id) {
            return Ok(Some((source, id)));
        }
    }
    Ok(None)
}

/// The first job of the app in `ids`, or of any source with a run in one of
/// `sessions`, whose run has not ended, is not suspended and belongs to `owner`
/// or has a recent heartbeat. A run linked to a workflow run is judged by that
/// one instead: it must run or wait.
fn running_job_on(
    conn: &Connection,
    ids: &[String],
    sessions: &[String],
    owner: RunOwner<'_>,
) -> Result<Option<(JobSource, String, Hold)>> {
    let standing = standing_sql("?6", "?4");
    Ok(conn
        .query_row(
            &format!(
                "SELECT r.source, r.job_id, \
                     CASE WHEN r.workflow_run_id IS NULL THEN '' ELSE {standing} END \
                 FROM scheduled_runs r LEFT JOIN workflow_runs w ON w.id = r.workflow_run_id \
                 WHERE ((r.source = ?1 AND r.job_id IN (SELECT value FROM json_each(?2))) \
                     OR r.session_id IN (SELECT value FROM json_each(?5))) \
                 AND CASE WHEN r.workflow_run_id IS NULL \
                     THEN r.ended_at IS NULL AND r.suspended = 0 \
                         AND (r.owner = ?3 OR r.heartbeat_ms >= ?4) \
                     ELSE {standing} IN ('running', 'waiting', 'waiting_for_answer') END \
                 ORDER BY r.started_at LIMIT 1"
            ),
            params![
                JobSource::App.as_str(),
                serde_json::to_string(ids)?,
                owner.token,
                owner.stale_before_ms,
                serde_json::to_string(sessions)?,
                owner.now_ms
            ],
            |row| {
                let source: String = row.get(0)?;
                let standing: String = row.get(2)?;
                let hold = match standing.as_str() {
                    "waiting" => Hold::Waiting,
                    "waiting_for_answer" => Hold::WaitingForAnswer,
                    _ => Hold::Running,
                };
                Ok((JobSource::from_label(&source), row.get(1)?, hold))
            },
        )
        .optional()?)
}

/// What the job of `row` does. The `workflow` column decides, not the agent.
fn work_from_row(row: &Row<'_>) -> rusqlite::Result<JobWork> {
    let Some(name) = row.get::<_, Option<String>>("workflow")? else {
        return Ok(JobWork::Agent {
            agent: row.get("agent")?,
            prompt: row.get("prompt")?,
        });
    };
    let inputs = match row.get::<_, Option<String>>("workflow_inputs")? {
        Some(text) => serde_json::from_str(&text).map_err(|e| {
            let column = row
                .as_ref()
                .column_index("workflow_inputs")
                .unwrap_or_default();
            rusqlite::Error::FromSqlConversionFailure(column, Type::Text, Box::new(e))
        })?,
        None => BTreeMap::new(),
    };
    Ok(JobWork::Workflow(JobWorkflow { name, inputs }))
}

/// Maps a row selected as [`JOB_COLUMNS`].
fn job_from_row(row: &Row<'_>) -> rusqlite::Result<AppJob> {
    Ok(AppJob {
        id: row.get("id")?,
        work: work_from_row(row)?,
        directory: row.get("directory")?,
        schedule: row.get("schedule")?,
        start_at: time_column(row, "start_at")?,
        session_id: row.get("session_id")?,
        enabled: row.get("enabled")?,
        stateful: row.get("stateful")?,
        reset_session: row.get("reset_session")?,
        next_due: required_time(row, "next_due")?,
        last_fired: time_column(row, "last_fired")?,
        created_at: required_time(row, "created_at")?,
    })
}

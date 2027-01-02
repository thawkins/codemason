//! Scheduled jobs: when each job is next due, the history of its runs, and the
//! claim that starts a due time once.
//!
//! Several processes share one database. A due time is claimed in one
//! `IMMEDIATE` transaction, so only one of them starts it. A run is owned by
//! the process that recorded it: every later write names that owner token and
//! changes nothing once the run has ended or has another owner.
//!
//! A run is **live**, and holds back the next one of the same job in the same
//! folder, while it has not ended, is not suspended, was started by the
//! schedule or by hand, and either belongs to the asking owner or has a recent
//! heartbeat. A webhook run of an agent holds nothing back.
//!
//! A run of a workflow holds back whatever started it. Once it is linked to its
//! workflow run it does so for as long as that one runs or waits for an
//! approval, also after it has ended itself (see the `job_workflows` module).
//! One that is interrupted holds nothing back, so the start of the next run takes
//! it from its owner: a runner that only slept must not go on beside that one.
//!
//! A job created in the app has one session, so for [`JobSource::App`] a run
//! is live in every folder, and also while it is suspended.
//!
//! The id of a config job is the same in any ASCII letter case, so its timers and
//! runs are found whatever case it was written in when they were stored. The ids
//! of app jobs are exact.
//!
//! Timestamps are RFC 3339 (UTC) strings as written by
//! [`DateTime::to_rfc3339`], which order as text the way the times order.
//! Depends on `rusqlite`, `chrono` and the connections of [`Storage`].

use anyhow::Result;
use chrono::{DateTime, Utc};
use codemason_types::{JobSource, RunOutcome, RunTrigger, ScheduledRun};
use rusqlite::{Connection, OptionalExtension, Row, TransactionBehavior, params};

use super::Storage;
use super::job_workflows::{standing_sql, take_from_owner};

/// Detail of a run that was skipped because another one was live.
const SKIPPED_DETAIL: &str = "the previous run is still going";

/// Detail of a run that was skipped because the live one is suspended.
const SUSPENDED_DETAIL: &str = "the previous run is suspended";

/// Detail of a run that was skipped because an approval of the last one waits.
const WAITING_DETAIL: &str = "the previous run waits for an approval";
const ANSWER_DETAIL: &str = "the previous run waits for an answer";

/// Detail of a run whose owner stopped reporting.
const INTERRUPTED_DETAIL: &str = "interrupted: the process running it stopped";

/// Column list for [`run_from_row`].
pub(super) const RUN_COLUMNS: &str = "id, source, job_id, directory, trigger, started_at, ended_at, \
     outcome, backend, output_ref, session_id, detail, suspended, workflow, workflow_run_id";

/// Selects the timer of the job `?1` in the folder `?2`. Versions that minded the
/// letter case could store several: the one in this case is newer, and of others
/// the one due last.
const TIMER_OF_JOB: &str = "WHERE id = ?1 COLLATE NOCASE AND directory = ?2 \
     ORDER BY id = ?1 DESC, next_due DESC LIMIT 1";

/// The SQL condition that a run is of the job `?2` of `source`.
fn job_is(source: JobSource) -> &'static str {
    match source {
        JobSource::App => "job_id = ?2",
        JobSource::Config => "job_id = ?2 COLLATE NOCASE",
    }
}

/// Whether all runs of a job of `source` share one session, so that a run counts
/// in every folder.
fn has_one_session(source: JobSource) -> bool {
    match source {
        JobSource::App => true,
        JobSource::Config => false,
    }
}

/// When one job is next due.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ScheduledTimer {
    /// The job the timer belongs to.
    pub id: String,
    /// Folder the timer is for; empty for a job with a single timer.
    pub directory: String,
    /// The schedule text the due time was computed from.
    pub schedule: String,
    /// When the job is next due.
    pub next_due: DateTime<Utc>,
    /// The job will not be due again.
    pub done: bool,
    /// Start time of the last run the schedule started.
    pub last_fired: Option<DateTime<Utc>>,
}

/// Who is writing, and how old a heartbeat may be.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct RunOwner<'a> {
    /// Token of the writing process.
    pub token: &'a str,
    /// The current time, in epoch milliseconds.
    pub now_ms: i64,
    /// Runs of other owners with an older heartbeat are not alive.
    pub stale_before_ms: i64,
}

/// A request to start the run of one due time.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct TimerClaim<'a> {
    /// The run to record; its job id names the timer.
    pub run: &'a ScheduledRun,
    /// The `directory` of the timer, which may differ from the run's.
    pub timer_directory: &'a str,
    /// The schedule text the caller computed the times from.
    pub schedule: &'a str,
    /// The due time being claimed.
    pub expected_due: DateTime<Utc>,
    /// The due time after this one; `None` for a one-shot.
    pub next_due: Option<DateTime<Utc>>,
}

/// The state of a run that holds back the next start of its job.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Hold {
    /// It is running.
    Running,
    /// Its agent is suspended.
    Suspended,
    /// Its workflow waits for a person to answer an approval.
    Waiting,
    /// Its workflow waits for a person to fill in a form.
    WaitingForAnswer,
}

/// What a claim of a due time led to.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ClaimOutcome {
    /// The run is recorded and the caller must run it.
    Started,
    /// A run was still live, so this one is not to be run.
    Skipped,
    /// The timer no longer stands as the caller saw it; nothing changed.
    NotClaimed,
}

impl Storage {
    /// Creates the timer of job `id` in `directory`, or replaces its schedule
    /// and due time and clears `done` when the stored `schedule` text differs.
    /// An unchanged schedule leaves the timer as it is.
    ///
    /// A timer stored under the id in another letter case is the one of this
    /// job. If there are several, only the one [`Self::scheduled_timer`] finds
    /// is kept.
    ///
    /// # Errors
    ///
    /// Returns an error if the transaction fails.
    pub fn set_scheduled_timer(
        &self,
        id: &str,
        directory: &str,
        schedule: &str,
        next_due: DateTime<Utc>,
    ) -> Result<()> {
        let mut conn = lock_conn!(self)?;
        let tx = conn.transaction_with_behavior(TransactionBehavior::Immediate)?;
        let next_due = next_due.to_rfc3339();
        tx.execute(
            &format!(
                "DELETE FROM scheduled_timers WHERE id = ?1 COLLATE NOCASE AND directory = ?2 \
                 AND rowid <> (SELECT rowid FROM scheduled_timers {TIMER_OF_JOB})"
            ),
            params![id, directory],
        )?;
        tx.execute(
            "UPDATE scheduled_timers SET schedule = ?3, next_due = ?4, done = 0 \
             WHERE id = ?1 COLLATE NOCASE AND directory = ?2 AND schedule <> ?3",
            params![id, directory, schedule, next_due],
        )?;
        tx.execute(
            "INSERT INTO scheduled_timers (id, directory, schedule, next_due) \
             SELECT ?1, ?2, ?3, ?4 WHERE NOT EXISTS (SELECT 1 FROM scheduled_timers \
             WHERE id = ?1 COLLATE NOCASE AND directory = ?2)",
            params![id, directory, schedule, next_due],
        )?;
        tx.commit()?;
        Ok(())
    }

    /// The timer of job `id` in `directory`, if there is one.
    ///
    /// # Errors
    ///
    /// Returns an error if the query fails or a stored time cannot be read.
    pub fn scheduled_timer(&self, id: &str, directory: &str) -> Result<Option<ScheduledTimer>> {
        let conn = lock_conn_read!(self)?;
        let timer = conn
            .query_row(
                &format!(
                    "SELECT id, directory, schedule, next_due, done, last_fired \
                     FROM scheduled_timers {TIMER_OF_JOB}"
                ),
                params![id, directory],
                timer_from_row,
            )
            .optional()?;
        Ok(timer)
    }

    /// Claims a due time for `owner`: records the run and moves the timer on,
    /// or sets `done` for a one-shot.
    ///
    /// Returns [`ClaimOutcome::NotClaimed`] unless the timer still has the
    /// expected due time and schedule and is not done. While a run is live the
    /// result is [`ClaimOutcome::Skipped`] and the run is recorded as ended
    /// with outcome `skipped`; a repeating timer moves on, while a one-shot
    /// stays due and only its first skip is recorded.
    ///
    /// # Errors
    ///
    /// Returns an error if the transaction fails.
    pub fn claim_scheduled_timer(
        &self,
        claim: &TimerClaim<'_>,
        owner: RunOwner<'_>,
    ) -> Result<ClaimOutcome> {
        let run = claim.run;
        let expected_due = claim.expected_due.to_rfc3339();
        let next_due = claim.next_due.map(|due| due.to_rfc3339());
        let mut conn = lock_conn!(self)?;
        let tx = conn.transaction_with_behavior(TransactionBehavior::Immediate)?;
        let due: bool = tx.query_row(
            "SELECT EXISTS(SELECT 1 FROM scheduled_timers \
             WHERE id = ?1 COLLATE NOCASE AND directory = ?2 AND next_due = ?3 \
             AND schedule = ?4 \
             AND done = 0)",
            params![
                run.job_id,
                claim.timer_directory,
                expected_due,
                claim.schedule
            ],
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
                    "UPDATE scheduled_timers SET next_due = COALESCE(?3, next_due), \
                     done = ?3 IS NULL, last_fired = ?4 \
                     WHERE id = ?1 COLLATE NOCASE AND directory = ?2",
                    params![
                        run.job_id,
                        claim.timer_directory,
                        next_due,
                        run.started_at.to_rfc3339()
                    ],
                )?;
            }
            ClaimOutcome::Skipped => {
                tx.execute(
                    "UPDATE scheduled_timers SET next_due = COALESCE(?3, next_due) \
                     WHERE id = ?1 COLLATE NOCASE AND directory = ?2",
                    params![run.job_id, claim.timer_directory, next_due],
                )?;
            }
            ClaimOutcome::NotClaimed => {}
        }
        tx.commit()?;
        Ok(outcome)
    }

    /// Moves a due time on without a run; `None` as `next_due` sets `done`.
    ///
    /// Returns `false`, changing nothing, when the timer no longer has
    /// `expected_due` or is done.
    ///
    /// # Errors
    ///
    /// Returns an error if the update fails.
    pub fn pass_scheduled_timer(
        &self,
        id: &str,
        directory: &str,
        expected_due: DateTime<Utc>,
        next_due: Option<DateTime<Utc>>,
    ) -> Result<bool> {
        let conn = lock_conn!(self)?;
        let changed = conn.execute(
            "UPDATE scheduled_timers SET next_due = COALESCE(?4, next_due), done = ?4 IS NULL \
             WHERE id = ?1 COLLATE NOCASE AND directory = ?2 AND next_due = ?3 AND done = 0",
            params![
                id,
                directory,
                expected_due.to_rfc3339(),
                next_due.map(|due| due.to_rfc3339())
            ],
        )?;
        Ok(changed > 0)
    }

    /// Records a run that no timer started, owned by `owner`.
    ///
    /// Returns `false` while another run holds this one back (see the module
    /// documentation). Nothing is recorded then for a manual run, and a run
    /// with outcome `skipped` for a webhook run of a workflow. A webhook run of
    /// an agent is never held back.
    ///
    /// # Errors
    ///
    /// Returns an error if the transaction fails, for example on a duplicate id.
    pub fn start_scheduled_run(&self, run: &ScheduledRun, owner: RunOwner<'_>) -> Result<bool> {
        let mut conn = lock_conn!(self)?;
        let tx = conn.transaction_with_behavior(TransactionBehavior::Immediate)?;
        // Nobody watches a webhook, so the history says that it was skipped. A
        // person who starts a run sees the refusal.
        let (can_be_held, records_skip) = match run.trigger {
            RunTrigger::Schedule => (false, false),
            RunTrigger::Webhook => (run.workflow.is_some(), true),
            RunTrigger::Manual => (true, false),
        };
        if can_be_held
            && let Some(hold) = hold_on(&tx, run.source, &run.job_id, &run.directory, owner)?
        {
            if records_skip {
                insert_skipped(&tx, run, hold, owner)?;
                tx.commit()?;
            }
            return Ok(false);
        }
        insert_start(&tx, run, owner)?;
        tx.commit()?;
        Ok(true)
    }

    /// Records that the owner `token` of run `id` is alive at `now_ms`, and
    /// whether the run is `suspended`.
    ///
    /// Returns `false` when the run has ended or has another owner.
    ///
    /// # Errors
    ///
    /// Returns an error if the update fails.
    pub fn heartbeat_scheduled_run(
        &self,
        id: &str,
        token: &str,
        now_ms: i64,
        suspended: bool,
    ) -> Result<bool> {
        let conn = lock_conn!(self)?;
        Ok(heartbeat_on(&conn, id, token, now_ms, suspended)?)
    }

    /// Records the session run `id` works in.
    ///
    /// Returns `false` when the run has ended or `token` does not own it.
    ///
    /// # Errors
    ///
    /// Returns an error if the update fails.
    pub fn set_scheduled_run_session(
        &self,
        id: &str,
        token: &str,
        session_id: &str,
    ) -> Result<bool> {
        let conn = lock_conn!(self)?;
        let changed = conn.execute(
            "UPDATE scheduled_runs SET session_id = ?3 \
             WHERE id = ?1 AND owner = ?2 AND ended_at IS NULL",
            params![id, token, session_id],
        )?;
        Ok(changed > 0)
    }

    /// Empties session `session_id` for run `id`, whose owner `token` is alive
    /// at `now_ms`, and takes its unread mark away.
    ///
    /// Returns `false`, changing nothing, when the run has ended or has another
    /// owner. All of it is one transaction, so an engine that takes the run over
    /// meanwhile never loses the messages of its own agent.
    ///
    /// # Errors
    ///
    /// Returns an error if the transaction fails; nothing has changed then.
    pub fn restart_scheduled_run_session(
        &self,
        id: &str,
        token: &str,
        now_ms: i64,
        session_id: &str,
    ) -> Result<bool> {
        let mut conn = lock_conn!(self)?;
        let tx = conn.transaction_with_behavior(TransactionBehavior::Immediate)?;
        if !heartbeat_on(&tx, id, token, now_ms, false)? {
            return Ok(false);
        }
        tx.execute(
            "UPDATE sessions SET unread = 0 WHERE id = ?1",
            params![session_id],
        )?;
        Self::delete_messages_tx(&tx, session_id)?;
        tx.commit()?;
        Ok(true)
    }

    /// Ends run `id` now with `outcome`, an optional `detail` and a reference
    /// to its output.
    ///
    /// Returns `false`, changing nothing, when the run has already ended or
    /// `token` does not own it.
    ///
    /// # Errors
    ///
    /// Returns an error if the update fails.
    pub fn finish_scheduled_run(
        &self,
        id: &str,
        token: &str,
        outcome: RunOutcome,
        detail: Option<&str>,
        output_ref: Option<&str>,
    ) -> Result<bool> {
        let conn = lock_conn!(self)?;
        let changed = conn.execute(
            "UPDATE scheduled_runs SET ended_at = ?3, outcome = ?4, detail = ?5, \
             output_ref = ?6 WHERE id = ?1 AND owner = ?2 AND ended_at IS NULL",
            params![
                id,
                token,
                Utc::now().to_rfc3339(),
                outcome.as_str(),
                detail,
                output_ref
            ],
        )?;
        Ok(changed > 0)
    }

    /// Ends as failed every run of another owner, suspended ones too, whose
    /// heartbeat is older than `owner.stale_before_ms`. Returns how many.
    ///
    /// A run that is linked to a workflow run is left to
    /// [`Self::settle_job_run`]: that one has a heartbeat of its own, and none
    /// while an approval waits.
    ///
    /// # Errors
    ///
    /// Returns an error if the update fails or `owner.now_ms` is not a time.
    pub fn interrupt_stale_scheduled_runs(&self, owner: RunOwner<'_>) -> Result<usize> {
        let ended_at = DateTime::from_timestamp_millis(owner.now_ms)
            .ok_or_else(|| anyhow::anyhow!("time out of range: {} ms", owner.now_ms))?
            .to_rfc3339();
        let conn = lock_conn!(self)?;
        let changed = conn.execute(
            "UPDATE scheduled_runs SET ended_at = ?1, outcome = ?2, detail = ?3 \
             WHERE ended_at IS NULL AND workflow_run_id IS NULL \
             AND owner <> ?4 AND heartbeat_ms < ?5",
            params![
                ended_at,
                RunOutcome::Error.as_str(),
                INTERRUPTED_DETAIL,
                owner.token,
                owner.stale_before_ms
            ],
        )?;
        Ok(changed)
    }

    /// Whether a run of the job is live in `directory`, as seen by `owner`
    /// (see the module documentation; `directory` does not count for a job of
    /// the app).
    ///
    /// # Errors
    ///
    /// Returns an error if the query fails.
    pub fn has_live_scheduled_run(
        &self,
        source: JobSource,
        job_id: &str,
        directory: &str,
        owner: RunOwner<'_>,
    ) -> Result<bool> {
        let hold = self.holding_run(source, job_id, directory, owner)?;
        Ok(hold.is_some())
    }

    /// What holds back the next start of the job in `directory`, as seen by
    /// `owner`; `None` when nothing does. As [`Self::has_live_scheduled_run`],
    /// with the state of that run.
    ///
    /// # Errors
    ///
    /// Returns an error if the query fails.
    pub fn holding_run(
        &self,
        source: JobSource,
        job_id: &str,
        directory: &str,
        owner: RunOwner<'_>,
    ) -> Result<Option<Hold>> {
        let conn = lock_conn_read!(self)?;
        Ok(hold_on(&conn, source, job_id, directory, owner)?)
    }

    /// The `limit` most recently started runs of a job, over all folders,
    /// newest first.
    ///
    /// # Errors
    ///
    /// Returns an error if the query fails.
    pub fn list_scheduled_runs(
        &self,
        source: JobSource,
        job_id: &str,
        limit: usize,
    ) -> Result<Vec<ScheduledRun>> {
        self.newest_runs("job_id = ?2", source, job_id, limit)
    }

    /// [`Self::list_scheduled_runs`] of a config job, whose id is matched in
    /// any ASCII letter case, as the ids of config jobs are.
    ///
    /// # Errors
    ///
    /// Returns an error if the query fails.
    pub fn list_config_runs_any_case(
        &self,
        job_id: &str,
        limit: usize,
    ) -> Result<Vec<ScheduledRun>> {
        self.newest_runs(job_is(JobSource::Config), JobSource::Config, job_id, limit)
    }

    /// The `limit` newest runs of `source` whose job id, as `?2`, meets the SQL
    /// condition `job`, newest first.
    fn newest_runs(
        &self,
        job: &'static str,
        source: JobSource,
        job_id: &str,
        limit: usize,
    ) -> Result<Vec<ScheduledRun>> {
        let conn = lock_conn_read!(self)?;
        let mut stmt = conn.prepare_cached(&format!(
            "SELECT {RUN_COLUMNS} FROM scheduled_runs WHERE source = ?1 AND {job} \
             ORDER BY started_at DESC, rowid DESC LIMIT ?3"
        ))?;
        let limit = i64::try_from(limit).unwrap_or(i64::MAX);
        let runs = stmt
            .query_map(params![source.as_str(), job_id, limit], run_from_row)?
            .collect::<rusqlite::Result<Vec<_>>>()?;
        Ok(runs)
    }

    /// When the newest run of a job, over all folders, started; `None` when it
    /// has none. Skipped runs do not count. The id of a config job is matched in
    /// any ASCII letter case, as in [`Self::list_config_runs_any_case`].
    ///
    /// # Errors
    ///
    /// Returns an error if the query fails.
    pub fn last_scheduled_start(
        &self,
        source: JobSource,
        job_id: &str,
    ) -> Result<Option<DateTime<Utc>>> {
        let job = job_is(source);
        let conn = lock_conn_read!(self)?;
        let mut stmt = conn.prepare_cached(&format!(
            "SELECT started_at FROM scheduled_runs WHERE source = ?1 AND {job} \
             AND outcome IS NOT ?3 ORDER BY started_at DESC LIMIT 1"
        ))?;
        let skipped = RunOutcome::Skipped.as_str();
        let started = stmt
            .query_row(params![source.as_str(), job_id, skipped], |row| {
                time_column(row, "started_at")
            })
            .optional()?;
        Ok(started.flatten())
    }

    /// The `limit` most recently started runs of all jobs, or of those of
    /// `source`, newest first.
    ///
    /// # Errors
    ///
    /// Returns an error if the query fails.
    pub fn list_recent_runs(
        &self,
        source: Option<JobSource>,
        limit: usize,
    ) -> Result<Vec<ScheduledRun>> {
        let conn = lock_conn_read!(self)?;
        let limit = i64::try_from(limit).unwrap_or(i64::MAX);
        // Two texts: a filter that also allows "any source" keeps SQLite from
        // using an index for the source.
        let runs = match source {
            Some(source) => conn
                .prepare_cached(&format!(
                    "SELECT {RUN_COLUMNS} FROM scheduled_runs WHERE source = ?1 \
                     ORDER BY started_at DESC, rowid DESC LIMIT ?2"
                ))?
                .query_map(params![source.as_str(), limit], run_from_row)?
                .collect::<rusqlite::Result<Vec<_>>>()?,
            None => conn
                .prepare_cached(&format!(
                    "SELECT {RUN_COLUMNS} FROM scheduled_runs \
                     ORDER BY started_at DESC, rowid DESC LIMIT ?1"
                ))?
                .query_map(params![limit], run_from_row)?
                .collect::<rusqlite::Result<Vec<_>>>()?,
        };
        Ok(runs)
    }

    /// One run by its id.
    ///
    /// # Errors
    ///
    /// Returns an error if the query fails.
    pub fn get_scheduled_run(&self, id: &str) -> Result<Option<ScheduledRun>> {
        let conn = lock_conn_read!(self)?;
        let run = conn
            .query_row(
                &format!("SELECT {RUN_COLUMNS} FROM scheduled_runs WHERE id = ?1"),
                params![id],
                run_from_row,
            )
            .optional()?;
        Ok(run)
    }

    /// Deletes the ended runs of a job that are not among its `keep` newest
    /// over all folders. Returns how many were deleted.
    ///
    /// A run whose workflow run has not ended is kept as well. It may still hold
    /// back the next start, and an interrupted one does so again once a person
    /// resumes it, which nobody could tell without this row.
    ///
    /// # Errors
    ///
    /// Returns an error if the delete fails.
    pub fn prune_scheduled_runs(
        &self,
        source: JobSource,
        job_id: &str,
        keep: usize,
    ) -> Result<usize> {
        let conn = lock_conn!(self)?;
        let keep = i64::try_from(keep).unwrap_or(i64::MAX);
        let job = job_is(source);
        let deleted = conn.execute(
            &format!(
                "DELETE FROM scheduled_runs WHERE source = ?1 AND {job} \
                 AND ended_at IS NOT NULL \
                 AND NOT EXISTS (SELECT 1 FROM workflow_runs w \
                     WHERE w.id = scheduled_runs.workflow_run_id \
                     AND w.status IN ('running', 'waiting')) \
                 AND id NOT IN \
                 (SELECT id FROM scheduled_runs WHERE source = ?1 AND {job} \
                  ORDER BY started_at DESC, rowid DESC LIMIT ?3)"
            ),
            params![source.as_str(), job_id, keep],
        )?;
        Ok(deleted)
    }
}

/// [`Storage::heartbeat_scheduled_run`] on `conn`, which may be a transaction.
fn heartbeat_on(
    conn: &Connection,
    id: &str,
    token: &str,
    now_ms: i64,
    suspended: bool,
) -> rusqlite::Result<bool> {
    let changed = conn.execute(
        "UPDATE scheduled_runs SET heartbeat_ms = ?3, suspended = ?4 \
         WHERE id = ?1 AND owner = ?2 AND ended_at IS NULL",
        params![id, token, now_ms, suspended],
    )?;
    Ok(changed > 0)
}

/// Records what the claim of a due time led to: the run itself, or a skipped
/// one while another holds it back.
///
/// `one_shot_due` is the claimed due time of a one-shot, as stored. A one-shot
/// is claimed again at every tick until the live run ends, and one skipped row
/// since that time is enough to say why it waits.
pub(super) fn record_claimed_run(
    conn: &Connection,
    run: &ScheduledRun,
    one_shot_due: Option<&str>,
    owner: RunOwner<'_>,
) -> rusqlite::Result<ClaimOutcome> {
    let Some(hold) = hold_on(conn, run.source, &run.job_id, &run.directory, owner)? else {
        insert_start(conn, run, owner)?;
        return Ok(ClaimOutcome::Started);
    };
    let recorded: bool = match one_shot_due {
        Some(since) => conn.query_row(
            &format!(
                "SELECT EXISTS(SELECT 1 FROM scheduled_runs \
                 WHERE source = ?1 AND {} AND directory = ?3 \
                 AND outcome = ?4 AND started_at >= ?5)",
                job_is(run.source)
            ),
            params![
                run.source.as_str(),
                run.job_id,
                run.directory,
                RunOutcome::Skipped.as_str(),
                since
            ],
            |row| row.get(0),
        )?,
        None => false,
    };
    if !recorded {
        insert_skipped(conn, run, hold, owner)?;
    }
    Ok(ClaimOutcome::Skipped)
}

/// What holds back the next start of the job in `directory`, as seen by
/// `owner` (see the module documentation). A run that runs goes before one that
/// waits, and that before a suspended one.
///
/// A linked run is judged by its workflow run alone: its own heartbeat may go
/// on after that was interrupted, and stops while an approval waits.
fn hold_on(
    conn: &Connection,
    source: JobSource,
    job_id: &str,
    directory: &str,
    owner: RunOwner<'_>,
) -> rusqlite::Result<Option<Hold>> {
    let one_session = has_one_session(source);
    let hold: Option<i64> = conn.query_row(
        &format!(
            "SELECT MIN(CASE \
                 WHEN r.workflow_run_id IS NOT NULL THEN \
                     CASE {standing} WHEN 'running' THEN 0 WHEN 'waiting' THEN 1 \
                         WHEN 'waiting_for_answer' THEN 2 END \
                 WHEN r.ended_at IS NULL AND (r.owner = ?6 OR r.heartbeat_ms >= ?7) \
                     AND (r.workflow IS NOT NULL \
                          OR (r.trigger IN (?4, ?5) AND (?8 OR r.suspended = 0))) \
                     THEN r.suspended * 3 \
             END) \
             FROM scheduled_runs r LEFT JOIN workflow_runs w ON w.id = r.workflow_run_id \
             WHERE r.source = ?1 AND {job} AND (?8 OR r.directory = ?3)",
            standing = standing_sql("?9", "?7"),
            job = job_is(source)
        ),
        params![
            source.as_str(),
            job_id,
            directory,
            RunTrigger::Schedule.as_str(),
            RunTrigger::Manual.as_str(),
            owner.token,
            owner.stale_before_ms,
            one_session,
            owner.now_ms
        ],
        |row| row.get(0),
    )?;
    Ok(hold.map(|rank| match rank {
        0 => Hold::Running,
        1 => Hold::Waiting,
        2 => Hold::WaitingForAnswer,
        _ => Hold::Suspended,
    }))
}

/// Records `run` as skipped because of `hold`.
fn insert_skipped(
    conn: &Connection,
    run: &ScheduledRun,
    hold: Hold,
    owner: RunOwner<'_>,
) -> rusqlite::Result<()> {
    let detail = match hold {
        Hold::Running => SKIPPED_DETAIL,
        Hold::Suspended => SUSPENDED_DETAIL,
        Hold::Waiting => WAITING_DETAIL,
        Hold::WaitingForAnswer => ANSWER_DETAIL,
    };
    let skipped = ScheduledRun {
        ended_at: Some(run.started_at),
        outcome: Some(RunOutcome::Skipped),
        detail: Some(detail.to_string()),
        ..run.clone()
    };
    insert_run(conn, &skipped, owner)
}

/// Records the start of `run`, and takes the interrupted workflow runs of its job
/// from their owners, in the folders that [`hold_on`] looks at.
///
/// Their job runs stay open: settling closes them, and tells their end.
fn insert_start(
    conn: &Connection,
    run: &ScheduledRun,
    owner: RunOwner<'_>,
) -> rusqlite::Result<()> {
    let any_folder = has_one_session(run.source);
    let interrupted = conn
        .prepare_cached(&format!(
            "SELECT w.id FROM scheduled_runs r JOIN workflow_runs w ON w.id = r.workflow_run_id \
             WHERE r.source = ?1 AND {job} AND (?4 OR r.directory = ?3) \
             AND w.owner IS NOT NULL AND {standing} = 'interrupted'",
            job = job_is(run.source),
            standing = standing_sql("?5", "?6")
        ))?
        .query_map(
            params![
                run.source.as_str(),
                run.job_id,
                run.directory,
                any_folder,
                owner.now_ms,
                owner.stale_before_ms
            ],
            |row| row.get(0),
        )?
        .collect::<rusqlite::Result<Vec<String>>>()?;
    for id in &interrupted {
        take_from_owner(conn, id)?;
    }
    insert_run(conn, run, owner)
}

/// Inserts `run`, owned by `owner` with a heartbeat of now.
fn insert_run(conn: &Connection, run: &ScheduledRun, owner: RunOwner<'_>) -> rusqlite::Result<()> {
    conn.execute(
        "INSERT INTO scheduled_runs \
         (id, source, job_id, directory, trigger, started_at, ended_at, outcome, backend, \
          output_ref, session_id, detail, owner, heartbeat_ms, suspended, workflow, \
          workflow_run_id) \
         VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10, ?11, ?12, ?13, ?14, ?15, ?16, ?17)",
        params![
            run.id,
            run.source.as_str(),
            run.job_id,
            run.directory,
            run.trigger.as_str(),
            run.started_at.to_rfc3339(),
            run.ended_at.map(|at| at.to_rfc3339()),
            run.outcome.map(RunOutcome::as_str),
            run.backend,
            run.output_ref,
            run.session_id,
            run.detail,
            owner.token,
            owner.now_ms,
            run.suspended,
            run.workflow,
            run.workflow_run_id,
        ],
    )?;
    Ok(())
}

/// Reads a stored RFC 3339 time; `None` for SQL `NULL`.
pub(super) fn time_column(row: &Row<'_>, column: &str) -> rusqlite::Result<Option<DateTime<Utc>>> {
    let stored: Option<String> = row.get(column)?;
    stored
        .map(|text| {
            DateTime::parse_from_rfc3339(&text)
                .map(|at| at.with_timezone(&Utc))
                .map_err(|e| {
                    rusqlite::Error::FromSqlConversionFailure(
                        0,
                        rusqlite::types::Type::Text,
                        Box::new(e),
                    )
                })
        })
        .transpose()
}

/// Reads a stored RFC 3339 time from a column that may not be `NULL`.
pub(super) fn required_time(row: &Row<'_>, column: &str) -> rusqlite::Result<DateTime<Utc>> {
    time_column(row, column)?.ok_or_else(|| {
        rusqlite::Error::InvalidColumnType(0, column.to_string(), rusqlite::types::Type::Null)
    })
}

/// Maps a row of `scheduled_timers`.
fn timer_from_row(row: &Row<'_>) -> rusqlite::Result<ScheduledTimer> {
    Ok(ScheduledTimer {
        id: row.get("id")?,
        directory: row.get("directory")?,
        schedule: row.get("schedule")?,
        next_due: required_time(row, "next_due")?,
        done: row.get("done")?,
        last_fired: time_column(row, "last_fired")?,
    })
}

/// Maps a row selected as [`RUN_COLUMNS`].
pub(super) fn run_from_row(row: &Row<'_>) -> rusqlite::Result<ScheduledRun> {
    let source: String = row.get("source")?;
    let trigger: String = row.get("trigger")?;
    let outcome: Option<String> = row.get("outcome")?;
    Ok(ScheduledRun {
        id: row.get("id")?,
        source: JobSource::from_label(&source),
        job_id: row.get("job_id")?,
        directory: row.get("directory")?,
        trigger: RunTrigger::from_label(&trigger),
        started_at: required_time(row, "started_at")?,
        ended_at: time_column(row, "ended_at")?,
        outcome: outcome.as_deref().map(RunOutcome::from_label),
        backend: row.get("backend")?,
        output_ref: row.get("output_ref")?,
        session_id: row.get("session_id")?,
        detail: row.get("detail")?,
        suspended: row.get("suspended")?,
        workflow: row.get("workflow")?,
        workflow_run_id: row.get("workflow_run_id")?,
        standing: None,
    })
}

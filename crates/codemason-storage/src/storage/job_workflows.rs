//! The runs of scheduled jobs that run a workflow: the link from the run of a
//! job to its workflow run, how that one stands, and settling, which closes the
//! run of the job when the workflow run is over.
//!
//! A workflow run can wait for days and be answered by another process, so the
//! run of the job follows what is stored about it, not the process that started
//! it. How it stands is decided in one place, [`standing_sql`]. Whoever writes
//! something that depends on it reads it in the same `IMMEDIATE` transaction.
//!
//! Depends on `rusqlite`, `chrono`, the connections of [`Storage`] and the
//! tables of the `scheduled` and `workflow_runs` modules.

use anyhow::Result;
use chrono::{DateTime, Utc};
use codemason_types::sanitize::redact_secrets;
use codemason_types::strutil::short_prefix;
use codemason_types::{JobSource, RunOutcome, RunStanding, ScheduledRun, WaitKind};
use rusqlite::{Connection, OptionalExtension, TransactionBehavior, params};

use super::Storage;
use super::scheduled::{RUN_COLUMNS, RunOwner, run_from_row};
use super::workflow_runs::{
    NewWorkflowRun, insert_run_on, interrupt_steps, is_form_sql, wait_kind,
};

/// How long after its last answer a parked run still counts as running. For a
/// moment nothing waits and nobody runs it: the process that took the answer has
/// yet to take the run.
const TAKE_UP_MS: i64 = 60_000;

/// A step that waits for a person, by its id and the attempt that asks.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct WaitingStep {
    /// Step id in the workflow.
    pub step: String,
    /// Attempt number, from 1.
    pub attempt: u32,
    /// What it waits for.
    pub kind: WaitKind,
}

/// An approval that waits in a run that a job started.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct JobApproval {
    /// Where the job is defined.
    pub source: JobSource,
    /// The job.
    pub job_id: String,
    /// Name of the workflow.
    pub workflow: String,
    /// Id of the workflow run.
    pub workflow_run: String,
    /// Folder the workflow run works in.
    pub folder: String,
    /// The approval.
    pub step: WaitingStep,
}

/// How [`Storage::settle_job_run`] treats a run.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct SettleRule<'a> {
    /// Who settles, and when.
    pub at: RunOwner<'a>,
    /// Mark the approvals that wait as announced, and return the new ones. Only
    /// for a process that then announces them.
    pub announce: bool,
    /// Leave the run open when its workflow run ended, or was last heard of,
    /// later than this. An interrupted run that `at` started itself is closed all
    /// the same.
    pub ended_before_ms: Option<i64>,
}

/// What settling the run of a job led to.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Settled {
    /// The run stays open.
    Open {
        /// The approvals that the caller must announce now.
        announce: Vec<WaitingStep>,
    },
    /// This call closed the run; as it is stored now.
    Closed(Box<ScheduledRun>),
    /// There is no such open run with a workflow run. Another process may have
    /// closed it.
    Unchanged,
}

/// The SQL expression for how the workflow run `w` stands: `running`,
/// `waiting` (for an approval, at least), `waiting_for_answer` (only for forms),
/// `interrupted` or its final status.
///
/// # Arguments
///
/// * `now_ms`, `stale_before_ms` - the placeholders of those two fields of a
///   [`RunOwner`].
pub(super) fn standing_sql(now_ms: &str, stale_before_ms: &str) -> String {
    let is_form = is_form_sql("w", "s");
    format!(
        "CASE \
         WHEN w.status IN ('completed', 'failed', 'cancelled') THEN w.status \
         WHEN w.status = 'running' AND w.owner IS NOT NULL \
             AND w.heartbeat_ms >= {stale_before_ms} THEN 'running' \
         WHEN w.status = 'waiting' AND EXISTS (SELECT 1 FROM workflow_steps s \
             WHERE s.run_id = w.id AND s.status = 'waiting' AND NOT {is_form}) THEN 'waiting' \
         WHEN w.status = 'waiting' AND EXISTS (SELECT 1 FROM workflow_steps \
             WHERE run_id = w.id AND status = 'waiting') THEN 'waiting_for_answer' \
         WHEN w.status = 'waiting' AND {now_ms} - (SELECT MAX(ended_ms) \
             FROM workflow_steps WHERE run_id = w.id) < {TAKE_UP_MS} THEN 'running' \
         ELSE 'interrupted' END"
    )
}

/// Reads a value of [`standing_sql`].
fn standing_from(value: &str) -> RunStanding {
    match value {
        "running" => RunStanding::Running,
        "waiting" => RunStanding::Waiting,
        "waiting_for_answer" => RunStanding::WaitingForAnswer,
        "completed" => RunStanding::Ended(RunOutcome::Success),
        "failed" => RunStanding::Ended(RunOutcome::Error),
        "cancelled" => RunStanding::Ended(RunOutcome::Cancelled),
        _ => RunStanding::Interrupted,
    }
}

/// What settling needs to know of an open run and its workflow run.
struct OpenRun {
    workflow_run: String,
    announced: String,
    standing: RunStanding,
    reason: Option<String>,
    ended_ms: Option<i64>,
    /// Whether the engine that settles also started the run of the job.
    is_own: bool,
    /// When it ended, or a runner or an answer was last seen.
    last_seen_ms: i64,
}

impl Storage {
    /// Creates the workflow run that the run `job_run` of a job starts, in state
    /// `running` and owned by `workflow_owner`, and links it and its session to
    /// `job_run`.
    ///
    /// Returns `false`, storing nothing, when `job_run` has ended, already has a
    /// workflow run or is not owned by `job_owner`. One transaction, so there is
    /// never a workflow run of a job that nobody follows.
    ///
    /// # Errors
    ///
    /// Returns an error if the transaction fails, for example on a duplicate id.
    pub fn insert_job_workflow_run(
        &self,
        run: &NewWorkflowRun,
        workflow_owner: &str,
        job_run: &str,
        job_owner: &str,
        now_ms: i64,
    ) -> Result<bool> {
        let mut conn = lock_conn!(self)?;
        let tx = conn.transaction_with_behavior(TransactionBehavior::Immediate)?;
        let linked = tx.execute(
            "UPDATE scheduled_runs SET workflow_run_id = ?3, session_id = ?4 \
             WHERE id = ?1 AND owner = ?2 AND ended_at IS NULL AND workflow_run_id IS NULL",
            params![job_run, job_owner, run.id, run.run_session_id],
        )? > 0;
        if linked {
            insert_run_on(&tx, run, workflow_owner, now_ms, true)?;
            tx.commit()?;
        }
        Ok(linked)
    }

    /// Takes the workflow run of the open run `job_run` from its runner, for the
    /// engine `job_owner` that failed after [`Self::insert_job_workflow_run`] and
    /// does not know whether a runner started. The workflow run then counts as
    /// interrupted at once, and a runner that did start finds it lost.
    ///
    /// Returns the id of the workflow run; `None`, changing nothing, when there is
    /// none or `job_owner` does not own `job_run`. One that waits or has ended is
    /// returned unchanged.
    ///
    /// # Errors
    ///
    /// Returns an error if the transaction fails.
    pub fn release_job_workflow_run(
        &self,
        job_run: &str,
        job_owner: &str,
    ) -> Result<Option<String>> {
        let mut conn = lock_conn!(self)?;
        let tx = conn.transaction_with_behavior(TransactionBehavior::Immediate)?;
        let linked: Option<String> = tx
            .query_row(
                "SELECT workflow_run_id FROM scheduled_runs WHERE id = ?1 AND owner = ?2 \
                 AND ended_at IS NULL AND workflow_run_id IS NOT NULL",
                params![job_run, job_owner],
                |row| row.get(0),
            )
            .optional()?;
        if let Some(id) = &linked {
            let released = tx.execute(
                "UPDATE workflow_runs SET owner = NULL WHERE id = ?1 AND owner IS NOT NULL",
                params![id],
            )? > 0;
            if released {
                interrupt_steps(&tx, id)?;
            }
        }
        tx.commit()?;
        Ok(linked)
    }

    /// How the workflow run `workflow_run` stands, as seen by `at`; `None` if
    /// there is no such run.
    ///
    /// # Errors
    ///
    /// Returns an error if the query fails.
    pub fn run_standing(
        &self,
        workflow_run: &str,
        at: RunOwner<'_>,
    ) -> Result<Option<RunStanding>> {
        let conn = lock_conn_read!(self)?;
        let standing: Option<String> = conn
            .query_row(
                &format!(
                    "SELECT {} FROM workflow_runs w WHERE w.id = ?1",
                    standing_sql("?2", "?3")
                ),
                params![workflow_run, at.now_ms, at.stale_before_ms],
                |row| row.get(0),
            )
            .optional()?;
        Ok(standing.as_deref().map(standing_from))
    }

    /// The runs of jobs that are open and have a workflow run, the oldest first:
    /// those to settle.
    ///
    /// # Errors
    ///
    /// Returns an error if the query fails.
    pub fn open_job_workflow_runs(&self) -> Result<Vec<ScheduledRun>> {
        let conn = lock_conn_read!(self)?;
        let mut stmt = conn.prepare_cached(&format!(
            "SELECT {RUN_COLUMNS} FROM scheduled_runs \
             WHERE ended_at IS NULL AND workflow_run_id IS NOT NULL ORDER BY started_at, rowid"
        ))?;
        let runs = stmt
            .query_map([], run_from_row)?
            .collect::<rusqlite::Result<Vec<_>>>()?;
        Ok(runs)
    }

    /// Compares the open run `run` of a job with its workflow run, and closes it
    /// when that one has ended or was interrupted.
    ///
    /// Closing an interrupted run also takes the workflow run from its owner, so
    /// a runner that only slept finds it lost and stops, and a person can resume
    /// it at once. All of it is one transaction: of several processes that
    /// settle a run, one gets [`Settled::Closed`], and each approval is returned
    /// once.
    ///
    /// # Errors
    ///
    /// Returns an error if the transaction fails or a stored value cannot be
    /// read; nothing has changed then.
    pub fn settle_job_run(&self, run: &str, rule: &SettleRule<'_>) -> Result<Settled> {
        let mut conn = lock_conn!(self)?;
        let tx = conn.transaction_with_behavior(TransactionBehavior::Immediate)?;
        let Some(open) = open_run(&tx, run, rule.at)? else {
            return Ok(Settled::Unchanged);
        };
        let (outcome, ended_ms, detail) = match open.standing {
            RunStanding::Running | RunStanding::Waiting | RunStanding::WaitingForAnswer => {
                let announce = if rule.announce {
                    mark_announced(&tx, run, &open)?
                } else {
                    Vec::new()
                };
                tx.commit()?;
                return Ok(Settled::Open { announce });
            }
            RunStanding::Interrupted => {
                let short = short_prefix(&open.workflow_run, 8);
                let detail =
                    format!("interrupted: continue it with `cdmn workflow resume {short}`");
                (RunOutcome::Error, rule.at.now_ms, Some(detail))
            }
            RunStanding::Ended(outcome) => {
                let ended_ms = open.ended_ms.unwrap_or(rule.at.now_ms);
                // It can quote a command or a server. Every reader takes it from
                // the run of the job, so none has to think of this.
                let detail = open.reason.as_deref().map(redact_secrets);
                (outcome, ended_ms, detail)
            }
        };
        let is_own_interrupted = open.is_own && open.standing == RunStanding::Interrupted;
        if !is_own_interrupted
            && rule
                .ended_before_ms
                .is_some_and(|limit| open.last_seen_ms > limit)
        {
            let announce = Vec::new();
            return Ok(Settled::Open { announce });
        }
        if open.standing == RunStanding::Interrupted {
            take_from_owner(&tx, &open.workflow_run)?;
        }
        let ended_at = DateTime::<Utc>::from_timestamp_millis(ended_ms)
            .ok_or_else(|| anyhow::anyhow!("time out of range: {ended_ms} ms"))?
            .to_rfc3339();
        let closed = tx.query_row(
            &format!(
                "UPDATE scheduled_runs SET ended_at = ?2, outcome = ?3, detail = ?4 \
                 WHERE id = ?1 RETURNING {RUN_COLUMNS}"
            ),
            params![run, ended_at, outcome.as_str(), detail],
            run_from_row,
        )?;
        tx.commit()?;
        Ok(Settled::Closed(Box::new(closed)))
    }

    /// Every approval that waits in a workflow run that a job started, the
    /// longest wait first, also when the run of the job was closed.
    ///
    /// # Errors
    ///
    /// Returns an error if the query fails.
    pub fn waiting_job_approvals(&self) -> Result<Vec<JobApproval>> {
        let conn = lock_conn_read!(self)?;
        let mut stmt = conn.prepare_cached(&format!(
            "SELECT r.source, r.job_id, w.name, w.id AS run_id, w.working_dir, s.step, s.attempt, \
             {} AS is_form \
             FROM workflow_steps s JOIN workflow_runs w ON w.id = s.run_id \
             JOIN scheduled_runs r ON r.workflow_run_id = w.id \
             WHERE s.status = 'waiting' ORDER BY s.started_ms, s.rowid",
            is_form_sql("w", "s")
        ))?;
        let approvals = stmt
            .query_map([], |row| {
                let source: String = row.get("source")?;
                Ok(JobApproval {
                    source: JobSource::from_label(&source),
                    job_id: row.get("job_id")?,
                    workflow: row.get("name")?,
                    workflow_run: row.get("run_id")?,
                    folder: row.get("working_dir")?,
                    step: WaitingStep {
                        step: row.get("step")?,
                        attempt: row.get("attempt")?,
                        kind: wait_kind(row.get("is_form")?),
                    },
                })
            })?
            .collect::<rusqlite::Result<Vec<_>>>()?;
        Ok(approvals)
    }

    /// The folder of the workflow run that `session` belongs to: the one whose
    /// own session is `session` or above it. `None` unless a job started that run.
    ///
    /// Permission rules depend on the answer, so unlike [`Self::root_session_id`]
    /// it has no limit of depth, beyond which a session would count as another.
    ///
    /// # Errors
    ///
    /// Returns an error if the query fails.
    pub fn job_folder_of_session(&self, session: &str) -> Result<Option<String>> {
        let conn = lock_conn_read!(self)?;
        // UNION drops repeated ids, so it also ends on a cycle. CROSS JOIN keeps
        // the order: the few sessions first, each looked up in the index.
        let folder = conn
            .prepare_cached(
                "WITH RECURSIVE up(id) AS ( \
                     SELECT ?1 \
                     UNION SELECT s.parent_id FROM up JOIN sessions s ON s.id = up.id \
                     WHERE s.parent_id IS NOT NULL) \
                 SELECT w.working_dir FROM up CROSS JOIN workflow_runs w \
                 ON w.run_session_id = up.id WHERE w.from_job = 1 LIMIT 1",
            )?
            .query_row(params![session], |row| row.get(0))
            .optional()?;
        Ok(folder)
    }

    /// The sessions of the workflow runs that jobs started in project
    /// `project_id`, ended ones included. With them [`Self::running_job`] finds
    /// an unfinished run of a config job, too.
    ///
    /// # Errors
    ///
    /// Returns an error if the query fails.
    pub fn job_workflow_sessions_of_project(&self, project_id: &str) -> Result<Vec<String>> {
        let conn = lock_conn_read!(self)?;
        Ok(job_workflow_sessions_on(&conn, project_id)?)
    }
}

/// See [`Storage::job_workflow_sessions_of_project`].
pub(super) fn job_workflow_sessions_on(
    conn: &Connection,
    project_id: &str,
) -> rusqlite::Result<Vec<String>> {
    let mut stmt = conn.prepare_cached(
        "SELECT s.id FROM workflow_runs w JOIN sessions s ON s.id = w.run_session_id \
         WHERE w.from_job = 1 AND s.project_id = ?1",
    )?;
    stmt.query_map(params![project_id], |row| row.get(0))?
        .collect()
}

/// Takes the interrupted workflow run `id` from its owner: a runner that only
/// slept then finds it lost and stops.
pub(super) fn take_from_owner(conn: &Connection, id: &str) -> rusqlite::Result<()> {
    conn.execute(
        "UPDATE workflow_runs SET owner = NULL WHERE id = ?1",
        params![id],
    )?;
    interrupt_steps(conn, id)
}

/// The run `run` of a job as seen by `at`, if it is open and has a workflow run.
fn open_run(conn: &Connection, run: &str, at: RunOwner<'_>) -> rusqlite::Result<Option<OpenRun>> {
    conn.query_row(
        &format!(
            "SELECT w.id, r.announced, r.owner IS ?4 AS is_own, {} AS standing, \
             w.reason, w.ended_ms, \
             COALESCE(w.ended_ms, MAX(w.heartbeat_ms, COALESCE((SELECT MAX(ended_ms) \
                 FROM workflow_steps WHERE run_id = w.id), 0))) AS last_seen_ms \
             FROM scheduled_runs r JOIN workflow_runs w ON w.id = r.workflow_run_id \
             WHERE r.id = ?1 AND r.ended_at IS NULL",
            standing_sql("?2", "?3")
        ),
        params![run, at.now_ms, at.stale_before_ms, at.token],
        |row| {
            let standing: String = row.get("standing")?;
            Ok(OpenRun {
                workflow_run: row.get("id")?,
                announced: row.get("announced")?,
                standing: standing_from(&standing),
                reason: row.get("reason")?,
                ended_ms: row.get("ended_ms")?,
                is_own: row.get("is_own")?,
                last_seen_ms: row.get("last_seen_ms")?,
            })
        },
    )
    .optional()
}

/// Marks every approval of `open` that waits as announced, and returns those
/// that were not. One that was answered needs no mark any more: when its step
/// asks again, that is another attempt.
fn mark_announced(conn: &Connection, run: &str, open: &OpenRun) -> Result<Vec<WaitingStep>> {
    let announced: Vec<(String, u32)> = serde_json::from_str(&open.announced)?;
    let waiting = conn
        .prepare_cached(&format!(
            "SELECT s.step, s.attempt, {} \
             FROM workflow_steps s JOIN workflow_runs w ON w.id = s.run_id \
             WHERE s.run_id = ?1 AND s.status = 'waiting' ORDER BY s.started_ms, s.rowid",
            is_form_sql("w", "s")
        ))?
        .query_map(params![open.workflow_run], |row| {
            Ok(((row.get(0)?, row.get(1)?), wait_kind(row.get(2)?)))
        })?
        .collect::<rusqlite::Result<Vec<((String, u32), WaitKind)>>>()?;
    let keys: Vec<&(String, u32)> = waiting.iter().map(|(key, _)| key).collect();
    if keys.iter().all(|it| announced.contains(it)) {
        return Ok(Vec::new());
    }
    conn.execute(
        "UPDATE scheduled_runs SET announced = ?2 WHERE id = ?1",
        params![run, serde_json::to_string(&keys)?],
    )?;
    Ok(waiting
        .into_iter()
        .filter(|(key, _)| !announced.contains(key))
        .map(|((step, attempt), kind)| WaitingStep {
            step,
            attempt,
            kind,
        })
        .collect())
}

//! The parts of a workflow step: one row for each item of a For each step, and for
//! the leader and each teammate and task of a Team step.
//!
//! The parts belong to one attempt of the step. They are written by the runner
//! that owns the run, which every write checks, as for the steps themselves in
//! [`super::workflow_runs`]. Depends on `rusqlite`; items and exits are plain
//! text here.

use anyhow::Result;
use rusqlite::types::{FromSql, FromSqlResult, ValueRef};
use rusqlite::{Connection, OptionalExtension, Row, TransactionBehavior, params};

use super::Storage;
use super::workflow_runs::unknown_status;

/// Names one part.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct WorkflowPart<'a> {
    /// The run.
    pub run_id: &'a str,
    /// Step id in the workflow.
    pub step: &'a str,
    /// Attempt of the step.
    pub attempt: u32,
    /// Place of the part in the step, from 1.
    pub number: u32,
}

/// A stored part.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct WorkflowPartRow {
    /// The run.
    pub run_id: String,
    /// Step id in the workflow.
    pub step: String,
    /// Attempt of the step.
    pub attempt: u32,
    /// Place of the part in the step, from 1.
    pub number: u32,
    /// The item, as JSON.
    pub item: String,
    /// Where the part stands.
    pub status: WorkflowPartStatus,
    /// The exit it finished with.
    pub exit: Option<String>,
    /// All that it wrote; left out where many parts are listed.
    pub output: Option<String>,
    /// Why it finished that way, if a reason was given.
    pub reason: Option<String>,
    /// The session it runs in.
    pub session_id: Option<String>,
    /// When it started.
    pub started_ms: Option<i64>,
    /// When it finished or was cancelled.
    pub ended_ms: Option<i64>,
}

/// Where a part stands.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum WorkflowPartStatus {
    /// It has not started.
    Pending,
    /// The owner of the run is running it.
    Running,
    /// It has an exit.
    Finished,
    /// The owner disappeared while running it.
    Interrupted,
    /// The run ended before it finished.
    Cancelled,
}

impl WorkflowPartStatus {
    /// The stored spelling.
    #[must_use]
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::Pending => "pending",
            Self::Running => "running",
            Self::Finished => "finished",
            Self::Interrupted => "interrupted",
            Self::Cancelled => "cancelled",
        }
    }
}

impl FromSql for WorkflowPartStatus {
    fn column_result(value: ValueRef<'_>) -> FromSqlResult<Self> {
        match value.as_str()? {
            "pending" => Ok(Self::Pending),
            "running" => Ok(Self::Running),
            "finished" => Ok(Self::Finished),
            "interrupted" => Ok(Self::Interrupted),
            "cancelled" => Ok(Self::Cancelled),
            other => Err(unknown_status("part", other)),
        }
    }
}

/// What a part is set to by [`Storage::set_workflow_parts`].
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PartState {
    /// Place of the part in the step, from 1.
    pub number: u32,
    /// What the part is, as JSON.
    pub item: String,
    /// Where the part stands.
    pub status: WorkflowPartStatus,
    /// The exit it finished with.
    pub exit: Option<String>,
    /// All that it wrote.
    pub output: Option<String>,
    /// Why it stands there, if a reason is known.
    pub reason: Option<String>,
    /// The session it runs in.
    pub session_id: Option<String>,
}

/// Whether one more agent may start.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum AgentStart {
    /// It may, and is counted.
    Taken,
    /// The run has started as many as it may.
    LimitReached,
    /// The caller does not own the run.
    NotOwner,
}

/// Columns of [`part_from_row`] beside `output`.
const COLUMNS: &str = "run_id, step, attempt, number, item, status, exit, reason, session_id, \
     started_ms, ended_ms";

/// Holds when `?1` is a run that `?2` owns.
const OWNED: &str = "EXISTS (SELECT 1 FROM workflow_runs WHERE id = ?1 AND owner = ?2)";

/// Picks the part `?3`, `?4`, `?5` of run `?1`.
const PART: &str = "run_id = ?1 AND step = ?3 AND attempt = ?4 AND number = ?5";

impl Storage {
    /// Stores the list of a step that just began, `items` as JSON in their order.
    ///
    /// Returns `false`, changing nothing, when `owner` does not own the run.
    ///
    /// # Errors
    ///
    /// Returns an error if the transaction fails, for example because the
    /// attempt has a list.
    pub fn add_workflow_parts(
        &self,
        run_id: &str,
        owner: &str,
        step: &str,
        attempt: u32,
        items: &[String],
    ) -> Result<bool> {
        let mut conn = lock_conn!(self)?;
        let tx = conn.transaction_with_behavior(TransactionBehavior::Immediate)?;
        if !is_owner(&tx, run_id, owner)? {
            return Ok(false);
        }
        {
            let mut insert = tx.prepare_cached(
                "INSERT INTO workflow_step_parts (run_id, step, attempt, number, item, status) \
                 VALUES (?1, ?2, ?3, ?4, ?5, 'pending')",
            )?;
            for (number, item) in (1_u32..).zip(items) {
                insert.execute(params![run_id, step, attempt, number, item])?;
            }
        }
        tx.commit()?;
        Ok(true)
    }

    /// Takes over the parts of the last attempt before `attempt` that has any, when
    /// that one and all since were interrupted: the app can be closed again before a
    /// resumed step has taken them over. Finished parts keep their result; the others
    /// can start again.
    ///
    /// Returns the parts without their outputs, or `None`, changing nothing, when
    /// there are none to take over or `owner` does not own the run.
    ///
    /// # Errors
    ///
    /// Returns an error if the transaction fails.
    pub fn adopt_workflow_parts(
        &self,
        run_id: &str,
        owner: &str,
        step: &str,
        attempt: u32,
    ) -> Result<Option<Vec<WorkflowPartRow>>> {
        let mut conn = lock_conn!(self)?;
        let tx = conn.transaction_with_behavior(TransactionBehavior::Immediate)?;
        let from: Option<u32> = tx.query_row(
            "SELECT MAX(attempt) FROM workflow_step_parts \
             WHERE run_id = ?1 AND step = ?2 AND attempt < ?3",
            params![run_id, step, attempt],
            |row| row.get(0),
        )?;
        let Some(from) = from else {
            return Ok(None);
        };
        let moved = tx.execute(
            &format!(
                "UPDATE workflow_step_parts SET attempt = ?4 \
                 WHERE run_id = ?1 AND step = ?3 AND attempt = ?5 AND {OWNED} \
                 AND NOT EXISTS (SELECT 1 FROM workflow_steps WHERE run_id = ?1 AND step = ?3 \
                                 AND attempt >= ?5 AND attempt < ?4 AND status <> 'interrupted')"
            ),
            params![run_id, owner, step, attempt, from],
        )?;
        if moved == 0 {
            return Ok(None);
        }
        tx.execute(
            "UPDATE workflow_step_parts SET status = 'pending', session_id = NULL, \
             started_ms = NULL, ended_ms = NULL \
             WHERE run_id = ?1 AND step = ?2 AND attempt = ?3 AND status <> 'finished'",
            params![run_id, step, attempt],
        )?;
        let parts = tx
            .prepare(&format!(
                "SELECT {COLUMNS}, NULL AS output FROM workflow_step_parts \
                 WHERE run_id = ?1 AND step = ?2 AND attempt = ?3 ORDER BY number"
            ))?
            .query_map(params![run_id, step, attempt], part_from_row)?
            .collect::<rusqlite::Result<Vec<_>>>()?;
        tx.commit()?;
        Ok(Some(parts))
    }

    /// Records that a pending part starts. With `is_agent` it counts as one of
    /// the agent starts of the run.
    ///
    /// Returns `false`, changing nothing, when `owner` does not own the run or
    /// the part is not pending.
    ///
    /// # Errors
    ///
    /// Returns an error if the transaction fails.
    pub fn start_workflow_part(
        &self,
        part: &WorkflowPart<'_>,
        owner: &str,
        is_agent: bool,
        now_ms: i64,
    ) -> Result<bool> {
        let mut conn = lock_conn!(self)?;
        let tx = conn.transaction_with_behavior(TransactionBehavior::Immediate)?;
        let started = tx.execute(
            &format!(
                "UPDATE workflow_step_parts SET status = 'running', started_ms = ?6 \
                 WHERE {PART} AND status = 'pending' AND {OWNED}"
            ),
            params![
                part.run_id,
                owner,
                part.step,
                part.attempt,
                part.number,
                now_ms
            ],
        )? > 0;
        if started {
            tx.execute(
                "UPDATE workflow_runs SET agent_starts = agent_starts + ?2 WHERE id = ?1",
                params![part.run_id, i64::from(is_agent)],
            )?;
        }
        tx.commit()?;
        Ok(started)
    }

    /// Records the session a part runs in.
    ///
    /// Returns `false` when `owner` does not own the run or there is no such part.
    ///
    /// # Errors
    ///
    /// Returns an error if the update fails.
    pub fn set_workflow_part_session(
        &self,
        part: &WorkflowPart<'_>,
        owner: &str,
        session_id: &str,
    ) -> Result<bool> {
        let conn = lock_conn!(self)?;
        let changed = conn.execute(
            &format!("UPDATE workflow_step_parts SET session_id = ?6 WHERE {PART} AND {OWNED}"),
            params![
                part.run_id,
                owner,
                part.step,
                part.attempt,
                part.number,
                session_id
            ],
        )?;
        Ok(changed > 0)
    }

    /// Records the result of a running part.
    ///
    /// Returns `false`, changing nothing, when `owner` does not own the run or the
    /// part is not running.
    ///
    /// # Errors
    ///
    /// Returns an error if the update fails.
    pub fn finish_workflow_part(
        &self,
        part: &WorkflowPart<'_>,
        owner: &str,
        exit: &str,
        output: &str,
        reason: Option<&str>,
        now_ms: i64,
    ) -> Result<bool> {
        let conn = lock_conn!(self)?;
        let changed = conn.execute(
            &format!(
                "UPDATE workflow_step_parts SET status = 'finished', exit = ?6, output = ?7, \
                 reason = ?8, ended_ms = ?9 WHERE {PART} AND status = 'running' AND {OWNED}"
            ),
            params![
                part.run_id,
                owner,
                part.step,
                part.attempt,
                part.number,
                exit,
                output,
                reason,
                now_ms
            ],
        )?;
        Ok(changed > 0)
    }

    /// Sets parts of a step to what they are now, for a step whose parts the runner
    /// only watches. A new number adds a part; one that is left out stays.
    ///
    /// A part keeps the time it first ran. It has an end while it is finished,
    /// interrupted or cancelled.
    ///
    /// Returns `false`, changing nothing, when `owner` does not own the run.
    ///
    /// # Errors
    ///
    /// Returns an error if the transaction fails.
    pub fn set_workflow_parts(
        &self,
        run_id: &str,
        owner: &str,
        step: &str,
        attempt: u32,
        parts: &[PartState],
        now_ms: i64,
    ) -> Result<bool> {
        let mut conn = lock_conn!(self)?;
        let tx = conn.transaction_with_behavior(TransactionBehavior::Immediate)?;
        if !is_owner(&tx, run_id, owner)? {
            return Ok(false);
        }
        {
            let mut set = tx.prepare_cached(
                "INSERT INTO workflow_step_parts (run_id, step, attempt, number, item, status, \
                  exit, output, reason, session_id, started_ms, ended_ms) \
                 VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10, ?11, ?12) \
                 ON CONFLICT (run_id, step, attempt, number) DO UPDATE SET \
                  item = excluded.item, status = excluded.status, exit = excluded.exit, \
                  output = excluded.output, reason = excluded.reason, \
                  session_id = excluded.session_id, \
                  started_ms = COALESCE(started_ms, excluded.started_ms), \
                  ended_ms = CASE WHEN excluded.ended_ms IS NULL THEN NULL \
                             ELSE COALESCE(ended_ms, excluded.ended_ms) END",
            )?;
            for part in parts {
                let (has_started, has_ended) = match part.status {
                    WorkflowPartStatus::Pending => (false, false),
                    WorkflowPartStatus::Running => (true, false),
                    WorkflowPartStatus::Finished | WorkflowPartStatus::Interrupted => (true, true),
                    WorkflowPartStatus::Cancelled => (false, true),
                };
                set.execute(params![
                    run_id,
                    step,
                    attempt,
                    part.number,
                    part.item,
                    part.status.as_str(),
                    part.exit,
                    part.output,
                    part.reason,
                    part.session_id,
                    has_started.then_some(now_ms),
                    has_ended.then_some(now_ms),
                ])?;
            }
        }
        tx.commit()?;
        Ok(true)
    }

    /// Counts one more agent start of a run, if it has not reached `limit`.
    ///
    /// Several callers can ask at once; the last start is given to one of them.
    ///
    /// # Errors
    ///
    /// Returns an error if the update or the query fails.
    pub fn take_agent_start(&self, run_id: &str, owner: &str, limit: u32) -> Result<AgentStart> {
        let conn = lock_conn!(self)?;
        let taken = conn.execute(
            "UPDATE workflow_runs SET agent_starts = agent_starts + 1 \
             WHERE id = ?1 AND owner = ?2 AND agent_starts < ?3",
            params![run_id, owner, limit],
        )? > 0;
        Ok(if taken {
            AgentStart::Taken
        } else if is_owner(&conn, run_id, owner)? {
            AgentStart::LimitReached
        } else {
            AgentStart::NotOwner
        })
    }

    /// Every part of a run by step, attempt and number, without the outputs.
    ///
    /// # Errors
    ///
    /// Returns an error if the query fails.
    pub fn workflow_parts(&self, run_id: &str) -> Result<Vec<WorkflowPartRow>> {
        let conn = lock_conn_read!(self)?;
        let mut stmt = conn.prepare_cached(&format!(
            "SELECT {COLUMNS}, NULL AS output FROM workflow_step_parts \
             WHERE run_id = ?1 ORDER BY step, attempt, number"
        ))?;
        let rows = stmt.query_map(params![run_id], part_from_row)?;
        Ok(rows.collect::<rusqlite::Result<Vec<_>>>()?)
    }

    /// The parts of one attempt of a step with their outputs, by number.
    ///
    /// # Errors
    ///
    /// Returns an error if the query fails.
    pub fn workflow_part_results(
        &self,
        run_id: &str,
        step: &str,
        attempt: u32,
    ) -> Result<Vec<WorkflowPartRow>> {
        let conn = lock_conn_read!(self)?;
        let mut stmt = conn.prepare_cached(&format!(
            "SELECT {COLUMNS}, output FROM workflow_step_parts \
             WHERE run_id = ?1 AND step = ?2 AND attempt = ?3 ORDER BY number"
        ))?;
        let rows = stmt.query_map(params![run_id, step, attempt], part_from_row)?;
        Ok(rows.collect::<rusqlite::Result<Vec<_>>>()?)
    }

    /// The output of one part; `None` when it has none or does not exist.
    ///
    /// # Errors
    ///
    /// Returns an error if the query fails.
    pub fn workflow_part_output(&self, part: &WorkflowPart<'_>) -> Result<Option<String>> {
        let conn = lock_conn_read!(self)?;
        let output: Option<Option<String>> = conn
            .query_row(
                "SELECT output FROM workflow_step_parts \
                 WHERE run_id = ?1 AND step = ?2 AND attempt = ?3 AND number = ?4",
                params![part.run_id, part.step, part.attempt, part.number],
                |row| row.get(0),
            )
            .optional()?;
        Ok(output.flatten())
    }
}

/// Marks the parts that were running as `interrupted`: their runner is gone.
pub(super) fn interrupt_parts(conn: &Connection, run_id: &str) -> rusqlite::Result<()> {
    conn.execute(
        "UPDATE workflow_step_parts SET status = 'interrupted' \
         WHERE run_id = ?1 AND status = 'running'",
        params![run_id],
    )?;
    Ok(())
}

/// Marks the parts without a result as `cancelled`: the run is over.
pub(super) fn cancel_parts(conn: &Connection, run_id: &str, now_ms: i64) -> rusqlite::Result<()> {
    conn.execute(
        "UPDATE workflow_step_parts SET status = 'cancelled', ended_ms = ?2 \
         WHERE run_id = ?1 AND status <> 'finished'",
        params![run_id, now_ms],
    )?;
    Ok(())
}

fn is_owner(conn: &Connection, run_id: &str, owner: &str) -> rusqlite::Result<bool> {
    conn.query_row(&format!("SELECT {OWNED}"), params![run_id, owner], |row| {
        row.get(0)
    })
}

/// Maps a row with [`COLUMNS`] and `output`.
fn part_from_row(row: &Row<'_>) -> rusqlite::Result<WorkflowPartRow> {
    Ok(WorkflowPartRow {
        run_id: row.get("run_id")?,
        step: row.get("step")?,
        attempt: row.get("attempt")?,
        number: row.get("number")?,
        item: row.get("item")?,
        status: row.get("status")?,
        exit: row.get("exit")?,
        output: row.get("output")?,
        reason: row.get("reason")?,
        session_id: row.get("session_id")?,
        started_ms: row.get("started_ms")?,
        ended_ms: row.get("ended_ms")?,
    })
}

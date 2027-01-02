//! Workflow run records: which process owns a run, and what each step did.
//!
//! One runner advances a run and proves it with the owner token it stored when
//! it created or claimed the run; every write it makes checks that token in the
//! same transaction. Only decisions and cancel requests, which come from other
//! processes, are written without it. Ending or parking a run clears the token,
//! so a runner that lost its run can record nothing more.
//!
//! Times are epoch milliseconds given by the caller. Depends on `rusqlite` and
//! the connections of [`Storage`]; exits are plain text here.

use anyhow::{Result, bail, ensure};
use rusqlite::types::{FromSql, FromSqlError, FromSqlResult, ValueRef};
use rusqlite::{Connection, OptionalExtension, Row, TransactionBehavior, params};

use super::Storage;
use super::workflow_parts::{cancel_parts, interrupt_parts};
use codemason_types::WaitKind;

/// What a new workflow run is created from.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct NewWorkflowRun {
    /// Unique run id.
    pub id: String,
    /// Workflow name.
    pub name: String,
    /// Copy of the workflow text, so editing the file never changes the run.
    pub source: String,
    /// The input values, as JSON.
    pub inputs_json: String,
    /// The team blueprints of its Team steps, as JSON; `None` without such a step.
    pub blueprints_json: Option<String>,
    /// Folder the steps run in.
    pub working_dir: String,
    /// The run's own session, parent of the step sessions.
    pub run_session_id: String,
    /// Session the run was started from, if any.
    pub starter_session_id: Option<String>,
}

/// A stored workflow run.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct WorkflowRunRow {
    /// Unique run id.
    pub id: String,
    /// Workflow name.
    pub name: String,
    /// Copy of the workflow text the run was started with.
    pub source: String,
    /// The input values, as JSON.
    pub inputs_json: String,
    /// The team blueprints of its Team steps, as JSON; `None` without such a step.
    pub blueprints_json: Option<String>,
    /// Folder the steps run in.
    pub working_dir: String,
    /// The run's own session, parent of the step sessions.
    pub run_session_id: String,
    /// Session the run was started from, if any.
    pub starter_session_id: Option<String>,
    /// Where the run stands.
    pub status: WorkflowRunStatus,
    /// Why the run ended, if a reason was given.
    pub reason: Option<String>,
    /// Someone asked the owner to cancel the run.
    pub cancel_requested: bool,
    /// Token of the runner that owns the run; `None` when parked or ended.
    pub owner: Option<String>,
    /// When the owner last reported being alive.
    pub heartbeat_ms: i64,
    /// Active time reported by the run's owners.
    pub active_ms: i64,
    /// Agents started so far, over all attempts: steps, items and teammates.
    pub agent_starts: u32,
    /// When the run was created.
    pub started_ms: i64,
    /// When the run ended.
    pub ended_ms: Option<i64>,
    /// A scheduled job started the run.
    pub from_job: bool,
}

/// What a list of runs needs of one run, without the stored texts.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct WorkflowRunHead {
    /// Unique run id.
    pub id: String,
    /// Workflow name.
    pub name: String,
    /// Folder the steps run in.
    pub working_dir: String,
    /// Where the run stands.
    pub status: WorkflowRunStatus,
    /// Token of the runner that owns the run; `None` when parked or ended.
    pub owner: Option<String>,
    /// When the owner last reported being alive.
    pub heartbeat_ms: i64,
    /// When the run was created.
    pub started_ms: i64,
    /// Whether an approval still waits for a decision.
    pub has_waiting_step: bool,
}

/// A run with an approval or a form that waits for a person.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct WaitingWorkflowRun {
    /// Unique run id.
    pub id: String,
    /// The run's own session, parent of the step sessions.
    pub run_session_id: String,
    /// Session the run was started from, if any.
    pub starter_session_id: Option<String>,
    /// Since when the step waits that has waited longest.
    pub waiting_since_ms: i64,
    /// What it waits for: an approval when at least one waits.
    pub kind: WaitKind,
}

/// The SQL expression for whether the step `s` of the run `w` is a form, as 0 or 1.
/// It is read from the run's own copy of the workflow. Of a copy that cannot be read
/// nothing is a form.
///
/// # Arguments
///
/// * `w`, `s` - the names of the two tables in the statement.
pub(super) fn is_form_sql(w: &str, s: &str) -> String {
    // The cases keep `json_extract` from a text that is no JSON, which is an error.
    format!(
        "CASE WHEN json_valid({w}.source) THEN \
         COALESCE(json_extract({w}.source, '$.steps.\"' || {s}.step || '\".type') = 'ask', 0) \
         ELSE 0 END"
    )
}

/// The kind of a step, from the value of [`is_form_sql`].
pub(super) const fn wait_kind(is_form: bool) -> WaitKind {
    if is_form {
        WaitKind::Answer
    } else {
        WaitKind::Approval
    }
}

/// Where a workflow run stands.
///
/// A run whose owner died still reads [`Self::Running`]; its old heartbeat is
/// what tells it apart.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum WorkflowRunStatus {
    /// A runner owns the run.
    Running,
    /// Parked: only approvals remain and no runner owns the run.
    Waiting,
    /// Ended successfully.
    Completed,
    /// Ended by a failure.
    Failed,
    /// Ended by a cancel request.
    Cancelled,
}

impl WorkflowRunStatus {
    /// The stored spelling.
    #[must_use]
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::Running => "running",
            Self::Waiting => "waiting",
            Self::Completed => "completed",
            Self::Failed => "failed",
            Self::Cancelled => "cancelled",
        }
    }

    /// True when the run is over and can never continue.
    #[must_use]
    pub const fn is_final(self) -> bool {
        match self {
            Self::Running | Self::Waiting => false,
            Self::Completed | Self::Failed | Self::Cancelled => true,
        }
    }
}

impl FromSql for WorkflowRunStatus {
    fn column_result(value: ValueRef<'_>) -> FromSqlResult<Self> {
        match value.as_str()? {
            "running" => Ok(Self::Running),
            "waiting" => Ok(Self::Waiting),
            "completed" => Ok(Self::Completed),
            "failed" => Ok(Self::Failed),
            "cancelled" => Ok(Self::Cancelled),
            other => Err(unknown_status("run", other)),
        }
    }
}

/// One attempt of one step of a run.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct WorkflowStepRow {
    /// The run the step belongs to.
    pub run_id: String,
    /// Step id in the workflow.
    pub step: String,
    /// Attempt number, from 1.
    pub attempt: u32,
    /// Where the attempt stands.
    pub status: WorkflowStepStatus,
    /// The exit it finished with.
    pub exit: Option<String>,
    /// What it produced; for an approval, the person's note.
    pub output: Option<String>,
    /// Why it finished that way, if a reason was given.
    pub reason: Option<String>,
    /// Session the step ran in, if it was an agent.
    pub session_id: Option<String>,
    /// Place among the finished steps of the run, from 1.
    pub finish_order: Option<i64>,
    /// When the attempt started.
    pub started_ms: i64,
    /// When it finished or was cancelled. An interrupted attempt has none,
    /// because nobody saw it stop.
    pub ended_ms: Option<i64>,
}

/// Where one attempt of a step stands.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum WorkflowStepStatus {
    /// Its owner is running it.
    Running,
    /// An approval that nobody has decided yet.
    Waiting,
    /// It has an exit.
    Finished,
    /// Its owner disappeared while running it.
    Interrupted,
    /// The run ended before it finished.
    Cancelled,
}

impl WorkflowStepStatus {
    /// The stored spelling.
    #[must_use]
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::Running => "running",
            Self::Waiting => "waiting",
            Self::Finished => "finished",
            Self::Interrupted => "interrupted",
            Self::Cancelled => "cancelled",
        }
    }
}

impl FromSql for WorkflowStepStatus {
    fn column_result(value: ValueRef<'_>) -> FromSqlResult<Self> {
        match value.as_str()? {
            "running" => Ok(Self::Running),
            "waiting" => Ok(Self::Waiting),
            "finished" => Ok(Self::Finished),
            "interrupted" => Ok(Self::Interrupted),
            "cancelled" => Ok(Self::Cancelled),
            other => Err(unknown_status("step", other)),
        }
    }
}

/// What the owner of a run learns from its heartbeat.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Heartbeat {
    /// Someone asked to cancel the run.
    pub cancel_requested: bool,
    /// Total active time, including what this heartbeat added.
    pub active_ms: i64,
}

/// What happened to a person's decision on an approval.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum DecideOutcome {
    /// The decision is stored.
    Recorded,
    /// The step is not waiting for one: unknown, not an approval, or decided.
    NotWaiting,
    /// The run is already over.
    RunEnded,
}

/// What happened to a request to cancel a run.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum CancelOutcome {
    /// A live runner owns the run and will cancel it.
    Requested,
    /// No live runner owned the run, so it is cancelled now.
    Cancelled,
    /// The run was already over.
    AlreadyEnded,
}

/// Column list for [`run_from_row`].
const RUN_COLUMNS: &str = "id, name, source, inputs_json, blueprints_json, working_dir, run_session_id, \
     starter_session_id, status, reason, cancel_requested, owner, heartbeat_ms, active_ms, \
     agent_starts, started_ms, ended_ms, from_job";

/// Column list for [`step_from_row`].
const STEP_COLUMNS: &str = "run_id, step, attempt, status, exit, output, reason, session_id, \
     finish_order, started_ms, ended_ms";

impl Storage {
    /// Creates a run in state `running`, owned by `owner`.
    ///
    /// # Errors
    ///
    /// Returns an error if the insert fails, for example on a duplicate id.
    pub fn insert_workflow_run(
        &self,
        run: &NewWorkflowRun,
        owner: &str,
        now_ms: i64,
    ) -> Result<()> {
        let conn = lock_conn!(self)?;
        insert_run_on(&conn, run, owner, now_ms, false)?;
        Ok(())
    }

    /// Makes `owner` the owner of a run that has none, or whose owner's last
    /// heartbeat is older than `stale_before_ms`.
    ///
    /// The run becomes `running`. Steps the previous owner left running become
    /// `interrupted`; approvals keep waiting.
    ///
    /// Returns the highest finish order of the run at that moment, 0 when no
    /// step has finished: what gets a higher one finished under this owner.
    /// Returns `None`, changing nothing, when the run has a live owner, has
    /// ended or does not exist.
    ///
    /// # Errors
    ///
    /// Returns an error if the transaction fails.
    pub fn claim_workflow_run(
        &self,
        id: &str,
        owner: &str,
        now_ms: i64,
        stale_before_ms: i64,
    ) -> Result<Option<i64>> {
        let mut conn = lock_conn!(self)?;
        let tx = conn.transaction_with_behavior(TransactionBehavior::Immediate)?;
        let claimed = tx.execute(
            "UPDATE workflow_runs SET status = 'running', owner = ?2, heartbeat_ms = ?3 \
             WHERE id = ?1 AND status IN ('running', 'waiting') \
             AND (owner IS NULL OR heartbeat_ms < ?4)",
            params![id, owner, now_ms, stale_before_ms],
        )? > 0;
        if !claimed {
            return Ok(None);
        }
        interrupt_steps(&tx, id)?;
        let last_order = tx.query_row(
            "SELECT COALESCE(MAX(finish_order), 0) FROM workflow_steps WHERE run_id = ?1",
            params![id],
            |row| row.get(0),
        )?;
        tx.commit()?;
        Ok(Some(last_order))
    }

    /// Takes a run away from `owner` without ending it, so that anyone can claim
    /// it at once. Steps that were running become `interrupted`; approvals keep
    /// waiting.
    ///
    /// Returns `false`, changing nothing, when `owner` does not own the run: it
    /// has ended, is parked or belongs to someone else.
    ///
    /// # Errors
    ///
    /// Returns an error if the transaction fails.
    pub fn release_workflow_run(&self, id: &str, owner: &str) -> Result<bool> {
        let mut conn = lock_conn!(self)?;
        let tx = conn.transaction_with_behavior(TransactionBehavior::Immediate)?;
        let released = tx.execute(
            "UPDATE workflow_runs SET owner = NULL WHERE id = ?1 AND owner = ?2",
            params![id, owner],
        )? > 0;
        if released {
            interrupt_steps(&tx, id)?;
        }
        tx.commit()?;
        Ok(released)
    }

    /// Records that `owner` is alive and adds `add_active_ms` to the run's
    /// active time.
    ///
    /// Returns `None` when `owner` no longer owns the run.
    ///
    /// # Errors
    ///
    /// Returns an error if the transaction fails.
    pub fn heartbeat_workflow_run(
        &self,
        id: &str,
        owner: &str,
        now_ms: i64,
        add_active_ms: i64,
    ) -> Result<Option<Heartbeat>> {
        let mut conn = lock_conn!(self)?;
        let tx = conn.transaction_with_behavior(TransactionBehavior::Immediate)?;
        tx.execute(
            "UPDATE workflow_runs SET heartbeat_ms = ?3, active_ms = active_ms + ?4 \
             WHERE id = ?1 AND owner = ?2",
            params![id, owner, now_ms, add_active_ms],
        )?;
        let beat = tx
            .query_row(
                "SELECT cancel_requested, active_ms FROM workflow_runs \
                 WHERE id = ?1 AND owner = ?2",
                params![id, owner],
                |row| {
                    Ok(Heartbeat {
                        cancel_requested: row.get(0)?,
                        active_ms: row.get(1)?,
                    })
                },
            )
            .optional()?;
        tx.commit()?;
        Ok(beat)
    }

    /// Records that the run `id` is alive at `now_ms`, if `owner` owns it, for a
    /// process that knows this without a word of the runner. Unlike
    /// [`Self::heartbeat_workflow_run`] it never moves the heartbeat back.
    ///
    /// # Errors
    ///
    /// Returns an error if the update fails.
    pub fn keep_workflow_run_alive(&self, id: &str, owner: &str, now_ms: i64) -> Result<()> {
        let conn = lock_conn!(self)?;
        conn.execute(
            "UPDATE workflow_runs SET heartbeat_ms = ?3 \
             WHERE id = ?1 AND owner = ?2 AND heartbeat_ms < ?3",
            params![id, owner, now_ms],
        )?;
        Ok(())
    }

    /// Records a new attempt of `step` and returns its number.
    ///
    /// `status` is `Running`, or `Waiting` for an approval. `is_agent` counts
    /// the attempt as an agent start. Returns `None` when `owner` no longer
    /// owns the run.
    ///
    /// # Errors
    ///
    /// Returns an error for any other `status`, if an earlier attempt of the
    /// step still waits for a decision, or if the transaction fails.
    pub fn start_workflow_step(
        &self,
        id: &str,
        owner: &str,
        step: &str,
        status: WorkflowStepStatus,
        is_agent: bool,
        now_ms: i64,
    ) -> Result<Option<u32>> {
        match status {
            WorkflowStepStatus::Running | WorkflowStepStatus::Waiting => {}
            WorkflowStepStatus::Finished
            | WorkflowStepStatus::Interrupted
            | WorkflowStepStatus::Cancelled => {
                bail!("a workflow step cannot start as `{}`", status.as_str())
            }
        }
        let mut conn = lock_conn!(self)?;
        let tx = conn.transaction_with_behavior(TransactionBehavior::Immediate)?;
        let owned = tx.execute(
            "UPDATE workflow_runs SET agent_starts = agent_starts + ?3 \
             WHERE id = ?1 AND owner = ?2",
            params![id, owner, i64::from(is_agent)],
        )? > 0;
        if !owned {
            return Ok(None);
        }
        let (attempt, waiting): (u32, bool) = tx.query_row(
            "SELECT COALESCE(MAX(attempt), 0) + 1, COALESCE(MAX(status = 'waiting'), 0) \
             FROM workflow_steps WHERE run_id = ?1 AND step = ?2",
            params![id, step],
            |row| Ok((row.get(0)?, row.get(1)?)),
        )?;
        // A decision can name only the step, so two waiting attempts would leave
        // it unclear which one was approved.
        ensure!(
            !waiting,
            "workflow step '{step}' is already waiting for a decision"
        );
        tx.execute(
            "INSERT INTO workflow_steps (run_id, step, attempt, status, started_ms) \
             VALUES (?1, ?2, ?3, ?4, ?5)",
            params![id, step, attempt, status.as_str(), now_ms],
        )?;
        tx.commit()?;
        Ok(Some(attempt))
    }

    /// Records the session an attempt runs in.
    ///
    /// Returns `false` when `owner` no longer owns the run or there is no such
    /// attempt.
    ///
    /// # Errors
    ///
    /// Returns an error if the update fails.
    pub fn set_workflow_step_session(
        &self,
        id: &str,
        owner: &str,
        step: &str,
        attempt: u32,
        session_id: &str,
    ) -> Result<bool> {
        let conn = lock_conn!(self)?;
        let changed = conn.execute(
            "UPDATE workflow_steps SET session_id = ?5 \
             WHERE run_id = ?1 AND step = ?3 AND attempt = ?4 \
             AND EXISTS (SELECT 1 FROM workflow_runs WHERE id = ?1 AND owner = ?2)",
            params![id, owner, step, attempt, session_id],
        )?;
        Ok(changed > 0)
    }

    /// Records the result of a running attempt and gives it the next place in
    /// the run's finish order.
    ///
    /// Returns `false`, changing nothing, when `owner` no longer owns the run
    /// or the attempt is not running.
    ///
    /// # Errors
    ///
    /// Returns an error if the update fails.
    #[allow(clippy::too_many_arguments)]
    pub fn finish_workflow_step(
        &self,
        id: &str,
        owner: &str,
        step: &str,
        attempt: u32,
        exit: &str,
        output: &str,
        reason: Option<&str>,
        now_ms: i64,
    ) -> Result<bool> {
        let conn = lock_conn!(self)?;
        let changed = conn.execute(
            "UPDATE workflow_steps SET status = 'finished', exit = ?5, output = ?6, \
             reason = ?7, ended_ms = ?8, finish_order = \
              (SELECT COALESCE(MAX(finish_order), 0) + 1 FROM workflow_steps WHERE run_id = ?1) \
             WHERE run_id = ?1 AND step = ?3 AND attempt = ?4 AND status = 'running' \
             AND EXISTS (SELECT 1 FROM workflow_runs WHERE id = ?1 AND owner = ?2)",
            params![id, owner, step, attempt, exit, output, reason, now_ms],
        )?;
        Ok(changed > 0)
    }

    /// Records a person's decision on a waiting approval, with `note` as its
    /// output. Needs no owner token: it may come from any process.
    ///
    /// `attempt` is the attempt whose question the person saw. When another one
    /// waits by now, nothing changes and the result is
    /// [`DecideOutcome::NotWaiting`]. `None` decides whichever attempt waits.
    ///
    /// # Errors
    ///
    /// Returns an error if the run does not exist or the transaction fails.
    pub fn decide_workflow_step(
        &self,
        id: &str,
        step: &str,
        attempt: Option<u32>,
        exit: &str,
        note: &str,
        now_ms: i64,
    ) -> Result<DecideOutcome> {
        let mut conn = lock_conn!(self)?;
        let tx = conn.transaction_with_behavior(TransactionBehavior::Immediate)?;
        let status: Option<WorkflowRunStatus> = tx
            .query_row(
                "SELECT status FROM workflow_runs WHERE id = ?1",
                params![id],
                |row| row.get(0),
            )
            .optional()?;
        let Some(status) = status else {
            bail!("no workflow run `{id}`");
        };
        if status.is_final() {
            return Ok(DecideOutcome::RunEnded);
        }
        let changed = tx.execute(
            "UPDATE workflow_steps SET status = 'finished', exit = ?3, output = ?4, \
             ended_ms = ?5, finish_order = \
              (SELECT COALESCE(MAX(finish_order), 0) + 1 FROM workflow_steps WHERE run_id = ?1) \
             WHERE run_id = ?1 AND step = ?2 AND status = 'waiting' \
             AND attempt = COALESCE(?6, attempt)",
            params![id, step, exit, note, now_ms, attempt],
        )?;
        tx.commit()?;
        Ok(if changed > 0 {
            DecideOutcome::Recorded
        } else {
            DecideOutcome::NotWaiting
        })
    }

    /// The finished steps of a run after place `after_order`, in finish order.
    /// Pass 0 for all of them.
    ///
    /// # Errors
    ///
    /// Returns an error if the query fails.
    pub fn finished_workflow_steps(
        &self,
        id: &str,
        after_order: i64,
    ) -> Result<Vec<WorkflowStepRow>> {
        let conn = lock_conn_read!(self)?;
        let mut stmt = conn.prepare_cached(&format!(
            "SELECT {STEP_COLUMNS} FROM workflow_steps \
             WHERE run_id = ?1 AND finish_order > ?2 ORDER BY finish_order"
        ))?;
        let rows = stmt
            .query_map(params![id, after_order], step_from_row)?
            .collect::<rusqlite::Result<Vec<_>>>()?;
        Ok(rows)
    }

    /// Parks a run that only waits for approvals: it becomes `waiting` and has
    /// no owner.
    ///
    /// Returns `false`, changing nothing, when `owner` no longer owns the run,
    /// a step finished after place `seen_order`, or cancelling was requested.
    /// The check and the write are one statement, so a decision made at the
    /// same moment either stops the park or finds the run parked.
    ///
    /// # Errors
    ///
    /// Returns an error if the update fails.
    pub fn park_workflow_run(&self, id: &str, owner: &str, seen_order: i64) -> Result<bool> {
        let conn = lock_conn!(self)?;
        let changed = conn.execute(
            "UPDATE workflow_runs SET status = 'waiting', owner = NULL \
             WHERE id = ?1 AND owner = ?2 AND cancel_requested = 0 \
             AND NOT EXISTS (SELECT 1 FROM workflow_steps \
                             WHERE run_id = ?1 AND finish_order > ?3)",
            params![id, owner, seen_order],
        )?;
        Ok(changed > 0)
    }

    /// Ends a run with a final `status` and marks its unfinished steps
    /// `cancelled`.
    ///
    /// Returns `false`, changing nothing, when `owner` no longer owns the run.
    ///
    /// # Errors
    ///
    /// Returns an error if `status` is not final or the transaction fails.
    pub fn end_workflow_run(
        &self,
        id: &str,
        owner: &str,
        status: WorkflowRunStatus,
        reason: Option<&str>,
        now_ms: i64,
    ) -> Result<bool> {
        if !status.is_final() {
            bail!("a workflow run cannot end as `{}`", status.as_str());
        }
        let mut conn = lock_conn!(self)?;
        let tx = conn.transaction_with_behavior(TransactionBehavior::Immediate)?;
        let owned: bool = tx.query_row(
            "SELECT EXISTS(SELECT 1 FROM workflow_runs WHERE id = ?1 AND owner = ?2)",
            params![id, owner],
            |row| row.get(0),
        )?;
        if owned {
            end_run(&tx, id, status, reason, now_ms)?;
        }
        tx.commit()?;
        Ok(owned)
    }

    /// Asks for a run to be cancelled. Needs no owner token.
    ///
    /// A run that is parked, or whose owner's last heartbeat is older than
    /// `stale_before_ms`, has no one to act on the request and ends at once.
    ///
    /// # Errors
    ///
    /// Returns an error if the run does not exist or the transaction fails.
    pub fn request_workflow_cancel(
        &self,
        id: &str,
        now_ms: i64,
        stale_before_ms: i64,
    ) -> Result<CancelOutcome> {
        let mut conn = lock_conn!(self)?;
        let tx = conn.transaction_with_behavior(TransactionBehavior::Immediate)?;
        let found: Option<(WorkflowRunStatus, bool)> = tx
            .query_row(
                "SELECT status, owner IS NOT NULL AND heartbeat_ms >= ?2 \
                 FROM workflow_runs WHERE id = ?1",
                params![id, stale_before_ms],
                |row| Ok((row.get(0)?, row.get(1)?)),
            )
            .optional()?;
        let Some((status, live)) = found else {
            bail!("no workflow run `{id}`");
        };
        let outcome = if status.is_final() {
            CancelOutcome::AlreadyEnded
        } else if live {
            tx.execute(
                "UPDATE workflow_runs SET cancel_requested = 1 WHERE id = ?1",
                params![id],
            )?;
            CancelOutcome::Requested
        } else {
            end_run(&tx, id, WorkflowRunStatus::Cancelled, None, now_ms)?;
            CancelOutcome::Cancelled
        };
        tx.commit()?;
        Ok(outcome)
    }

    /// One run by its full id.
    ///
    /// # Errors
    ///
    /// Returns an error if the query fails.
    pub fn workflow_run(&self, id: &str) -> Result<Option<WorkflowRunRow>> {
        let conn = lock_conn_read!(self)?;
        let row = conn
            .query_row(
                &format!("SELECT {RUN_COLUMNS} FROM workflow_runs WHERE id = ?1"),
                params![id],
                run_from_row,
            )
            .optional()?;
        Ok(row)
    }

    /// The runs with a Team step that worked in one of `sessions`, which need not
    /// exist any more.
    ///
    /// # Errors
    ///
    /// Returns an error if the query fails.
    pub fn team_runs_of_sessions(&self, sessions: &[String]) -> Result<Vec<WorkflowRunRow>> {
        let conn = lock_conn_read!(self)?;
        let mut stmt = conn.prepare_cached(&format!(
            "SELECT {RUN_COLUMNS} FROM workflow_runs WHERE blueprints_json IS NOT NULL \
             AND run_session_id IN (SELECT value FROM json_each(?1))"
        ))?;
        let rows = stmt.query_map(params![serde_json::to_string(sessions)?], run_from_row)?;
        Ok(rows.collect::<rusqlite::Result<Vec<_>>>()?)
    }

    /// The `limit` most recently started runs, newest first.
    ///
    /// # Errors
    ///
    /// Returns an error if the query fails.
    pub fn workflow_runs(&self, limit: usize) -> Result<Vec<WorkflowRunRow>> {
        let conn = lock_conn_read!(self)?;
        let mut stmt = conn.prepare_cached(&format!(
            "SELECT {RUN_COLUMNS} FROM workflow_runs \
             ORDER BY started_ms DESC, rowid DESC LIMIT ?1"
        ))?;
        let limit = i64::try_from(limit).unwrap_or(i64::MAX);
        let rows = stmt
            .query_map(params![limit], run_from_row)?
            .collect::<rusqlite::Result<Vec<_>>>()?;
        Ok(rows)
    }

    /// The `limit` most recently started runs, newest first, of `folder`
    /// only when one is given. The folder is compared as stored.
    ///
    /// Leaves out the stored texts and step outputs, which can be large, for
    /// callers that list runs often.
    ///
    /// # Errors
    ///
    /// Returns an error if the query fails.
    pub fn workflow_run_heads(
        &self,
        folder: Option<&str>,
        limit: usize,
    ) -> Result<Vec<WorkflowRunHead>> {
        let conn = lock_conn_read!(self)?;
        let mut stmt = conn.prepare_cached(
            "SELECT id, name, working_dir, status, owner, heartbeat_ms, started_ms, \
             EXISTS (SELECT 1 FROM workflow_steps \
                     WHERE run_id = workflow_runs.id AND status = 'waiting') \
             AS has_waiting_step \
             FROM workflow_runs WHERE ?1 IS NULL OR working_dir = ?1 \
             ORDER BY started_ms DESC, rowid DESC LIMIT ?2",
        )?;
        let limit = i64::try_from(limit).unwrap_or(i64::MAX);
        let rows = stmt
            .query_map(params![folder, limit], head_from_row)?
            .collect::<rusqlite::Result<Vec<_>>>()?;
        Ok(rows)
    }

    /// Every run with an approval or a form that waits for a person, once, the longest
    /// wait first. A run that ends has none left.
    ///
    /// # Errors
    ///
    /// Returns an error if the query fails.
    pub fn waiting_workflow_runs(&self) -> Result<Vec<WaitingWorkflowRun>> {
        let conn = lock_conn_read!(self)?;
        let mut stmt = conn.prepare_cached(&format!(
            "SELECT r.id, r.run_session_id, r.starter_session_id, \
             MIN(s.started_ms) AS waiting_since_ms, MIN({}) AS is_form \
             FROM workflow_steps s JOIN workflow_runs r ON r.id = s.run_id \
             WHERE s.status = 'waiting' GROUP BY r.id ORDER BY waiting_since_ms, r.id",
            is_form_sql("r", "s")
        ))?;
        let rows = stmt
            .query_map([], |row| {
                Ok(WaitingWorkflowRun {
                    id: row.get("id")?,
                    run_session_id: row.get("run_session_id")?,
                    starter_session_id: row.get("starter_session_id")?,
                    waiting_since_ms: row.get("waiting_since_ms")?,
                    kind: wait_kind(row.get("is_form")?),
                })
            })?
            .collect::<rusqlite::Result<Vec<_>>>()?;
        Ok(rows)
    }

    /// The runs whose id starts with exactly `prefix`, newest first.
    ///
    /// # Errors
    ///
    /// Returns an error if the query fails.
    pub fn workflow_runs_by_prefix(&self, prefix: &str) -> Result<Vec<WorkflowRunRow>> {
        let conn = lock_conn_read!(self)?;
        // Not LIKE: `%` and `_` typed by a person must match only themselves.
        let mut stmt = conn.prepare_cached(&format!(
            "SELECT {RUN_COLUMNS} FROM workflow_runs \
             WHERE substr(id, 1, length(?1)) = ?1 ORDER BY started_ms DESC, rowid DESC"
        ))?;
        let rows = stmt
            .query_map(params![prefix], run_from_row)?
            .collect::<rusqlite::Result<Vec<_>>>()?;
        Ok(rows)
    }

    /// Every attempt of every step of a run, by start time, then attempt.
    ///
    /// # Errors
    ///
    /// Returns an error if the query fails.
    pub fn workflow_steps(&self, id: &str) -> Result<Vec<WorkflowStepRow>> {
        let conn = lock_conn_read!(self)?;
        let mut stmt = conn.prepare_cached(&format!(
            "SELECT {STEP_COLUMNS} FROM workflow_steps \
             WHERE run_id = ?1 ORDER BY started_ms, attempt, rowid"
        ))?;
        let rows = stmt
            .query_map(params![id], step_from_row)?
            .collect::<rusqlite::Result<Vec<_>>>()?;
        Ok(rows)
    }
}

/// [`Storage::insert_workflow_run`] on `conn`, which may be a transaction.
/// `from_job` records that a scheduled job starts the run.
pub(super) fn insert_run_on(
    conn: &Connection,
    run: &NewWorkflowRun,
    owner: &str,
    now_ms: i64,
    from_job: bool,
) -> rusqlite::Result<()> {
    conn.execute(
        "INSERT INTO workflow_runs \
         (id, name, source, inputs_json, working_dir, run_session_id, starter_session_id, \
          status, owner, heartbeat_ms, started_ms, from_job, blueprints_json) \
         VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, 'running', ?8, ?9, ?9, ?10, ?11)",
        params![
            run.id,
            run.name,
            run.source,
            run.inputs_json,
            run.working_dir,
            run.run_session_id,
            run.starter_session_id,
            owner,
            now_ms,
            from_job,
            run.blueprints_json,
        ],
    )?;
    Ok(())
}

/// Marks the steps and parts that were running as `interrupted`: their runner is
/// gone.
pub(super) fn interrupt_steps(conn: &Connection, id: &str) -> rusqlite::Result<()> {
    conn.execute(
        "UPDATE workflow_steps SET status = 'interrupted' \
         WHERE run_id = ?1 AND status = 'running'",
        params![id],
    )?;
    interrupt_parts(conn, id)
}

/// Ends a run inside the caller's transaction, which has checked that it may.
fn end_run(
    tx: &Connection,
    id: &str,
    status: WorkflowRunStatus,
    reason: Option<&str>,
    now_ms: i64,
) -> Result<()> {
    tx.execute(
        "UPDATE workflow_runs SET status = ?2, reason = ?3, ended_ms = ?4, owner = NULL \
         WHERE id = ?1",
        params![id, status.as_str(), reason, now_ms],
    )?;
    tx.execute(
        "UPDATE workflow_steps SET status = 'cancelled', ended_ms = ?2 \
         WHERE run_id = ?1 AND status IN ('running', 'waiting')",
        params![id, now_ms],
    )?;
    cancel_parts(tx, id, now_ms)?;
    Ok(())
}

/// The error for a stored status this version does not know.
pub(super) fn unknown_status(what: &str, stored: &str) -> FromSqlError {
    FromSqlError::Other(format!("unknown workflow {what} status `{stored}`").into())
}

/// Maps a row selected as [`RUN_COLUMNS`].
fn run_from_row(row: &Row<'_>) -> rusqlite::Result<WorkflowRunRow> {
    Ok(WorkflowRunRow {
        id: row.get("id")?,
        name: row.get("name")?,
        source: row.get("source")?,
        inputs_json: row.get("inputs_json")?,
        blueprints_json: row.get("blueprints_json")?,
        working_dir: row.get("working_dir")?,
        run_session_id: row.get("run_session_id")?,
        starter_session_id: row.get("starter_session_id")?,
        status: row.get("status")?,
        reason: row.get("reason")?,
        cancel_requested: row.get("cancel_requested")?,
        owner: row.get("owner")?,
        heartbeat_ms: row.get("heartbeat_ms")?,
        active_ms: row.get("active_ms")?,
        agent_starts: row.get("agent_starts")?,
        started_ms: row.get("started_ms")?,
        ended_ms: row.get("ended_ms")?,
        from_job: row.get("from_job")?,
    })
}

/// Maps a row of [`Storage::workflow_run_heads`].
fn head_from_row(row: &Row<'_>) -> rusqlite::Result<WorkflowRunHead> {
    Ok(WorkflowRunHead {
        id: row.get("id")?,
        name: row.get("name")?,
        working_dir: row.get("working_dir")?,
        status: row.get("status")?,
        owner: row.get("owner")?,
        heartbeat_ms: row.get("heartbeat_ms")?,
        started_ms: row.get("started_ms")?,
        has_waiting_step: row.get("has_waiting_step")?,
    })
}

/// Maps a row selected as [`STEP_COLUMNS`].
fn step_from_row(row: &Row<'_>) -> rusqlite::Result<WorkflowStepRow> {
    Ok(WorkflowStepRow {
        run_id: row.get("run_id")?,
        step: row.get("step")?,
        attempt: row.get("attempt")?,
        status: row.get("status")?,
        exit: row.get("exit")?,
        output: row.get("output")?,
        reason: row.get("reason")?,
        session_id: row.get("session_id")?,
        finish_order: row.get("finish_order")?,
        started_ms: row.get("started_ms")?,
        ended_ms: row.get("ended_ms")?,
    })
}

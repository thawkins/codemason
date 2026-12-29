//! The `/loop` runs that are not over, one per session: running or paused.
//!
//! Several codemason processes share the database, so a running loop has an
//! owner that reports with a heartbeat. Only the owner changes the row; once it
//! is silent for too long, any process may pause the loop. A paused loop has no
//! owner until one claims it. Depends on `rusqlite` and the connections of
//! [`Storage`].

use anyhow::Result;
use chrono::Utc;
use rusqlite::{Connection, OptionalExtension, Row, TransactionBehavior, params};

use super::{RunOwner, Storage};

/// Before the id of a session: the setting for [`Storage::answer_loop_offer`].
pub(super) const ANSWERED_KEY: &str = "loop_offer_answered/";
/// Before the id of a session: the setting for [`Storage::set_loop_files`].
pub(super) const FILES_KEY: &str = "loop_files/";

/// Column list for [`loop_from_row`].
const LOOP_COLUMNS: &str = "l.session_id, l.spec, l.state, l.steps, l.tokens, l.goal_checks, \
     l.pause_reason, l.last_check, l.started_at, l.changed_at";

/// The condition for a running loop whose owner is silent since before `?1`.
const IS_ABANDONED: &str = "state = 'running' AND heartbeat_ms < ?1";

/// Whether a stored loop runs.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum LoopRunState {
    /// A process runs it.
    Running,
    /// It waits to be resumed or ended.
    Paused,
}

impl LoopRunState {
    /// The name in the database.
    fn as_str(self) -> &'static str {
        match self {
            Self::Running => "running",
            Self::Paused => "paused",
        }
    }

    /// The state named `name`, if this version knows it.
    fn parse(name: &str) -> Option<Self> {
        [Self::Running, Self::Paused]
            .into_iter()
            .find(|state| state.as_str() == name)
    }
}

/// A loop that is not over.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SavedLoop {
    /// The session it runs in.
    pub session_id: String,
    /// Its specification as JSON, with the budgets that apply.
    pub spec: String,
    /// Whether it runs.
    pub state: LoopRunState,
    /// Steps so far.
    pub steps: u32,
    /// Tokens so far, input and output.
    pub tokens: u64,
    /// Goal checks since the start or the last resume that found it not met.
    pub goal_checks: u32,
    /// Why it is paused.
    pub pause_reason: Option<String>,
    /// What the last goal check said.
    pub last_check: Option<String>,
    /// When it was started, in Unix seconds.
    pub started_at: i64,
    /// Since when it is in this state, in Unix seconds.
    pub changed_at: i64,
}

/// How far a loop has come.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct LoopCounts {
    /// See [`SavedLoop::steps`].
    pub steps: u32,
    /// See [`SavedLoop::tokens`].
    pub tokens: u64,
    /// See [`SavedLoop::goal_checks`].
    pub goal_checks: u32,
}

/// Creates the table (schema version 34).
pub(super) fn create_loops_table(tx: &Connection) -> Result<()> {
    tx.execute_batch(
        "CREATE TABLE IF NOT EXISTS session_loops (
             session_id TEXT PRIMARY KEY,
             spec TEXT NOT NULL,
             state TEXT NOT NULL,
             steps INTEGER NOT NULL,
             tokens INTEGER NOT NULL,
             goal_checks INTEGER NOT NULL,
             pause_reason TEXT,
             last_check TEXT,
             owner TEXT,
             heartbeat_ms INTEGER NOT NULL,
             started_at INTEGER NOT NULL,
             changed_at INTEGER NOT NULL
         );",
    )?;
    Ok(())
}

/// Reads a loop; `None` for a state that this version does not know.
fn loop_from_row(row: &Row<'_>) -> rusqlite::Result<Option<SavedLoop>> {
    let Some(state) = LoopRunState::parse(&row.get::<_, String>(2)?) else {
        return Ok(None);
    };
    Ok(Some(SavedLoop {
        session_id: row.get(0)?,
        spec: row.get(1)?,
        state,
        steps: row.get(3)?,
        tokens: u64::try_from(row.get::<_, i64>(4)?).unwrap_or(0),
        goal_checks: row.get(5)?,
        pause_reason: row.get(6)?,
        last_check: row.get(7)?,
        started_at: row.get(8)?,
        changed_at: row.get(9)?,
    }))
}

/// `tokens` as SQLite stores it.
fn stored(tokens: u64) -> i64 {
    i64::try_from(tokens).unwrap_or(i64::MAX)
}

impl Storage {
    /// Stores a loop that starts, owned by `owner`.
    ///
    /// # Arguments
    ///
    /// * `run` - the loop; its state is taken as running.
    /// * `owner` - the process that runs it.
    ///
    /// # Returns
    ///
    /// `false`, changing nothing, when the session has a loop already.
    ///
    /// # Errors
    ///
    /// Returns an error if the write fails.
    pub fn begin_loop(&self, run: &SavedLoop, owner: RunOwner<'_>) -> Result<bool> {
        let conn = lock_conn!(self)?;
        let added = conn.execute(
            "INSERT OR IGNORE INTO session_loops (session_id, spec, state, steps, tokens, \
             goal_checks, last_check, owner, heartbeat_ms, started_at, changed_at) \
             VALUES (?1, ?2, 'running', ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10)",
            params![
                run.session_id,
                run.spec,
                run.steps,
                stored(run.tokens),
                run.goal_checks,
                run.last_check,
                owner.token,
                owner.now_ms,
                run.started_at,
                run.changed_at,
            ],
        )?;
        Ok(added > 0)
    }

    /// Stores how far a loop has come.
    ///
    /// # Arguments
    ///
    /// * `session_id` - its session.
    /// * `token` - the process that runs it.
    /// * `counts` - the new counts.
    /// * `last_check` - what a goal check said; `None` keeps the one before.
    ///
    /// # Returns
    ///
    /// `false`, changing nothing, when `token` does not own the loop.
    ///
    /// # Errors
    ///
    /// Returns an error if the write fails.
    pub fn save_loop_counts(
        &self,
        session_id: &str,
        token: &str,
        counts: LoopCounts,
        last_check: Option<&str>,
    ) -> Result<bool> {
        let conn = lock_conn!(self)?;
        let changed = conn.execute(
            "UPDATE session_loops SET steps = ?3, tokens = ?4, goal_checks = ?5, \
             last_check = COALESCE(?6, last_check) WHERE session_id = ?1 AND owner = ?2",
            params![
                session_id,
                token,
                counts.steps,
                stored(counts.tokens),
                counts.goal_checks,
                last_check
            ],
        )?;
        Ok(changed > 0)
    }

    /// Records that the owner of a loop is alive.
    ///
    /// # Returns
    ///
    /// `false`, changing nothing, when `owner` does not own the loop.
    ///
    /// # Errors
    ///
    /// Returns an error if the write fails.
    pub fn beat_loop(&self, session_id: &str, owner: RunOwner<'_>) -> Result<bool> {
        let conn = lock_conn!(self)?;
        let changed = conn.execute(
            "UPDATE session_loops SET heartbeat_ms = ?3 WHERE session_id = ?1 AND owner = ?2",
            params![session_id, owner.token, owner.now_ms],
        )?;
        Ok(changed > 0)
    }

    /// Pauses a loop, which then has no owner.
    ///
    /// # Arguments
    ///
    /// * `session_id` - its session.
    /// * `token` - the process that runs it.
    /// * `reason` - why, for the user.
    ///
    /// # Returns
    ///
    /// `false`, changing nothing, when `token` does not own the loop.
    ///
    /// # Errors
    ///
    /// Returns an error if the write fails.
    pub fn pause_loop(&self, session_id: &str, token: &str, reason: &str) -> Result<bool> {
        let conn = lock_conn!(self)?;
        let changed = conn.execute(
            "UPDATE session_loops SET state = 'paused', owner = NULL, pause_reason = ?3, \
             changed_at = ?4 WHERE session_id = ?1 AND owner = ?2",
            params![session_id, token, reason, Utc::now().timestamp()],
        )?;
        Ok(changed > 0)
    }

    /// Makes `owner` the owner of a paused loop, which then runs. Its count of
    /// goal checks starts again.
    ///
    /// # Returns
    ///
    /// The loop, or `None`, changing nothing, when the session has no paused one.
    ///
    /// # Errors
    ///
    /// Returns an error if the transaction fails.
    pub fn claim_paused_loop(
        &self,
        session_id: &str,
        owner: RunOwner<'_>,
    ) -> Result<Option<SavedLoop>> {
        let mut conn = lock_conn!(self)?;
        let tx = conn.transaction_with_behavior(TransactionBehavior::Immediate)?;
        let claimed = tx.execute(
            "UPDATE session_loops SET state = 'running', owner = ?2, heartbeat_ms = ?3, \
             goal_checks = 0, pause_reason = NULL, changed_at = ?4 \
             WHERE session_id = ?1 AND state = 'paused'",
            params![
                session_id,
                owner.token,
                owner.now_ms,
                Utc::now().timestamp()
            ],
        )? > 0;
        if !claimed {
            return Ok(None);
        }
        let run = tx
            .query_row(
                &format!("SELECT {LOOP_COLUMNS} FROM session_loops l WHERE l.session_id = ?1"),
                params![session_id],
                loop_from_row,
            )
            .optional()?
            .flatten();
        tx.commit()?;
        Ok(run)
    }

    /// Removes the loop that `token` runs, which has ended.
    ///
    /// # Returns
    ///
    /// `false`, changing nothing, when `token` does not own the loop.
    ///
    /// # Errors
    ///
    /// Returns an error if the write fails.
    pub fn end_loop(&self, session_id: &str, token: &str) -> Result<bool> {
        let conn = lock_conn!(self)?;
        let removed = conn.execute(
            "DELETE FROM session_loops WHERE session_id = ?1 AND owner = ?2",
            params![session_id, token],
        )?;
        Ok(removed > 0)
    }

    /// Stores that the offer to roll back a loop of `session_id` was answered, for
    /// the other processes that still have it. It goes with the session.
    ///
    /// # Arguments
    ///
    /// * `session_id` - the session of the loop.
    /// * `snapshot_id` - the files that were offered.
    ///
    /// # Errors
    ///
    /// Returns an error if the write fails.
    pub fn answer_loop_offer(&self, session_id: &str, snapshot_id: &str) -> Result<()> {
        self.delete_setting(&format!("{FILES_KEY}{session_id}"))?;
        self.set_setting(&format!("{ANSWERED_KEY}{session_id}"), snapshot_id)
    }

    /// The files whose offer was answered last in `session_id`.
    ///
    /// # Errors
    ///
    /// Returns an error if the read fails.
    pub fn answered_loop_offer(&self, session_id: &str) -> Result<Option<String>> {
        self.get_setting(&format!("{ANSWERED_KEY}{session_id}"))
    }

    /// Stores what is known of the files of the loop of `session_id`, in place of
    /// what was. It goes with the session.
    ///
    /// # Arguments
    ///
    /// * `session_id` - the session of the loop.
    /// * `record` - it; what it means is up to the caller.
    ///
    /// # Errors
    ///
    /// Returns an error if the write fails.
    pub fn set_loop_files(&self, session_id: &str, record: &str) -> Result<()> {
        self.set_setting(&format!("{FILES_KEY}{session_id}"), record)
    }

    /// Stores `record` as [`Self::set_loop_files`] does, but only in place of
    /// `earlier`: nothing changes when another process has stored one since.
    ///
    /// # Returns
    ///
    /// Whether it is stored.
    ///
    /// # Errors
    ///
    /// Returns an error if the write fails.
    pub fn replace_loop_files(
        &self,
        session_id: &str,
        earlier: &str,
        record: &str,
    ) -> Result<bool> {
        let conn = lock_conn!(self)?;
        let key = format!("{FILES_KEY}{session_id}");
        let replaced = conn.execute(
            "UPDATE settings SET value = ?3 WHERE key = ?1 AND value = ?2",
            params![key, earlier, record],
        )?;
        Ok(replaced > 0)
    }

    /// What [`Self::set_loop_files`] stored for `session_id`.
    ///
    /// # Errors
    ///
    /// Returns an error if the read fails.
    pub fn loop_files(&self, session_id: &str) -> Result<Option<String>> {
        self.get_setting(&format!("{FILES_KEY}{session_id}"))
    }

    /// Whether a running loop has an owner that is silent since before
    /// `stale_before_ms`.
    ///
    /// # Errors
    ///
    /// Returns an error if the query fails.
    pub fn has_abandoned_loops(&self, stale_before_ms: i64) -> Result<bool> {
        let conn = lock_conn_read!(self)?;
        let any = conn.query_row(
            &format!("SELECT EXISTS (SELECT 1 FROM session_loops WHERE {IS_ABANDONED})"),
            params![stale_before_ms],
            |row| row.get(0),
        )?;
        Ok(any)
    }

    /// Pauses the loops whose owner is silent since before `stale_before_ms`,
    /// each as of when it was last alive.
    ///
    /// # Returns
    ///
    /// The number of loops paused.
    ///
    /// # Errors
    ///
    /// Returns an error if a query fails.
    pub fn pause_abandoned_loops(&self, stale_before_ms: i64, reason: &str) -> Result<usize> {
        let paused = lock_conn!(self)?.execute(
            &format!(
                "UPDATE session_loops SET state = 'paused', owner = NULL, pause_reason = ?2, \
                 changed_at = heartbeat_ms / 1000 WHERE {IS_ABANDONED}"
            ),
            params![stale_before_ms, reason],
        )?;
        Ok(paused)
    }

    /// The sessions with a loop that is not over, also the archived ones.
    ///
    /// # Errors
    ///
    /// Returns an error if the query fails.
    pub fn sessions_with_loops(&self) -> Result<std::collections::HashSet<String>> {
        let conn = lock_conn_read!(self)?;
        let mut stmt = conn.prepare_cached("SELECT session_id FROM session_loops")?;
        let ids = stmt.query_map([], |row| row.get(0))?;
        Ok(ids.collect::<rusqlite::Result<_>>()?)
    }

    /// Every loop that is not over, for sessions that are not archived.
    ///
    /// # Returns
    ///
    /// The loops by session id. One in a state that this version does not know
    /// is left out.
    ///
    /// # Errors
    ///
    /// Returns an error if the query fails.
    pub fn saved_loops(&self) -> Result<Vec<SavedLoop>> {
        let conn = lock_conn_read!(self)?;
        let mut stmt = conn.prepare_cached(&format!(
            "SELECT {LOOP_COLUMNS} FROM session_loops l JOIN sessions s ON s.id = l.session_id \
             WHERE s.archived_at IS NULL ORDER BY l.session_id"
        ))?;
        let loops = stmt
            .query_map([], loop_from_row)?
            .filter_map(rusqlite::Result::transpose)
            .collect::<rusqlite::Result<Vec<_>>>()?;
        Ok(loops)
    }
}

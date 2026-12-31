//! Sub-agent task management for F13 (sub-agent spawning) and F14 (background agents).
//!
//! The [`AgentManager`] tracks spawned sub-agent tasks, supports both synchronous
//! (blocking) and background (non-blocking) execution, and publishes lifecycle
//! events via the [`EventBus`].
//!
//! # Architecture
//!
//! ```text
//! Parent Session
//!   |
//!   |- new_agent(agent: "explore", background: false)  <- blocks until done
//!   |   \- TaskEntry { status: Completed, result: "..." }
//!   |
//!   \- new_agent(agent: "build", background: true)     <- returns immediately
//!       \- TaskEntry { status: Running }
//!           v (later)
//!       \- SubagentComplete event published
//! ```

use std::collections::HashSet;
use std::path::PathBuf;
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::Instant;

use chrono::{DateTime, Utc};
use codemason_config::Config;
use dashmap::DashMap;
use serde::{Deserialize, Serialize};

use crate::agent::{AgentMode, ModelRef};
use crate::event::{Event, EventBus, FinishReason};
use crate::message::{Message, MessagePart, ToolCallStatus};
use crate::session::processor::{DEFAULT_MAX_STEPS, SessionProcessor};

/// Persist a completed sub-agent's FULL untruncated output to
/// `log/subagents/<task-id>.md` under `working_dir` (the durable recovery
/// path documented in the `wait_agents`/`list_agents` tool output and the
/// `TaskEntry::output_file` field). Temp-file + rename so a crash mid-write
/// never leaves a half-written report. Returns the path on success; on any
/// I/O failure returns `None` and the in-memory `TaskEntry::result` remains
/// the only copy.
///
/// `content` is the shared report body as an `Arc<str>` - the very same
/// allocation `TaskEntry::result` stores, so writing the report never copies it.
/// The header, the borrowed body and the trailing newline are streamed into the
/// temp file in turn through [`codemason_types::guard::write_atomic_stream`], so
/// the peak stays the caller's one copy of the report: no concatenated
/// `Vec<u8>` of the whole report is ever built.
#[doc(hidden)]
pub fn persist_task_output(
    working_dir: &std::path::Path,
    task_id: &str,
    agent_name: &str,
    task_prompt: &str,
    duration_ms: u64,
    content: &Arc<str>,
) -> Option<PathBuf> {
    let dir = working_dir.join("log").join("subagents");
    if let Err(e) = std::fs::create_dir_all(&dir) {
        tracing::warn!(
            dir = %dir.display(),
            task_id,
            error = %e,
            "sub-agent report directory could not be created; the task result \
             will not be recoverable from disk"
        );
        return None;
    }
    let file = dir.join(format!("{task_id}.md"));
    // The body is the full untruncated sub-agent reply, so it is streamed
    // straight from the caller's `Arc<str>` into the temp file: the header
    // first, then the shared body and its trailing newline - the same
    // allocation the task entry keeps - so no concatenated or copied buffer of
    // the report is ever built while the loop's own `String` is still live.
    let header = format!(
        "# {task_id} - {agent_name}\n\ntask: {task_prompt}\n\nduration_ms: {duration_ms}\n\n---\n\n"
    );
    let written = codemason_types::guard::write_atomic_stream(&file, |out| {
        out.write_all(header.as_bytes())?;
        out.write_all(content.as_bytes())?;
        out.write_all(b"\n")
    });
    if let Err(e) = written {
        tracing::warn!(
            path = %file.display(),
            task_id,
            error = %e,
            "sub-agent report could not be written to disk; the task result is \
             only available in memory"
        );
        return None;
    }
    Some(file)
}

/// D4 fix: Sanitize agent name for use in task ID.
/// Converts to lowercase, replaces spaces and special chars with hyphens.
fn sanitize_for_id(name: &str) -> String {
    let sanitized: String = name
        .chars()
        .map(|c| {
            if c.is_alphanumeric() || c == '_' {
                c.to_lowercase().next().unwrap_or(c)
            } else {
                '-'
            }
        })
        .collect();
    // Remove consecutive hyphens and trim leading/trailing
    let mut result = String::new();
    let mut prev_hyphen = true; // Treat start as hyphen to trim leading
    for c in sanitized.chars() {
        if c == '-' {
            if !prev_hyphen {
                result.push(c);
            }
            prev_hyphen = true;
        } else {
            result.push(c);
            prev_hyphen = false;
        }
    }
    // Trim trailing hyphen if any
    if result.ends_with('-') {
        result.pop();
    }
    // Limit to 20 bytes to keep IDs readable; cut at a char boundary so a
    // non-ASCII name (kept by `is_alphanumeric`) cannot panic (AA-01).
    if result.len() > 20 {
        result = codemason_types::strutil::truncate_bytes_no_ellipsis(&result, 20);
    }
    // Ensure we have something - fallback to "task" if empty
    if result.is_empty() {
        result = "task".to_string();
    }
    result
}

/// D4 fix: Generate a human-readable task ID based on agent name.
/// e.g., "explore-a1b2c3d4" instead of full UUID.
fn make_task_id(agent_name: &str) -> String {
    let uuid_str = uuid::Uuid::new_v4().to_string();
    let short = uuid_str.split('-').next().unwrap_or("00000000");
    format!("{}-{}", sanitize_for_id(agent_name), short)
}

/// The form of a task id that the model and the user are shown.
///
/// An id of the form `<agent>-<8 hex digits>` is shown whole: it is short, and only
/// its end tells two tasks of one agent apart. Any other id is cut to its first
/// 8 characters.
///
/// # Arguments
///
/// * `id` - the full task id.
#[must_use]
pub fn display_task_id(id: &str) -> String {
    let is_named = id.rsplit_once('-').is_some_and(|(name, unique)| {
        !name.is_empty() && unique.len() == 8 && unique.bytes().all(|b| b.is_ascii_hexdigit())
    });
    if is_named {
        id.to_string()
    } else {
        codemason_types::strutil::short_prefix(id, 8)
    }
}

/// Build a `TaskEntry` for a newly spawned sub-agent task.
fn build_task_entry(
    task_id: &str,
    parent_session_id: &str,
    child_sid: &str,
    agent_name: &str,
    task_prompt: &str,
    background: bool,
    detached: bool,
    time_bound_secs: Option<u64>,
    model: Option<String>,
) -> TaskEntry {
    TaskEntry {
        id: task_id.to_string(),
        parent_session_id: parent_session_id.to_string(),
        child_session_id: child_sid.to_string(),
        agent_name: agent_name.to_string(),
        task_prompt: task_prompt.to_string(),
        model,
        background,
        detached,
        status: TaskStatus::Running,
        result: None,
        error: None,
        created_at: Utc::now(),
        completed_at: None,
        reported: false,
        waiter_count: 0,
        output_file: None,
        report_status: ReportStatus::Complete,
        time_bound_secs,
    }
}

/// Resolve the wall-clock bound actually applied to a spawn (FR-017, FR-034).
///
/// The per-call bound may only ever **tighten** the configured one - it must
/// never extend it (FR-017). That is a `min`, so a caller asking for two hours
/// against a 30-minute configured budget gets 30 minutes, and a caller asking
/// for 60 seconds gets 60 seconds.
///
/// `configured` is `None` for the foreground path, which has no configured
/// wall-clock bound at all (the stall timeout guards per-chunk silence, not
/// total run length). In that case a per-call bound applies as requested and
/// its absence leaves the path unbounded exactly as before.
fn effective_time_bound(requested: Option<u64>, configured: Option<u64>) -> Option<u64> {
    match (requested, configured) {
        (Some(req), Some(conf)) => Some(req.min(conf)),
        (Some(req), None) => Some(req),
        (None, conf) => conf,
    }
}

/// A running sub-agent's queued user messages plus the signal that wakes a
/// blocked `team_wait` when one arrives.
#[derive(Debug, Default)]
struct Inbox {
    /// Messages not yet delivered to the agent loop, oldest first.
    messages: Vec<String>,
    /// Notified by [`AgentManager::send_to_session`] after each push.
    notify: Arc<tokio::sync::Notify>,
}

/// Await a background sub-agent's inner task under its wall-clock bound.
///
/// The configured `background_timeout_secs` cap applies to every role except
/// [`crate::agent::AgentRole::TeamLeader`], whose run legitimately blocks in
/// `team_wait` for as long as its team works. A per-call `time_bound_secs`
/// applies to every role (and only tightens the cap where there is one).
/// On expiry the inner task is aborted and `cancel_flag` is set.
///
/// Returns the run's result and whether a per-call bound (not the configured
/// cap) ended it. Exposed `#[doc(hidden)]` so tests can drive the cap logic
/// with an inner future they control.
#[doc(hidden)]
pub async fn await_background_inner(
    inner: tokio::task::JoinHandle<anyhow::Result<String>>,
    role: crate::agent::AgentRole,
    time_bound_secs: Option<u64>,
    background_timeout_secs: u64,
    cancel_flag: &AtomicBool,
) -> (anyhow::Result<String>, bool) {
    let abort_handle = inner.abort_handle();
    let configured = match role {
        crate::agent::AgentRole::TeamLeader => None,
        crate::agent::AgentRole::Standard => Some(background_timeout_secs),
    };
    let effective = effective_time_bound(time_bound_secs, configured);
    // `bound_is_per_call` records *why* we are bounded, so a bound expiry
    // reports `TimedOut` while the configured timeout keeps its historical
    // `Failed` (FR-034).
    let bound_is_per_call =
        time_bound_secs.is_some_and(|req| configured.is_none() || req <= background_timeout_secs);
    let joined = match effective {
        Some(secs) => tokio::time::timeout(tokio::time::Duration::from_secs(secs), inner)
            .await
            .map_err(|_| secs),
        None => Ok(inner.await),
    };
    match joined {
        Ok(Ok(result)) => (result, false),
        Ok(Err(join_err)) => {
            let err = if join_err.is_panic() {
                anyhow::anyhow!("sub-agent task panicked")
            } else if join_err.is_cancelled() {
                anyhow::anyhow!("sub-agent task cancelled")
            } else {
                anyhow::anyhow!("sub-agent task aborted: {join_err}")
            };
            (Err(err), false)
        }
        Err(secs) => {
            abort_handle.abort();
            cancel_flag.store(true, Ordering::Relaxed);
            if bound_is_per_call {
                (
                    Err(anyhow::anyhow!(
                        "sub-agent timed out after {secs}s (per-call bound)"
                    )),
                    true,
                )
            } else {
                (
                    Err(anyhow::anyhow!("background agent timed out after {secs}s")),
                    false,
                )
            }
        }
    }
}

/// Maximum number of concurrent background tasks (default).
pub const DEFAULT_MAX_BACKGROUND_TASKS: usize = 8;

/// Status of a sub-agent task.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
pub enum TaskStatus {
    /// Task is actively running.
    Running,
    /// Task completed successfully.
    Completed,
    /// Task failed with an error.
    Failed,
    /// Task was suspended (paused) by user.
    Suspended,
    /// Task is being forcibly terminated.
    Terminating,
    /// Task was cancelled before completion.
    Cancelled,
    /// Task was terminated because a per-call time bound was exceeded
    /// (FR-017, FR-034).
    ///
    /// Distinct from [`TaskStatus::Failed`] on purpose: a caller that set a
    /// bound needs to tell "the agent errored" from "the agent ran too long",
    /// and collapsing the two would hide which bound to raise. Only ever
    /// reached when `new_agent` was given `timeout_secs`; the configured stall
    /// timeout reports [`TaskStatus::Failed`] exactly as it did before.
    TimedOut,
}

impl TaskStatus {
    /// Canonical lowercase string for this status, shared by the `Display`
    /// impl and status-filter comparisons so the mapping lives in one place.
    #[must_use]
    pub fn as_str(&self) -> &'static str {
        match self {
            Self::Running => "running",
            Self::Completed => "completed",
            Self::Failed => "failed",
            Self::Suspended => "suspended",
            Self::Terminating => "terminating",
            Self::Cancelled => "cancelled",
            Self::TimedOut => "timed_out",
        }
    }

    /// Whether this status is final: the run has ended and will never change
    /// state again (`completed`, `failed`, `cancelled`, `timed_out`).
    ///
    /// `running`, `suspended` (parked, resumable) and `terminating` (a kill is
    /// in flight) are all still live. This is the one definition of "finished"
    /// shared by reaping, injection, kill refusal and the wait tools, so a new
    /// status cannot be classified differently in two places.
    #[must_use]
    pub fn is_terminal(&self) -> bool {
        match self {
            Self::Completed | Self::Failed | Self::Cancelled | Self::TimedOut => true,
            Self::Running | Self::Suspended | Self::Terminating => false,
        }
    }
}

impl std::fmt::Display for TaskStatus {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(self.as_str())
    }
}

/// How a completed sub-agent run actually ended, from the perspective of
/// the parent that collects the result. Serialised onto [`TaskEntry`] so
/// wait/list tools can flag results that may be incomplete.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ReportStatus {
    /// The provider finished the reply naturally (normal case).
    #[default]
    Complete,
    /// The reply was cut but the task layer successfully asked the model to
    /// continue and recovered the remainder.
    Continued,
    /// The reply was cut and no continuation attempt recovered it.
    Truncated,
}

impl ReportStatus {
    /// Stable label for serialisation into tool outputs / event payloads.
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::Complete => "complete",
            Self::Continued => "continued",
            Self::Truncated => "truncated",
        }
    }

    /// Classify a `SubagentComplete::finish_reason` label into the report
    /// status shown on the Agents panel.
    ///
    /// A label of `"length"`, `"context_window"`, `"truncation"`, or `"content_filter"` means the
    /// provider cut the reply short, so the report is incomplete
    /// ([`ReportStatus::Truncated`]); `"continued"` means the continuation
    /// retry recovered the tail ([`ReportStatus::Continued`]). Anything else
    /// (including the legacy `"truncated"` spelling and the empty label on a
    /// spawn-time placeholder) is a healthy [`ReportStatus::Complete`].
    #[must_use]
    pub fn from_finish_reason_label(label: &str) -> Self {
        match label {
            "continued" => Self::Continued,
            "length" | "context_window" | "truncation" | "content_filter" | "truncated" => {
                Self::Truncated
            }
            _ => Self::Complete,
        }
    }
}

impl std::fmt::Display for ReportStatus {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(self.as_str())
    }
}

/// Tells an agent that the report it gets is one of a sub-agent whose reply was
/// cut off ([`ReportStatus::Truncated`]).
pub(crate) const TRUNCATED_REPORT_NOTE: &str = "[!]  Report is TRUNCATED: the reply of the \
    sub-agent was cut off before it finished. Treat this report as incomplete - re-run the task \
    with a narrower scope if you need the full text.";

/// Starts the parent id under which the job engine registers the agent of a
/// run (see [`crate::scheduled`]). The id of a session never starts with it.
pub(crate) const JOB_RUN_PARENT_PREFIX: &str = "scheduled-";

/// Returns `true` when `entry` occupies one slot of the background
/// concurrency limit (FR-011, FR-030).
///
/// This is the ONE definition of occupancy: the spawn-time refusal, the
/// `running_background_count` accessor and the `list_agents` limit report all
/// count through it, so the number a caller reads and the number the spawn path
/// enforces cannot drift apart. A task occupies a slot when it is
/// `background`, is not `detached` (a fire-and-forget task is never awaited and
/// never listed), and is still live - `running` or `suspended`, because a
/// suspended task keeps its wall-clock budget and can resume at any time, so
/// letting it free a slot would let a later resume push occupancy silently over
/// the limit.
///
/// The agent of a job run occupies none: the limit bounds what a model may
/// start, and a job is the user's own instruction. The sub-agents that such a
/// run starts have its session as their parent and do occupy one.
fn occupies_limit(entry: &TaskEntry) -> bool {
    entry.background
        && !entry.detached
        && !entry.parent_session_id.starts_with(JOB_RUN_PARENT_PREFIX)
        && matches!(entry.status, TaskStatus::Running | TaskStatus::Suspended)
}

/// A snapshot of the background concurrency limit and its occupancy (FR-011).
///
/// Produced by [`AgentManager::limit_report`] and rendered by `list_agents`;
/// the spawn refusal reads the same numbers so a listing and a refusal always
/// agree (FR-029).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct BackgroundLimitReport {
    /// The configured limit (`experimental.max_background_agents`).
    pub limit: usize,
    /// How many tasks occupy the limit right now.
    pub occupancy: usize,
    /// Free slots: `limit - occupancy`, saturated at zero.
    pub headroom: usize,
    /// Ids of the tasks occupying the limit, in registry iteration order.
    pub occupying_ids: Vec<String>,
}

impl BackgroundLimitReport {
    /// Renders the report as one line, naming the limit, the occupancy, the
    /// headroom and (when the limit is in use) the occupying task ids.
    #[must_use]
    pub fn summary(&self) -> String {
        if self.occupying_ids.is_empty() {
            return format!(
                "Background limit: {}/{} slots in use, headroom {}.",
                self.occupancy, self.limit, self.headroom
            );
        }
        format!(
            "Background limit: {}/{} slots in use, headroom {}. Occupying tasks: {}.",
            self.occupancy,
            self.limit,
            self.headroom,
            self.occupying_ids.join(", ")
        )
    }
}

/// A tracked sub-agent task entry.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct TaskEntry {
    /// Unique task identifier.
    pub id: String,
    /// Session that spawned this task.
    pub parent_session_id: String,
    /// Session created for the sub-agent.
    pub child_session_id: String,
    /// Name of the agent running the task.
    pub agent_name: String,
    /// The prompt/task sent to the sub-agent.
    pub task_prompt: String,
    /// Whether this task runs in the background.
    pub background: bool,
    /// The provider/model the sub-agent runs with, as `provider/model`,
    /// resolved at spawn from the agent definition, the caller's model
    /// override and the user's selected model. `None` when it could not be
    /// resolved.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub model: Option<String>,
    /// Fire-and-forget flag: a detached task runs in the background but is
    /// never waited on (`wait_agents`), never listed (`list_agents`), and
    /// never announced to the session as a run-completion injection target -
    /// it belongs to a fire-and-forget consumer (`/spawn`, future scheduled paths)
    /// rather than to the agent delegation pipeline.
    #[serde(default)]
    pub detached: bool,
    /// Current status.
    pub status: TaskStatus,
    /// Result summary (populated on completion).
    ///
    /// Stored as `Arc<str>` so that cloning a `TaskEntry` (e.g. in
    /// `list_agents`, `drain_completed`) is a cheap pointer bump rather
    /// than a full string copy (FR-006, FR-016).
    pub result: Option<Arc<str>>,
    /// Error message (populated on failure).
    ///
    /// Stored as `Arc<str>` for the same reason as `result`.
    pub error: Option<Arc<str>>,
    /// When the task was created.
    pub created_at: DateTime<Utc>,
    /// When the task completed (if finished).
    pub completed_at: Option<DateTime<Utc>>,
    /// Whether this completion has been injected into the parent session.
    #[serde(default)]
    pub reported: bool,
    /// Number of active waiters for this task (via wait_agents tool).
    /// When > 0, the task result should not be redundantly reported via drain_completed
    /// because a waiter is already handling it.
    #[serde(default)]
    pub waiter_count: u32,
    /// Path to the durable on-disk copy of this agent's FULL untruncated
    /// output (`log/subagents/<id>.md` under the working directory).
    ///
    /// In-memory copies (`result`, `SubagentComplete::summary`) and the
    /// `wait_agents` tool output are all subject to truncation before they
    /// reach the parent model's context; this file is the recovery path -
    /// a sub-agent finding can never be silently lost because it is always
    /// readable from disk via the `read` tool.
    #[serde(default)]
    pub output_file: Option<PathBuf>,
    /// Whether the final reply was delivered intact (`Complete`), was
    /// salvaged by the truncation-continuation retry (`Continued`), or
    /// could not be finished because the provider kept cutting it
    /// (`Truncated`).
    #[serde(default)]
    pub report_status: ReportStatus,
    /// Per-call wall-clock bound in seconds, when the caller supplied one
    /// (`new_agent`'s `timeout_secs`, FR-017, FR-034).
    ///
    /// `None` means no per-call bound was requested and the configured stall
    /// timeout applies unchanged. `Some(n)` means the task is bounded by `n`
    /// seconds **or less** - a bound tighter than the configured stall timeout
    /// is used as-is, and a bound looser than it is clamped down to it, so the
    /// per-call value can only ever tighten the configured one.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub time_bound_secs: Option<u64>,
}

/// Result of a completed sub-agent task.
#[derive(Debug, Clone)]
pub struct TaskResult {
    /// The task entry with final status.
    pub entry: TaskEntry,
    /// Full response text from the sub-agent.
    pub response: String,
    /// What the sub-agent said last: its completion summary, or else only the
    /// text after its last tool call. Empty when there is neither.
    pub final_text: String,
}

/// Manages sub-agent task lifecycle, tracking, and background execution.
///
/// Thread-safe via interior mutability (`DashMap`). Designed to be shared
/// as `Arc<AgentManager>` across the session processor and tool invocations.
pub struct AgentManager {
    /// Active and completed tasks indexed by task ID.
    ///
    /// PERF (FR-016): `DashMap` replaces `RwLock<HashMap>` to eliminate
    /// reader-writer lock contention on read-heavy paths (`list_agents`,
    /// `running_background_count`, `drain_completed`). Shard-based
    /// concurrent access means readers on one task never block readers on
    /// another.
    tasks: Arc<DashMap<String, TaskEntry>>,
    /// Cancel flags for running tasks.
    ///
    /// PERF (FR-016): `DashMap` replaces `RwLock<HashMap>` for the same
    /// lock-contention reason as `tasks`.
    ///
    /// `pub(crate)` (spec `agentssetup` T-018): the `/cancel` integration test
    /// in `codemason-tui` lives in a different crate, so it seeds a task through
    /// the `#[doc(hidden)]` [`AgentManager::insert_task_for_test`] hook rather
    /// than reaching in here. A production caller has no reason to touch the
    /// flag map directly - `cancel_agent` is the only entry point.
    pub(crate) cancel_flags: Arc<DashMap<String, Arc<AtomicBool>>>,
    /// Cooperative-suspension flags, keyed by the sub-agent's CHILD session
    /// id (the session processor's loop consults this map by session id; the
    /// public `suspend_task`/`resume_task` API translates a task id into the
    /// child session via the `tasks` map). While a task's flag is set the
    /// agent loop parks at its next inter-step safe point - no further LLM
    /// request, no further tool execution - until `resume_task` clears it or
    /// the turn is cancelled.
    suspend_flags: Arc<DashMap<String, Arc<AtomicBool>>>,
    /// User messages waiting for a running sub-agent, keyed by the CHILD
    /// session id like `suspend_flags`. The agent loop drains them at its next
    /// inter-step safe point ([`AgentManager::take_inbox`]), so the user can
    /// steer a sub-agent while it runs.
    inboxes: Arc<DashMap<String, Inbox>>,
    /// Event bus for publishing sub-agent lifecycle events.
    event_bus: Arc<EventBus>,
    /// Session processor for running sub-agent loops.
    processor: Arc<SessionProcessor>,
    /// Maximum concurrent background tasks.
    max_background: usize,
    /// Maximum runtime in seconds for a background sub-agent task before it
    /// is forcibly cancelled.
    background_timeout_secs: u64,
    /// P-11: flag set whenever a background task is spawned and cleared by
    /// `drain_completed` when no completed tasks remain to report. The
    /// agent loop checks this flag before calling `drain_completed` so the
    /// common "no background tasks" path avoids acquiring the task-map lock
    /// and scanning every entry on every loop step.
    has_pending_background: Arc<AtomicBool>,
    /// Records of the tasks [`Self::drain_completed`] has reaped, and the
    /// number of repair snapshots taken from them.
    ///
    /// The registry reaps a finished entry as soon as it has been reported,
    /// so after a reap the map holds no trace of it. A frontend that mirrors
    /// this registry through lifecycle events (the GUI's `active_tasks`, fed
    /// by `SubagentStart`/`SubagentComplete`) can lose an event: the event bus
    /// is a bounded broadcast, so a burst of streaming events makes a receiver
    /// lag and drop a window of them. The mirror's repair pass
    /// ([`Self::reconcile_snapshot`]) then has nothing left to compare against
    /// and the dropped row spins for the rest of the process's life - the
    /// "a finished sub-agent still shows as running" bug.
    ///
    /// These records close that hole: the repair pass still learns what a task
    /// finished as after its entry is gone. They carry no payload (the fields
    /// a repair never reads are cleared on the way in), so the cap bounds the
    /// memory.
    recently_finished: Arc<parking_lot::Mutex<RecentFinishLog>>,
    /// The workflow runs that this process is advancing, with the agents of this
    /// manager.
    pub(crate) live_workflow_runs: crate::workflow::live::LiveRuns,
}

/// The reaped-task records kept for the frontend repair pass, and the count of
/// snapshots that have carried them.
#[derive(Default)]
struct RecentFinishLog {
    /// Oldest first.
    records: std::collections::VecDeque<ReapedRecord>,
    /// How many [`AgentManager::reconcile_snapshot`] calls have completed.
    ///
    /// A record is only evictable once this has moved past the value it was
    /// recorded with: that is what tells "a frontend has been handed this" from
    /// "no frontend has ever seen this".
    snapshots: u64,
}

impl RecentFinishLog {
    /// Evict the oldest records a snapshot has already carried.
    ///
    /// A record is kept until a snapshot has included it, so a burst that
    /// reaps more tasks than [`RECENTLY_FINISHED_CAP`] between two repair
    /// passes loses nothing: the next pass is handed every one of them and
    /// retires each painted row. Dropping by age alone would lose the tail of
    /// such a burst, and a row whose completion event was dropped with it would
    /// spin for ever - the very bug these records exist to repair.
    ///
    /// [`RECENTLY_FINISHED_HARD_CAP`] is the leak guard for a manager nobody
    /// polls: a frontend that never asks for a snapshot would otherwise let the
    /// list grow with every sub-agent the process ever ran.
    fn purge(&mut self) {
        while self.records.len() > RECENTLY_FINISHED_CAP {
            let carried = self
                .records
                .front()
                .is_some_and(|record| record.carried_at < self.snapshots);
            if !carried && self.records.len() <= RECENTLY_FINISHED_HARD_CAP {
                break;
            }
            self.records.pop_front();
        }
    }
}

/// One reaped task, with the snapshot count that stood when it was recorded.
struct ReapedRecord {
    /// [`RecentFinishLog::snapshots`] at insertion. Below the current count,
    /// a snapshot has carried this record, so its painted row has had its
    /// chance to be repaired and the record may be evicted; at the current
    /// count it has never been seen and must be kept.
    carried_at: u64,
    /// The payload-free copy of the reaped entry.
    entry: TaskEntry,
}

/// How many already-carried reaped task records [`AgentManager`] keeps for the
/// repair pass.
///
/// Once a snapshot has carried a record, it has no more work to do: any row
/// painted for that task was retired by the pass that adopted the snapshot.
/// Keeping one interval's worth (a frontend reconciles every 1.5 s) is ample,
/// and evicting the oldest keeps the memory cost constant no matter how many
/// sub-agents a long run spawns.
pub const RECENTLY_FINISHED_CAP: usize = 64;

/// The point past which unobserved records are dropped anyway.
///
/// A record is normally kept until a snapshot carries it, which is what makes
/// the repair survive a burst larger than [`RECENTLY_FINISHED_CAP`]. A manager
/// with no frontend never serves a snapshot at all, so this bounds what such a
/// process can accumulate - 4096 payload-free records are a few hundred
/// kilobytes, and a frontend polling every 1.5 s could never reap that many
/// tasks between two passes.
pub const RECENTLY_FINISHED_HARD_CAP: usize = 4096;

/// The payload-free copy of a reaped task that [`AgentManager`] keeps for the
/// frontend repair pass.
///
/// Everything a repair reads is copied - the id, its terminal status, the
/// child session, and the fields a completed-history row is built from - and
/// the payload is dropped: `result` is up to 32 KB per run, `error` can be long
/// too, and `task_prompt` is the unbounded spawn prompt. None of the three is
/// read by the retirement path, which builds the history row from the painted
/// entry and copies only the terminal metadata from the registry
/// (`App::retire_reconciled_task`), so clearing them here is what keeps a
/// record small enough for the cap to mean something - and it stops the repair
/// pass from re-copying every spawn prompt on every pass.
fn reaped_record(entry: &TaskEntry) -> TaskEntry {
    let mut record = entry.clone();
    record.result = None;
    record.error = None;
    record.task_prompt = String::new();
    record
}

impl Drop for AgentManager {
    /// R-4: On drop, set all cancel flags so detached sub-agent tasks stop
    /// promptly. Without this, spawned background tasks hold an
    /// `Arc<SessionProcessor>` (and its storage, caches, event bus)
    /// indefinitely - a stalled sub-agent pins the entire processor.
    fn drop(&mut self) {
        for entry in self.cancel_flags.iter() {
            entry.store(true, Ordering::Relaxed);
        }
    }
}

/// A session reserved for a run that is about to be launched in it.
///
/// [`AgentManager::spawn_in_session`] launches a run into a session that already
/// exists, so nothing about the launch itself keeps a second run out: the
/// session is not created, and `spawn_background_mode` only records the run's
/// suspension flag once the task is registered. A caller that has to decide
/// whether the session is free, do something to it (a scheduled run resets its
/// history) and *then* launch cannot do that with a check followed by a spawn -
/// the gap spans an await, and another fire, a resume or a send can pass the
/// same check and start a concurrent turn in the one session, interleaving its
/// transcript writes and overwriting its suspension flag.
///
/// The reservation closes that gap: it is an entry in the same map every other
/// session-exclusivity check reads, so it is taken before the check
/// ([`AgentManager::reserve_session`] fails when a run is already there) and held
/// across it, across whatever the caller does to the session, and across the
/// launch. [`Self::disarm`] hands it to the run once the task is registered
/// (which replaces the reservation with the run's own flag); dropping it without
/// disarming releases it, which is what a failed launch does.
pub struct SessionReservation {
    /// The manager's suspension-flag map - the same object `spawn_background_mode`
    /// and the exclusion checks read, so releasing the reservation is visible to
    /// them immediately.
    suspend_flags: Arc<DashMap<String, Arc<AtomicBool>>>,
    /// The session this reservation holds.
    session_id: String,
    /// Whether the reservation is still ours to release.
    held: bool,
}

impl SessionReservation {
    /// The session this reservation holds.
    #[must_use]
    pub fn session_id(&self) -> &str {
        &self.session_id
    }

    /// Hand the session to the run that is now registered in it.
    ///
    /// Called by [`AgentManager::spawn_in_session`] once the task exists: at
    /// that point the session's flag is the run's, and releasing the map entry
    /// would let a second run in.
    pub fn disarm(&mut self) {
        self.held = false;
    }
}

impl Drop for SessionReservation {
    fn drop(&mut self) {
        if self.held {
            self.suspend_flags.remove(&self.session_id);
        }
    }
}

/// Settles the task of a foreground sub-agent whose caller never gets to do it:
/// the future of [`AgentManager::spawn_sync_with_allowed_tools`] was dropped or
/// panicked. Without this the task would read as running for the rest of the
/// process.
///
/// The agent's turn is part of that future, and its tool calls are aborted with
/// it, so nothing of the agent itself runs on. The cancel flag is set for work
/// that only looks at the flag.
struct ForegroundGuard<'a> {
    manager: &'a AgentManager,
    parent_session_id: &'a str,
    task_id: &'a str,
    child_session_id: &'a str,
    start: Instant,
    /// Whether the task still has to be settled here.
    armed: bool,
}

impl ForegroundGuard<'_> {
    /// Leave the task alone: its caller has settled it and reports its end.
    fn disarm(&mut self) {
        self.armed = false;
    }
}

impl Drop for ForegroundGuard<'_> {
    /// Must neither block nor panic: it can run while the thread unwinds.
    fn drop(&mut self) {
        if !self.armed {
            return;
        }
        let manager = self.manager;
        if let Some((_, flag)) = manager.cancel_flags.remove(self.task_id) {
            flag.store(true, Ordering::Relaxed);
        }
        let panicked = std::thread::panicking();
        let status = if panicked {
            TaskStatus::Failed
        } else {
            TaskStatus::Cancelled
        };
        // A task that a forced kill already ended keeps that end, which was
        // published then. An entry that is gone was not reported by anyone.
        let mut already_ended = false;
        if let Some(mut entry) = manager.tasks.get_mut(self.task_id) {
            already_ended = entry.status.is_terminal();
            if !already_ended {
                entry.status = status.clone();
                entry.completed_at = Some(Utc::now());
                if panicked {
                    entry.error = Some(Arc::from(AGENT_PANICKED));
                }
            }
            // No caller is left to report to; the next drain reaps the entry.
            entry.reported = true;
        }
        manager
            .has_pending_background
            .store(true, Ordering::Relaxed);
        manager.suspend_flags.remove(self.child_session_id);
        manager.inboxes.remove(self.child_session_id);
        if already_ended {
            return;
        }
        let session_id = self.parent_session_id.to_string();
        let task_id = self.task_id.to_string();
        manager.event_bus.publish(if panicked {
            Event::SubagentComplete {
                session_id,
                task_id,
                child_session_id: self.child_session_id.to_string(),
                summary: format!("Error: {AGENT_PANICKED}"),
                success: false,
                duration_ms: self.start.elapsed().as_millis() as u64,
                finish_reason: "error".to_string(),
                status: status.as_str().to_string(),
                output_file: None,
            }
        } else {
            Event::SubagentCancelled {
                session_id,
                task_id,
            }
        });
    }
}

/// The error of a foreground sub-agent that ended in a panic.
const AGENT_PANICKED: &str = "the sub-agent stopped because of an internal error (panic)";

impl AgentManager {
    /// Creates a new task manager.
    pub fn new(
        event_bus: Arc<EventBus>,
        processor: Arc<SessionProcessor>,
        max_background: usize,
        background_timeout_secs: u64,
    ) -> Self {
        Self {
            tasks: Arc::new(DashMap::new()),
            cancel_flags: Arc::new(DashMap::new()),
            suspend_flags: Arc::new(DashMap::new()),
            inboxes: Arc::new(DashMap::new()),
            event_bus,
            processor,
            max_background,
            background_timeout_secs,
            has_pending_background: Arc::new(AtomicBool::new(false)),
            recently_finished: Arc::new(parking_lot::Mutex::new(RecentFinishLog::default())),
            live_workflow_runs: crate::workflow::live::LiveRuns::default(),
        }
    }

    /// The session processor this manager runs sub-agents on.
    ///
    /// The processor holds this manager in a `OnceLock`, so this is how the
    /// processor reaches an owning `Arc` of itself (for example to bind a
    /// `TeamManager`, which needs one).
    #[must_use]
    pub fn processor(&self) -> &Arc<SessionProcessor> {
        &self.processor
    }

    /// Spawns a sub-agent task synchronously (blocks until completion).
    ///
    /// Creates an isolated session, resolves the agent, runs the agent loop,
    /// and returns the result. The parent session is blocked during execution.
    ///
    /// `time_bound_secs` is the optional per-call wall-clock bound (FR-017,
    /// FR-034). This path has no configured total-run bound, so a supplied
    /// value applies as given; an exceeded bound fails the task with
    /// [`TaskStatus::TimedOut`] rather than leaving the caller blocked forever.
    pub async fn spawn_sync(
        &self,
        parent_session_id: &str,
        agent_name: &str,
        task_prompt: &str,
        model_override: Option<&str>,
        working_dir: &std::path::Path,
        time_bound_secs: Option<u64>,
    ) -> anyhow::Result<TaskResult> {
        self.spawn_sync_with_allowed_tools(
            parent_session_id,
            agent_name,
            task_prompt,
            model_override,
            working_dir,
            time_bound_secs,
            None,
            |_| {},
        )
        .await
    }

    /// Synchronous sub-agent spawn with an optional restriction on the tools
    /// the sub-agent is offered.
    ///
    /// `on_start` receives the child session id before the sub-agent runs.
    /// A caller that needs the id early, or when the run fails, cannot rely on
    /// [`Event::SubagentStart`]: two spawns of one parent can publish events
    /// that differ only in their ids, and an error carries no entry.
    ///
    /// Dropping the future stops the agent and records it as cancelled; a panic
    /// in it records the agent as failed.
    ///
    /// Used by the pull-request review to keep its request small enough for
    /// models with a limited context window: the reviewing agent still runs as
    /// the built-in `general` agent, but only the review-relevant tool surface
    /// is advertised and sent.
    pub(crate) async fn spawn_sync_with_allowed_tools(
        &self,
        parent_session_id: &str,
        agent_name: &str,
        task_prompt: &str,
        model_override: Option<&str>,
        working_dir: &std::path::Path,
        time_bound_secs: Option<u64>,
        allowed_tools: Option<&[&str]>,
        on_start: impl FnOnce(&str) + Send,
    ) -> anyhow::Result<TaskResult> {
        self.spawn_sync_with_setup(
            parent_session_id,
            agent_name,
            task_prompt,
            model_override,
            working_dir,
            time_bound_secs,
            allowed_tools,
            on_start,
            |_| std::future::ready(Ok(())),
        )
        .await
    }

    /// [`Self::spawn_sync_with_allowed_tools`] with something to do before the
    /// sub-agent runs.
    ///
    /// `setup` receives the child session id and is awaited inside the time bound.
    /// Its error ends the task as failed, and the sub-agent does not run.
    pub(crate) async fn spawn_sync_with_setup<F, Fut>(
        &self,
        parent_session_id: &str,
        agent_name: &str,
        task_prompt: &str,
        model_override: Option<&str>,
        working_dir: &std::path::Path,
        time_bound_secs: Option<u64>,
        allowed_tools: Option<&[&str]>,
        on_start: impl FnOnce(&str) + Send,
        setup: F,
    ) -> anyhow::Result<TaskResult>
    where
        F: FnOnce(String) -> Fut + Send,
        Fut: std::future::Future<Output = anyhow::Result<()>> + Send,
    {
        // D4 fix: Generate human-readable task ID based on agent name
        // e.g., "explore-a1b2c3d4" instead of full UUID
        let task_id = make_task_id(agent_name);
        let start = Instant::now();
        // An error fails the run below, once the task is registered.
        let config = self.processor.agent_config(parent_session_id).await;
        // Create isolated session
        let child_session = self.processor.session_manager.create_child_session(
            working_dir.to_path_buf(),
            parent_session_id,
            codemason_storage::SessionKind::Subagent,
        )?;
        let child_sid = child_session.id.clone();

        // Register task entry
        let model = config.as_ref().ok().and_then(|config| {
            self.resolve_subagent_model(
                agent_name,
                model_override,
                working_dir,
                config,
                "sub-agent",
            )
        });
        let entry = build_task_entry(
            &task_id,
            parent_session_id,
            &child_sid,
            agent_name,
            task_prompt,
            false,
            false,
            time_bound_secs,
            model,
        );
        self.tasks.insert(task_id.clone(), entry);
        // Declared before the run, so that a drop stops the agent first.
        let mut guard = ForegroundGuard {
            manager: self,
            parent_session_id,
            task_id: &task_id,
            child_session_id: &child_sid,
            start,
            armed: true,
        };
        // P-11: a spawn_sync task is never injected by `drain_completed` (it
        // is not background - its result is returned inline). It is marked
        // `reported` when it finishes and the pending flag is armed then, so
        // the next drain reaps the entry instead of keeping every foreground
        // run in the registry for the process lifetime.

        let cancel_flag = Arc::new(AtomicBool::new(false));
        self.cancel_flags
            .insert(task_id.clone(), cancel_flag.clone());
        self.suspend_flags
            .insert(child_sid.clone(), Arc::new(AtomicBool::new(false)));

        on_start(&child_sid);

        // Publish start event
        self.event_bus.publish(Event::SubagentStart {
            session_id: parent_session_id.to_string(),
            task_id: task_id.clone(),
            child_session_id: child_sid.clone(),
            agent: agent_name.to_string(),
            task: truncate_str(task_prompt, 200).into_owned(),
            background: false,
            // `spawn_sync` blocks its caller and is never detached.
            detached: false,
        });

        // Resolve agent and run it, bounded when the caller asked for a bound
        // (FR-017, FR-034). The foreground path has no configured total-run
        // bound, so an absent per-call bound leaves it unbounded as before.
        let run = async {
            setup(child_sid.clone()).await?;
            self.run_subagent(
                config,
                &child_sid,
                agent_name,
                task_prompt,
                model_override,
                cancel_flag.clone(),
                working_dir,
                allowed_tools,
            )
            .await
        };
        let (result, hit_bound) = match time_bound_secs {
            Some(secs) => {
                match tokio::time::timeout(std::time::Duration::from_secs(secs), run).await {
                    Ok(res) => (res, false),
                    Err(_) => {
                        // Stop the loop cooperatively before returning, so the
                        // aborted task cannot keep calling tools behind a
                        // caller that has already been told it timed out.
                        cancel_flag.store(true, Ordering::Relaxed);
                        (
                            Err(anyhow::anyhow!(
                                "sub-agent timed out after {secs}s (per-call bound)"
                            )),
                            true,
                        )
                    }
                }
            }
            None => (run.await, false),
        };

        let duration_ms = start.elapsed().as_millis() as u64;

        // Update task entry and publish completion
        match result {
            Ok(message) => {
                let response = subagent_deliverable_text(&message);
                let final_text = subagent_final_text(&message);
                let summary = truncate_str(&response, 2000).into_owned();
                // The loop returns `Ok` for a cancelled turn too; the recorded
                // terminal reason is what tells a cancel from a real finish.
                let reason = self.processor.last_message_end_reason(&child_sid);
                let cancelled = matches!(reason, Some(FinishReason::Cancelled));
                let finish_reason = reason
                    .as_ref()
                    .map_or("stop", crate::session::finish_reason_label);
                // The snapshot returned to the caller is taken under the same
                // guard that marks the entry reported: once the guard drops, a
                // concurrent drain may reap it, so a later lookup could fail.
                let snapshot = {
                    let mut entry = self.tasks.get_mut(&task_id).ok_or_else(|| {
                        anyhow::anyhow!("task {task_id} vanished before completion")
                    })?;
                    entry.status = if cancelled {
                        TaskStatus::Cancelled
                    } else {
                        TaskStatus::Completed
                    };
                    entry.result = Some(Arc::from(response.as_str()));
                    entry.completed_at = Some(Utc::now());
                    entry.report_status = ReportStatus::from_finish_reason_label(finish_reason);
                    // The caller receives the result inline, so the entry is
                    // already "reported"; the next drain reaps it.
                    entry.reported = true;
                    entry.value().clone()
                };
                guard.disarm();
                self.has_pending_background.store(true, Ordering::Relaxed);
                self.cancel_flags.remove(&task_id);
                self.suspend_flags.remove(&child_sid);
                self.inboxes.remove(&child_sid);
                if cancelled {
                    self.event_bus.publish(Event::SubagentCancelled {
                        session_id: parent_session_id.to_string(),
                        task_id: task_id.clone(),
                    });
                } else {
                    self.event_bus.publish(Event::SubagentComplete {
                        session_id: parent_session_id.to_string(),
                        task_id: task_id.clone(),
                        child_session_id: child_sid.clone(),
                        summary,
                        success: true,
                        duration_ms,
                        finish_reason: finish_reason.to_string(),
                        status: snapshot.status.as_str().to_string(),
                        output_file: None,
                    });
                }

                Ok(TaskResult {
                    entry: snapshot,
                    response,
                    final_text,
                })
            }
            Err(e) => {
                let error_msg = e.to_string();
                {
                    if let Some(mut entry) = self.tasks.get_mut(&task_id) {
                        // A bound expiry is its own terminal state, not a
                        // generic failure (FR-017): the caller needs to tell
                        // "the agent errored" from "the agent ran too long".
                        entry.status = if hit_bound {
                            TaskStatus::TimedOut
                        } else {
                            TaskStatus::Failed
                        };
                        entry.error = Some(Arc::from(error_msg.as_str()));
                        entry.completed_at = Some(Utc::now());
                        // The caller receives the error inline; see the `Ok`
                        // arm for why the entry is marked reported.
                        entry.reported = true;
                    }
                }
                guard.disarm();
                self.has_pending_background.store(true, Ordering::Relaxed);
                self.cancel_flags.remove(&task_id);
                self.suspend_flags.remove(&child_sid);
                self.inboxes.remove(&child_sid);
                self.event_bus.publish(Event::SubagentComplete {
                    session_id: parent_session_id.to_string(),
                    task_id: task_id.clone(),
                    child_session_id: child_sid.clone(),
                    summary: format!("Error: {error_msg}"),
                    success: false,
                    duration_ms,
                    finish_reason: "error".to_string(),
                    status: if hit_bound {
                        TaskStatus::TimedOut
                    } else {
                        TaskStatus::Failed
                    }
                    .as_str()
                    .to_string(),
                    output_file: None,
                });

                Err(e)
            }
        }
    }

    /// Spawns a sub-agent task in the background (returns immediately).
    ///
    /// The task runs as an independent tokio task. Results are published
    /// via [`Event::SubagentComplete`] when finished.
    ///
    /// `time_bound_secs` is the optional per-call wall-clock bound (FR-017,
    /// FR-034). It only ever tightens the configured `background_timeout_secs`;
    /// an absent bound leaves the configured value in force unchanged.
    ///
    /// Returns the task ID and entry for the newly spawned task.
    pub async fn spawn_background(
        &self,
        parent_session_id: &str,
        agent_name: &str,
        task_prompt: &str,
        model_override: Option<&str>,
        working_dir: &std::path::Path,
        time_bound_secs: Option<u64>,
    ) -> anyhow::Result<TaskEntry> {
        self.spawn_background_mode(
            parent_session_id,
            agent_name,
            task_prompt,
            model_override,
            working_dir,
            false,
            false,
            time_bound_secs,
            None,
            self.processor.agent_config(parent_session_id).await,
            |_| std::future::ready(Ok(())),
        )
        .await
    }

    /// `spawn_background` with a `setup` step that runs after the child
    /// session is created and before the task is registered or its first step
    /// runs.
    ///
    /// `setup` receives the child session id and is awaited to completion
    /// before the task exists. A team leader uses it to create and seed its
    /// team with that session as lead, so the team and its teammates exist
    /// before the leader's first `team_wait`. When `setup` fails the child
    /// session is deleted, no task is registered and the error is returned.
    ///
    /// # Errors
    ///
    /// The concurrency-limit refusal, a session-creation failure, or the
    /// error `setup` returned.
    #[allow(clippy::too_many_arguments)]
    pub async fn spawn_background_with_setup<F, Fut>(
        &self,
        parent_session_id: &str,
        agent_name: &str,
        task_prompt: &str,
        model_override: Option<&str>,
        working_dir: &std::path::Path,
        time_bound_secs: Option<u64>,
        setup: F,
    ) -> anyhow::Result<TaskEntry>
    where
        F: FnOnce(String) -> Fut,
        Fut: std::future::Future<Output = anyhow::Result<()>>,
    {
        self.spawn_background_mode(
            parent_session_id,
            agent_name,
            task_prompt,
            model_override,
            working_dir,
            false,
            false,
            time_bound_secs,
            None,
            self.processor.agent_config(parent_session_id).await,
            setup,
        )
        .await
    }

    /// Fire-and-forget variant of [`spawn_background`]: the task runs in the
    /// background and publishes [`Event::SubagentComplete`] like any other,
    /// but it is flagged `detached` so it is EXCLUDED from `list_agents` and
    /// `wait_agents` (explicit or omit-`task_ids` waits) and its completion is
    /// never injected into the parent session's message stream - the task is
    /// simply reaped when done. Used by the TUI `/spawn` command.
    ///
    /// [`spawn_background`]: Self::spawn_background
    pub async fn spawn_detached(
        &self,
        parent_session_id: &str,
        agent_name: &str,
        task_prompt: &str,
        model_override: Option<&str>,
        working_dir: &std::path::Path,
        time_bound_secs: Option<u64>,
    ) -> anyhow::Result<TaskEntry> {
        self.spawn_background_mode(
            parent_session_id,
            agent_name,
            task_prompt,
            model_override,
            working_dir,
            true,
            false,
            time_bound_secs,
            None,
            self.processor.agent_config(parent_session_id).await,
            |_| std::future::ready(Ok(())),
        )
        .await
    }

    /// [`Self::spawn_detached`] for a caller that reads the result: the task has a waiter
    /// from the start, so that no [`Self::drain_completed`] reaps it before, however soon
    /// it ends. The caller must call [`Self::decrement_waiter`] when it has the result.
    ///
    /// # Arguments
    ///
    /// * `parent_session_id` - the session that owns the task.
    /// * `agent_name` - the agent that runs it.
    /// * `task_prompt` - what the agent is told.
    /// * `working_dir` - the project the task runs in.
    ///
    /// # Returns
    ///
    /// The entry of the task as it was registered.
    ///
    /// # Errors
    ///
    /// Fails as [`Self::spawn_detached`] does. There is no waiter to take back then.
    pub async fn spawn_detached_watched(
        &self,
        parent_session_id: &str,
        agent_name: &str,
        task_prompt: &str,
        working_dir: &std::path::Path,
    ) -> anyhow::Result<TaskEntry> {
        self.spawn_background_mode(
            parent_session_id,
            agent_name,
            task_prompt,
            None,
            working_dir,
            true,
            true,
            None,
            None,
            self.processor.agent_config(parent_session_id).await,
            |_| std::future::ready(Ok(())),
        )
        .await
    }

    /// Runs one background turn in a session that already exists and has no
    /// parent, so a run of a scheduled job (of the app or of the config) is a session of
    /// its own (one the user can open) instead of an invisible child of a
    /// session that does not exist. The job may live in another project, so the
    /// agent and model are resolved from the config of `working_dir`.
    ///
    /// No session is created: the reservation's session is the caller's own,
    /// created with [`codemason_storage::SessionKind::Scheduled`], and the caller
    /// holds the reservation for as long as it needs the session to itself - see
    /// [`SessionReservation`]. The task is registered and reported under
    /// `parent_session_id`, the population `list_agents` and `wait_agents` read,
    /// so a scheduled run is not reported as a sub-agent of the session it runs
    /// in. The background concurrency cap does not apply, because the cap bounds
    /// how many sub-agents a model may start and a schedule is the user's own
    /// instruction.
    ///
    /// # Errors
    ///
    /// Fails when the session cannot be read, or when the task cannot be
    /// launched. The reservation is then still held by the caller, which
    /// releases it by dropping it.
    pub async fn spawn_in_session(
        &self,
        reservation: &mut SessionReservation,
        parent_session_id: &str,
        agent_name: &str,
        task_prompt: &str,
        model_override: Option<&str>,
        working_dir: &std::path::Path,
    ) -> anyhow::Result<TaskEntry> {
        let session_id = reservation.session_id().to_string();
        let launched = self
            .spawn_background_mode(
                parent_session_id,
                agent_name,
                task_prompt,
                model_override,
                working_dir,
                false,
                false,
                None,
                Some(session_id),
                Ok(self.processor.load_config_for(working_dir)),
                |_| std::future::ready(Ok(())),
            )
            .await;
        if launched.is_ok() {
            // `spawn_background_mode` recorded the run's own suspension flag in
            // the slot, so the reservation must no longer release it.
            reservation.disarm();
        }
        launched
    }

    /// Reserve `session_id` for a run about to be launched in it, or refuse when
    /// a run is already going there.
    ///
    /// The reservation is taken *before* the caller decides anything about the
    /// session (whether its history is still being written, whether to reset it)
    /// and held across the launch, so two fires - a scheduled one and a manual
    /// `Run now`, say - cannot both pass that decision and start concurrent turns
    /// in the one session. It uses the same map as [`Self::resume_detached`] and
    /// the agent loop's suspension checks, so a reservation is visible to them as
    /// "a task is running in this session".
    ///
    /// # Errors
    ///
    /// Returns a message when a task (or another reservation) already holds the
    /// session.
    pub fn reserve_session(&self, session_id: &str) -> anyhow::Result<SessionReservation> {
        match self.suspend_flags.entry(session_id.to_string()) {
            dashmap::mapref::entry::Entry::Occupied(_) => anyhow::bail!(
                "a run is already going in that session; wait for it to finish, or stop it"
            ),
            dashmap::mapref::entry::Entry::Vacant(slot) => {
                slot.insert(Arc::new(AtomicBool::new(false)));
            }
        }
        Ok(SessionReservation {
            suspend_flags: Arc::clone(&self.suspend_flags),
            session_id: session_id.to_string(),
            held: true,
        })
    }

    /// Run one more turn in an existing, finished child session as a detached
    /// background task.
    ///
    /// Used to keep talking to a team leader after its run ended: the turn
    /// follows the detached contract - the result is never injected into the
    /// parent session and the task is excluded from `list_agents` /
    /// `wait_agents`. The parent is the one recorded on the child session. The
    /// background concurrency cap is not applied: the session already exists
    /// and the user, not a model, started the turn.
    ///
    /// # Arguments
    /// * `child_session_id` - the existing child session to run in.
    /// * `agent_name` - the agent to run (e.g. `team-leader`).
    /// * `text` - the user's message, used as the turn's prompt.
    ///
    /// # Returns
    /// The id of the new detached task.
    ///
    /// # Errors
    /// Fails when the session is unknown or has no parent, when a task is
    /// already running in it (use [`Self::send_to_session`] instead), or when
    /// the turn cannot be launched.
    pub async fn resume_detached(
        &self,
        child_session_id: &str,
        agent_name: &str,
        text: &str,
    ) -> anyhow::Result<String> {
        // Reserve the session atomically: a `contains_key` check followed by the
        // later `insert` in `spawn_background_mode` leaves a gap across awaits in
        // which two resumes (or a resume and a send) could both pass the guard
        // and run two tasks in one session. `spawn_background_mode` replaces the
        // reservation with the live flag once the task is registered.
        match self.suspend_flags.entry(child_session_id.to_string()) {
            dashmap::mapref::entry::Entry::Occupied(_) => {
                anyhow::bail!("a sub-agent task is already running in '{child_session_id}'");
            }
            dashmap::mapref::entry::Entry::Vacant(slot) => {
                slot.insert(Arc::new(AtomicBool::new(false)));
            }
        }
        let launched = self
            .launch_resumed(child_session_id, agent_name, text)
            .await;
        if launched.is_err() {
            // Every failure happens before the task is registered, so the
            // reservation is still ours to release.
            self.suspend_flags.remove(child_session_id);
        }
        launched
    }

    /// The fallible part of [`Self::resume_detached`], run once the session is
    /// reserved. Returns the new detached task id.
    async fn launch_resumed(
        &self,
        child_session_id: &str,
        agent_name: &str,
        text: &str,
    ) -> anyhow::Result<String> {
        let session = self
            .processor
            .session_manager
            .get_session(child_session_id)?
            .ok_or_else(|| anyhow::anyhow!("session '{child_session_id}' not found"))?;
        let parent = session
            .parent_id
            .clone()
            .ok_or_else(|| anyhow::anyhow!("session '{child_session_id}' has no parent"))?;
        let entry = self
            .spawn_background_mode(
                &parent,
                agent_name,
                text,
                None,
                &session.directory,
                true,
                false,
                None,
                Some(child_session_id.to_string()),
                self.processor.agent_config(child_session_id).await,
                |_| std::future::ready(Ok(())),
            )
            .await?;
        Ok(entry.id)
    }

    /// Shared implementation for [`spawn_background`] / [`spawn_detached`] /
    /// [`spawn_background_with_setup`]. `detached` toggles whether the task
    /// participates in the wait/list surface (see [`TaskEntry::detached`]);
    /// `watched` registers it with a waiter (see [`Self::spawn_detached_watched`]);
    /// `setup` runs on the new child session id before the task is registered. An error
    /// in `config` refuses the task, but only after the limit has.
    #[allow(clippy::too_many_arguments)]
    async fn spawn_background_mode<F, Fut>(
        &self,
        parent_session_id: &str,
        agent_name: &str,
        task_prompt: &str,
        model_override: Option<&str>,
        working_dir: &std::path::Path,
        detached: bool,
        watched: bool,
        time_bound_secs: Option<u64>,
        existing_child: Option<String>,
        config: anyhow::Result<Arc<Config>>,
        setup: F,
    ) -> anyhow::Result<TaskEntry>
    where
        F: FnOnce(String) -> Fut,
        Fut: std::future::Future<Output = anyhow::Result<()>>,
    {
        // Check concurrency limit (a resume of an existing session is exempt). The occupancy comes from the same
        // `limit_report` that `list_agents` reports, so a refusal and a listing
        // can never disagree (FR-011, FR-029).
        let report = self.limit_report().await;

        if existing_child.is_none() && report.headroom == 0 {
            // FR-010: the refusal is branchable, so it carries a stable
            // machine-readable reason (`limit_reached`) that `new_agent` lifts
            // into the tool error a caller actually sees.
            // FR-029: the message names the limit, the occupancy and the tasks
            // occupying it, so the caller can cancel a specific one (FR-030: a
            // suspended task is still in that list, so cancelling - not
            // suspending - is what frees a slot).
            anyhow::bail!(
                "{}",
                crate::tool::param_schema::prefixed(
                    crate::tool::new_agent::REASON_LIMIT_REACHED,
                    &format!(
                        "Maximum concurrent background tasks ({}) reached, {} in use \
                         ({}) with no headroom. Wait for a running task to complete \
                         or cancel one (suspending does not free a slot).",
                        report.limit,
                        report.occupancy,
                        if report.occupying_ids.is_empty() {
                            "no occupying task ids".to_string()
                        } else {
                            format!("occupying: {}", report.occupying_ids.join(", "))
                        }
                    )
                )
            );
        }

        let config = config?;

        // D4 fix: Generate human-readable task ID based on agent name
        // e.g., "explore-a1b2c3d4" instead of full UUID
        let task_id = make_task_id(agent_name);

        // Create isolated session, or reuse the existing one for a resume.
        let child_session = if let Some(existing) = existing_child.as_deref() {
            self.processor
                .session_manager
                .get_session(existing)?
                .ok_or_else(|| anyhow::anyhow!("session '{existing}' not found"))?
        } else {
            self.processor.session_manager.create_child_session(
                working_dir.to_path_buf(),
                parent_session_id,
                codemason_storage::SessionKind::Subagent,
            )?
        };
        let child_sid = child_session.id.clone();
        if existing_child.is_none()
            && let Err(e) = setup(child_sid.clone()).await
        {
            if let Err(del) = self.processor.session_manager.delete_session(&child_sid) {
                tracing::warn!(session = %child_sid, error = %del,
                    "failed to delete the child session of a refused spawn");
            }
            return Err(e);
        }
        // The child session's own directory is the project root this
        // sub-agent actually runs in, so `log/subagents/` must be resolved
        // against it - resolving against the PARENT's session directory
        // wrote the report somewhere the child's `working_dir` never
        // implied. Empty (in-memory test storage) falls back to the
        // caller-supplied `working_dir`.
        let report_dir = if child_session.directory.as_os_str().is_empty() {
            working_dir.to_path_buf()
        } else {
            child_session.directory
        };

        // Register task entry
        let model = self.resolve_subagent_model(
            agent_name,
            model_override,
            working_dir,
            &config,
            "background agent",
        );
        let mut entry = build_task_entry(
            &task_id,
            parent_session_id,
            &child_sid,
            agent_name,
            task_prompt,
            true,
            detached,
            time_bound_secs,
            model,
        );
        entry.waiter_count = u32::from(watched);
        self.tasks.insert(task_id.clone(), entry.clone());
        // P-11: mark that there is at least one pending background task so
        // the agent loop's `drain_completed` call is not skipped. A detached
        // task's completion is only reaped (it is never injected), but the
        // flag must still trip `drain_completed` so the entry is removed.
        self.has_pending_background.store(true, Ordering::Relaxed);

        let cancel_flag = Arc::new(AtomicBool::new(false));
        self.cancel_flags
            .insert(task_id.clone(), cancel_flag.clone());
        self.suspend_flags
            .insert(child_sid.clone(), Arc::new(AtomicBool::new(false)));

        // Publish start event
        self.event_bus.publish(Event::SubagentStart {
            session_id: parent_session_id.to_string(),
            task_id: task_id.clone(),
            child_session_id: child_sid.clone(),
            agent: agent_name.to_string(),
            task: truncate_str(task_prompt, 200).into_owned(),
            background: true,
            // FR-020: the consumer projects the execution contract from this
            // flag, so a detached run must announce itself as detached.
            detached,
        });

        // Clone everything needed for the background task
        let parent_sid = parent_session_id.to_string();
        let agent = agent_name.to_string();
        let prompt = task_prompt.to_string();
        let model = model_override.map(std::string::ToString::to_string);
        let event_bus = self.event_bus.clone();
        let tasks = self.tasks.clone();
        let cancel_flags = self.cancel_flags.clone();
        let suspend_flags = self.suspend_flags.clone();
        let inboxes = self.inboxes.clone();
        let processor = self.processor.clone();
        let background_timeout_secs = self.background_timeout_secs;
        let tid = task_id.clone();
        let csid = child_sid.clone();
        // Copies retained for the completion block (the agent-resolution
        // closure takes ownership of `agent` / `prompt`).
        let csid_for_reason = csid.clone();
        let agent_label = agent_name.to_string();
        let task_prompt_str = task_prompt.to_string();
        let working_dir_buf = working_dir.to_path_buf();
        let cancel_flag_outer = cancel_flag.clone();
        let pending_background = Arc::clone(&self.has_pending_background);

        tokio::spawn(async move {
            let start = Instant::now();

            // Run the sub-agent logic in a nested task so that panics inside
            // process_message (or agent resolution) are caught as a JoinError
            // rather than silently aborting this background task and leaving
            // the parent wait_agents call stalled forever.
            let csid_inner = csid.clone();
            let processor_inner = processor.clone();
            // Peek at the agent's role up front: it decides whether the
            // configured background cap applies. The inner task resolves
            // again, so a resolution error or panic is still reported from
            // there; a panic here just falls back to the capped role.
            let role = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
                crate::agent::resolve_agent_with_customs_and_model(
                    &agent,
                    &config,
                    &working_dir_buf,
                    &processor.provider_registry,
                )
                .map_or(crate::agent::AgentRole::Standard, |a| a.role)
            }))
            .unwrap_or(crate::agent::AgentRole::Standard);
            let inner = tokio::spawn(async move {
                let mut agent_info = match crate::agent::resolve_agent_with_customs_and_model(
                    &agent,
                    &config,
                    &working_dir_buf,
                    &processor_inner.provider_registry,
                ) {
                    Ok(a) => Arc::unwrap_or_clone(a),
                    Err(e) => return Err(e),
                };
                agent_info.mode = AgentMode::Subagent;
                agent_info.stall_timeout_secs = Some(background_timeout_secs);

                apply_model_override(
                    &mut agent_info,
                    model.as_deref(),
                    &processor_inner,
                    "background agent",
                );

                processor_inner
                    .process_message(&csid_inner, &prompt, &agent_info, cancel_flag.clone())
                    .await
                    .map(|msg| subagent_deliverable_text(&msg))
            });

            // The per-call bound may only tighten the configured budget
            // (FR-017); a team leader has no configured cap (see
            // `await_background_inner`).
            let (result, hit_bound) = await_background_inner(
                inner,
                role,
                time_bound_secs,
                background_timeout_secs,
                &cancel_flag_outer,
            )
            .await;

            let duration_ms = start.elapsed().as_millis() as u64;

            match result {
                Ok(_)
                    if matches!(
                        processor.last_message_end_reason(&csid_for_reason),
                        Some(FinishReason::Cancelled)
                    ) =>
                {
                    // The loop returns `Ok` for a cancelled turn; record it as
                    // the cancel it was, exactly as the cancelled `Err` arm
                    // below does, not as a successful completion.
                    if let Some(mut entry) = tasks.get_mut(&tid) {
                        entry.status = TaskStatus::Cancelled;
                        entry.completed_at = Some(Utc::now());
                    }
                    cancel_flags.remove(&tid);
                    if let Some(child) = tasks.get(&tid).map(|e| e.child_session_id.clone()) {
                        // Inbox first: a resume reserves the suspend flag
                        // before it opens the inbox, so removing the flag
                        // first could delete a resume's fresh inbox.
                        inboxes.remove(&child);
                        suspend_flags.remove(&child);
                    }
                    event_bus.publish(Event::SubagentCancelled {
                        session_id: parent_sid,
                        task_id: tid,
                    });
                }
                Ok(response) => {
                    let summary = truncate_str(&response, 2000).into_owned();
                    // The report body is built once, as the shared `Arc<str>` the
                    // task entry below stores: persistence streams that same
                    // allocation into the temp file, so writing the report never
                    // doubles it while `response` is still live.
                    let full_report: Arc<str> = Arc::from(response.as_str());
                    // Report the real loop outcome: before this fix every
                    // successful completion was hard-coded "stop", so a run
                    // cut by the provider's silent end-of-stream still
                    // claimed a healthy finish. The label comes from the one
                    // shared mapping (`finish_reason_label`) so the event and
                    // the `report_status` below can never disagree.
                    let reason = processor.last_message_end_reason(&csid_for_reason);
                    let finish_reason = reason
                        .as_ref()
                        .map_or("stop", crate::session::finish_reason_label);
                    let report_status = ReportStatus::from_finish_reason_label(finish_reason);
                    // Persist the FULL untruncated output so the
                    // `output_file` recovery path documented for
                    // `wait_agents`/`list_agents` actually exists - before
                    // this fix `output_file` was always `None` and no
                    // `log/subagents/<task-id>.md` was ever written.
                    let output_file = persist_task_output(
                        &report_dir,
                        &tid,
                        &agent_label,
                        &task_prompt_str,
                        duration_ms,
                        &full_report,
                    );
                    // ANTIPAT: the report is the documented durable recovery
                    // path (`TaskEntry::output_file`), so a silent `None` made
                    // report loss invisible. Warn with the concrete path that
                    // could not be written.
                    if output_file.is_none() {
                        tracing::warn!(
                            task_id = %tid,
                            dir = %report_dir.join("log").join("subagents").display(),
                            "sub-agent report could not be persisted; the result is only \
                             available in memory and will not survive a restart"
                        );
                    }
                    {
                        if let Some(mut entry) = tasks.get_mut(&tid) {
                            entry.status = TaskStatus::Completed;
                            entry.result = Some(Arc::clone(&full_report));
                            entry.completed_at = Some(Utc::now());
                            entry.output_file = output_file.clone();
                            entry.report_status = report_status;
                        }
                    }
                    cancel_flags.remove(&tid);
                    if let Some(child) = tasks.get(&tid).map(|e| e.child_session_id.clone()) {
                        // Inbox first: a resume reserves the suspend flag
                        // before it opens the inbox, so removing the flag
                        // first could delete a resume's fresh inbox.
                        inboxes.remove(&child);
                        suspend_flags.remove(&child);
                    }
                    event_bus.publish(Event::SubagentComplete {
                        session_id: parent_sid,
                        task_id: tid,
                        child_session_id: csid,
                        summary,
                        success: true,
                        duration_ms,
                        finish_reason: finish_reason.to_string(),
                        status: TaskStatus::Completed.as_str().to_string(),
                        output_file,
                    });
                }
                Err(e) => {
                    // A cancellation that surfaced as an error (see
                    // `is_cancel_error` for what that matches).
                    let is_cancelled = is_cancel_error(&e);
                    let error_msg = e.to_string();
                    {
                        if let Some(mut entry) = tasks.get_mut(&tid) {
                            if is_cancelled {
                                entry.status = TaskStatus::Cancelled;
                            } else if hit_bound {
                                // A per-call bound expiry is its own terminal
                                // state (FR-017, FR-034), so a caller can tell
                                // "ran too long" from "errored".
                                entry.status = TaskStatus::TimedOut;
                                entry.error = Some(Arc::from(error_msg.as_str()));
                            } else {
                                entry.status = TaskStatus::Failed;
                                entry.error = Some(Arc::from(error_msg.as_str()));
                            }
                            entry.completed_at = Some(Utc::now());
                        }
                    }
                    cancel_flags.remove(&tid);
                    if let Some(child) = tasks.get(&tid).map(|e| e.child_session_id.clone()) {
                        // Inbox first: a resume reserves the suspend flag
                        // before it opens the inbox, so removing the flag
                        // first could delete a resume's fresh inbox.
                        inboxes.remove(&child);
                        suspend_flags.remove(&child);
                    }

                    if is_cancelled {
                        event_bus.publish(Event::SubagentCancelled {
                            session_id: parent_sid,
                            task_id: tid,
                        });
                    } else {
                        event_bus.publish(Event::SubagentComplete {
                            session_id: parent_sid,
                            task_id: tid,
                            child_session_id: csid,
                            summary: format!("Error: {error_msg}"),
                            success: false,
                            duration_ms,
                            finish_reason: "error".to_string(),
                            status: if hit_bound {
                                TaskStatus::TimedOut
                            } else {
                                TaskStatus::Failed
                            }
                            .as_str()
                            .to_string(),
                            output_file: None,
                        });
                    }
                }
            }
            // Re-arm the drain fast-path flag now that this task has settled:
            // a drain that ran while the task was still live may have cleared
            // it, and without this the result would never be injected or
            // reaped until unrelated work set the flag again.
            pending_background.store(true, Ordering::Relaxed);
        });

        Ok(entry)
    }

    /// Cancels a running task by setting its cancel flag.
    pub async fn cancel_agent(&self, task_id: &str) -> anyhow::Result<()> {
        // PERF (FR-016): DashMap - get returns a short-lived shard guard.
        if let Some(flag) = self.cancel_flags.get(task_id) {
            flag.store(true, Ordering::Relaxed);
            tracing::info!(task_id, "Cancel requested for sub-agent task");
            Ok(())
        } else {
            anyhow::bail!("Task '{task_id}' not found or already completed")
        }
    }
    /// Suspend a running sub-agent task (cooperative pause).
    ///
    /// Sets the task's suspend flag and marks the entry `Suspended`; the
    /// agent loop parks the turn at its next inter-step safe point - no
    /// further LLM request, no further tool execution - until
    /// [`AgentManager::resume_task`] clears the flag. Suspension takes
    /// effect only between steps: the LLM call or tool execution in progress
    /// when the request lands finishes first. A task already suspended is an
    /// idempotent no-op; a finished or terminating task is rejected.
    ///
    /// A suspended BACKGROUND task keeps consuming its
    /// `background_timeout_secs` wall-clock budget; a suspension longer than
    /// the remaining budget ends in the normal timeout error.
    pub async fn suspend_task(&self, task_id: &str) -> anyhow::Result<()> {
        // The status check and the status write happen under ONE shard guard:
        // a task that finished between a separate check and write would
        // otherwise be overwritten back to `Suspended` and never settle. The
        // guard is dropped before the publish.
        let (child, parent) = {
            let mut entry = self
                .tasks
                .get_mut(task_id)
                .ok_or_else(|| anyhow::anyhow!("Task '{task_id}' not found"))?;
            if entry.status == TaskStatus::Suspended {
                return Ok(()); // Already parked: idempotent no-op.
            }
            if !matches!(entry.status, TaskStatus::Running) {
                anyhow::bail!("Task '{task_id}' is not running (status: {})", entry.status);
            }
            entry.status = TaskStatus::Suspended;
            // The flag is stored while the task guard is still held, so a
            // concurrent resume (which takes the same guard) can never see
            // `Suspended` with the flag not yet set and leave a `running`
            // task parked.
            if let Some(flag) = self.suspend_flags.get(&entry.child_session_id) {
                flag.store(true, Ordering::Relaxed);
            }
            (
                entry.child_session_id.clone(),
                entry.parent_session_id.clone(),
            )
        };
        self.event_bus.publish(Event::SubagentSuspended {
            session_id: parent,
            task_id: task_id.to_string(),
            child_session_id: child,
        });
        tracing::info!(task_id, "Sub-agent suspend requested");
        Ok(())
    }

    /// Resume a previously suspended sub-agent task.
    ///
    /// Clears the suspend flag so the parked agent loop continues at the next
    /// safe point, and marks the entry `Running`. Resuming a task that is not
    /// suspended but still running is an idempotent no-op; resuming an
    /// unknown or finished task is rejected.
    pub async fn resume_task(&self, task_id: &str) -> anyhow::Result<()> {
        // Check and write under one shard guard, for the same reason as
        // `suspend_task`.
        let (child, parent) = {
            let mut entry = self
                .tasks
                .get_mut(task_id)
                .ok_or_else(|| anyhow::anyhow!("Task '{task_id}' not found"))?;
            match entry.status {
                TaskStatus::Suspended => {}
                TaskStatus::Running => return Ok(()), // Never parked: no-op.
                _ => anyhow::bail!(
                    "Task '{task_id}' is not suspended (status: {})",
                    entry.status
                ),
            }
            entry.status = TaskStatus::Running;
            // Cleared under the task guard, for the same reason as in
            // `suspend_task`.
            if let Some(flag) = self.suspend_flags.get(&entry.child_session_id) {
                flag.store(false, Ordering::Relaxed);
            }
            (
                entry.child_session_id.clone(),
                entry.parent_session_id.clone(),
            )
        };
        self.event_bus.publish(Event::SubagentResumed {
            session_id: parent,
            task_id: task_id.to_string(),
            child_session_id: child,
        });
        tracing::info!(task_id, "Sub-agent resume requested");
        Ok(())
    }

    /// The suspend flag for a sub-agent CHILD session, if one is registered.
    ///
    /// The session processor's loop consults this at each inter-step safe
    /// point; when the returned flag is set the loop parks until
    /// [`AgentManager::resume_task`] clears it. Returns `None` for sessions
    /// that were not spawned by this manager (plain chat turns, ACP and
    /// remote dispatch), which makes the check a cheap no-op there.
    pub fn suspend_flag_for_session(&self, child_session_id: &str) -> Option<Arc<AtomicBool>> {
        self.suspend_flags
            .get(child_session_id)
            .map(|flag| Arc::clone(flag.value()))
    }

    /// Open the inbox of the sub-agent running in `child_session_id`. Called
    /// by the agent loop when it starts, so only children whose turns run
    /// through that loop (not ACP- or remote-backed ones) accept messages.
    /// Sessions not spawned by this manager are ignored.
    pub fn open_inbox(&self, child_session_id: &str) {
        if self.suspend_flags.contains_key(child_session_id) {
            self.inboxes
                .entry(child_session_id.to_string())
                .or_default();
        }
    }

    /// Queue a user message for the running sub-agent whose child session is
    /// `child_session_id`; the agent loop delivers it at its next inter-step
    /// safe point (or before it would end the turn).
    ///
    /// # Errors
    ///
    /// Fails with reason `task_not_found` when no sub-agent loop is running in
    /// that session (none was spawned there, it has finished, or its backend
    /// has no agent loop); the caller may then use [`Self::resume_detached`].
    pub fn send_to_session(&self, child_session_id: &str, text: &str) -> anyhow::Result<()> {
        let Some(mut queued) = self.inboxes.get_mut(child_session_id) else {
            return Err(crate::tool::param_schema::reason_error(
                crate::tool::new_agent::REASON_TASK_NOT_FOUND,
                format!("no running sub-agent loop accepts messages in '{child_session_id}'"),
            ));
        };
        queued.messages.push(text.to_string());
        queued.notify.notify_one();
        Ok(())
    }

    /// The cancel flag of the running task `task_id`, which stops its turn
    /// when set; `None` once the task has finished.
    pub fn cancel_flag_for_task(&self, task_id: &str) -> Option<Arc<AtomicBool>> {
        self.cancel_flags
            .get(task_id)
            .map(|flag| Arc::clone(flag.value()))
    }

    /// Whether user messages are waiting for the sub-agent in
    /// `child_session_id`.
    pub fn has_inbox(&self, child_session_id: &str) -> bool {
        self.inboxes
            .get(child_session_id)
            .is_some_and(|queued| !queued.messages.is_empty())
    }

    /// The signal [`AgentManager::send_to_session`] fires when a message is
    /// queued for `child_session_id`; `None` when that session has no open
    /// inbox. Handed to the sub-agent's tools as `user_input_pending`.
    pub fn inbox_notify(&self, child_session_id: &str) -> Option<Arc<tokio::sync::Notify>> {
        self.inboxes
            .get(child_session_id)
            .map(|queued| Arc::clone(&queued.notify))
    }

    /// Remove and return the user messages waiting for the sub-agent in
    /// `child_session_id`, oldest first; empty for sessions with none.
    pub fn take_inbox(&self, child_session_id: &str) -> Vec<String> {
        self.inboxes
            .get_mut(child_session_id)
            .map(|mut queued| std::mem::take(&mut queued.messages))
            .unwrap_or_default()
    }

    /// Kill a running or suspended task (forcible termination).
    ///
    /// M7-T2: the cancel flag is set through the `DashMap` entry atomically so
    /// the cancel signal is never lost; the 10-second force-kill escalation
    /// path remains for tasks that don't observe the flag in time.
    pub async fn kill_task(&self, task_id: &str) -> anyhow::Result<()> {
        // PERF (FR-016): DashMap - get_mut returns a short-lived shard guard.
        let mut entry = self
            .tasks
            .get_mut(task_id)
            .ok_or_else(|| anyhow::anyhow!("Task '{task_id}' not found"))?;
        if entry.status.is_terminal() {
            anyhow::bail!("Task '{task_id}' is already finished");
        }
        entry.status = TaskStatus::Terminating;
        let parent = entry.parent_session_id.clone();
        let child = entry.child_session_id.clone();
        drop(entry);

        // PERF (FR-016): DashMap - no async write guard needed; the cancel
        // flag is set atomically regardless of shard contention.
        {
            if let Some(cf) = self.cancel_flags.get(task_id) {
                cf.store(true, Ordering::Relaxed);
            }
        }

        self.event_bus.publish(Event::SubagentKilled {
            session_id: parent.clone(),
            task_id: task_id.to_string(),
            child_session_id: child.clone(),
            force: false,
        });
        tracing::info!(task_id, "Sub-agent kill requested");
        // Force-kill escalation after 10 seconds
        let tasks2 = self.tasks.clone();
        let flags2 = self.cancel_flags.clone();
        let eb2 = self.event_bus.clone();
        let tid = task_id.to_string();
        tokio::spawn(async move {
            tokio::time::sleep(tokio::time::Duration::from_secs(10)).await;
            // PERF (FR-016): DashMap - get_mut returns a short-lived guard.
            // The escalation is only relevant while the task is still
            // terminating: a task that completed (or was already reaped)
            // must not receive a spurious force-kill event.
            if let Some(mut entry) = tasks2.get_mut(&tid) {
                if entry.status == TaskStatus::Terminating {
                    entry.status = TaskStatus::Failed;
                    entry.error = Some(Arc::from("Force-killed after timeout"));
                    entry.completed_at = Some(Utc::now());
                    flags2.remove(&tid);
                    eb2.publish(Event::SubagentKilled {
                        session_id: parent,
                        task_id: tid,
                        child_session_id: child,
                        force: true,
                    });
                }
            }
        });
        Ok(())
    }

    /// Returns a snapshot of a specific task.
    pub async fn get_task(&self, task_id: &str) -> Option<TaskEntry> {
        self.tasks.get(task_id).map(|r| r.value().clone())
    }

    /// Returns all tasks for a given parent session.
    ///
    /// Detached (fire-and-forget) tasks are excluded: they are not part of
    /// the delegation pipeline so `list_agents` / `wait_agents` should not
    /// see them.
    pub async fn list_agents(&self, parent_session_id: &str) -> Vec<TaskEntry> {
        self.tasks
            .iter()
            .filter(|r| r.parent_session_id == parent_session_id && !r.detached)
            .map(|r| r.value().clone())
            .collect()
    }

    /// Returns the count of currently running background tasks.
    pub async fn running_background_count(&self) -> usize {
        self.tasks.iter().filter(|r| occupies_limit(r)).count()
    }

    /// Returns the configured background concurrency limit
    /// (`experimental.max_background_agents`).
    #[must_use]
    pub fn max_background(&self) -> usize {
        self.max_background
    }

    /// Returns the background limit, the occupancy, the remaining headroom and
    /// the ids occupying the limit, as one consistent snapshot (FR-011).
    ///
    /// The scan is the same `DashMap` iteration the spawn path performs and the
    /// occupancy is computed by the same `occupies_limit` predicate, so the
    /// number a listing reports can never disagree with the number the spawn
    /// refusal enforces (NFR-003: no storage read is added).
    ///
    /// Occupancy counts every task that `occupies a slot`,
    /// whatever its parent session - the limit is manager-wide, so a report
    /// that described only one session would overstate the headroom.
    ///
    /// A `suspended` background task counts the same as a `running` one
    /// (FR-030): it keeps its wall-clock budget and can resume at any time, so
    /// suspending a task frees no headroom and only cancellation does.
    pub async fn limit_report(&self) -> BackgroundLimitReport {
        let mut occupying_ids = Vec::new();
        for record in self.tasks.iter() {
            if occupies_limit(&record) {
                occupying_ids.push(record.id.clone());
            }
        }
        let occupancy = occupying_ids.len();
        // A limit lowered at runtime (config reload) can leave occupancy above
        // it; headroom saturates at zero rather than reporting a negative
        // number of free slots.
        let headroom = self.max_background.saturating_sub(occupancy);
        BackgroundLimitReport {
            limit: self.max_background,
            occupancy,
            headroom,
            occupying_ids,
        }
    }

    /// Returns a snapshot of every task entry in the map, regardless of
    /// parent session or status.
    ///
    /// Used by the TUI to reconcile its event-driven `active_tasks` view
    /// after a broadcast-channel `Lagged` burst drops `SubagentStart` /
    /// `SubagentComplete` events: this map is the authoritative record of
    /// sub-agent lifecycle, so re-reading it repairs any divergence between
    /// the UI's tracked list and the actual running agents.
    pub async fn tasks_snapshot(&self) -> Vec<TaskEntry> {
        self.tasks_now()
    }

    /// [`Self::tasks_snapshot`] for a caller that cannot await.
    ///
    /// The task map is a `DashMap`, so reading it needs no runtime. The
    /// session-delete guard is such a caller: it has to know what is still
    /// executing in a session *before* it deletes the row, and it runs on the UI
    /// thread, where it cannot `await` the registry. It must read the live
    /// registry rather than only the app's event-driven `active_tasks` mirror,
    /// because that mirror only learns about runs whose start event named a
    /// session it tracks - a scheduled run is addressed to the scheduler, so a scheduled
    /// session deleted before the periodic reconciliation would otherwise have
    /// its run left executing against a session that no longer exists.
    #[must_use]
    pub fn tasks_now(&self) -> Vec<TaskEntry> {
        self.tasks.iter().map(|r| r.value().clone()).collect()
    }

    /// Seed the registry with one task entry and its cancel flag, returning
    /// the flag so a test can observe whether a cancellation reached
    /// [`AgentManager::cancel_agent`] (spec `agentssetup` T-018).
    ///
    /// The real registry is only populated by actually running a sub-agent,
    /// which needs a live provider - so a control-surface test (`/cancel`
    /// delegation in `codemason-tui`, FR-023) cannot exercise the registry
    /// through a public API. This is a test-only hook: `#[doc(hidden)]`, never
    /// reachable from an agent or a route, and it registers exactly the state
    /// `spawn_background_mode` would have registered for a running task.
    #[doc(hidden)]
    pub fn insert_task_for_test(&self, entry: TaskEntry) -> Arc<AtomicBool> {
        let flag = Arc::new(AtomicBool::new(false));
        self.cancel_flags
            .insert(entry.id.clone(), Arc::clone(&flag));
        self.tasks.insert(entry.id.clone(), entry);
        flag
    }

    /// Cancels all running tasks for a given parent session.
    pub async fn cancel_all(&self, parent_session_id: &str) {
        // PERF (FR-016): DashMap - iterate tasks; for each running task,
        // look up its cancel flag by task ID. No global read lock held
        // across both maps.
        for entry in self.tasks.iter() {
            // A suspended task is still live and parked waiting for a resume;
            // skipping it would leave it parked forever after cleanup.
            if entry.parent_session_id == parent_session_id
                && matches!(entry.status, TaskStatus::Running | TaskStatus::Suspended)
                && let Some(flag) = self.cancel_flags.get(entry.key())
            {
                flag.store(true, Ordering::Relaxed);
                tracing::info!(
                    task_id = entry.key(),
                    "Cancelling sub-agent task (session cleanup)"
                );
            }
        }
    }

    /// Cancels the running and suspended tasks of `root_session_id` and of
    /// every session below it. [`Self::cancel_all`] reaches direct children
    /// only.
    ///
    /// The tree comes from the stored sessions, because a finished task that
    /// [`Self::drain_completed`] removed can have left agents running below
    /// it. The registered tasks are followed as well: they cover a session
    /// created since that read, and are all there is when the read fails.
    pub async fn cancel_tree(&self, root_session_id: &str) {
        let root = root_session_id.to_string();
        let stored = self
            .processor
            .storage_op(move |storage| storage.session_tree_ids(&root))
            .await
            .unwrap_or_else(|error| {
                tracing::warn!(
                    session_id = %root_session_id,
                    error = %error,
                    "could not read the session tree; cancelling the tasks still registered"
                );
                Vec::new()
            });
        let tasks = self.tasks_snapshot().await;
        let mut visited = HashSet::new();
        let mut pending: Vec<&str> = stored.iter().map(String::as_str).collect();
        pending.push(root_session_id);
        while let Some(session_id) = pending.pop() {
            if !visited.insert(session_id) {
                continue;
            }
            self.cancel_all(session_id).await;
            pending.extend(
                tasks
                    .iter()
                    .filter(|task| task.parent_session_id == session_id)
                    .map(|task| task.child_session_id.as_str()),
            );
        }
    }

    /// Returns completed background tasks that have not yet been reported
    /// to the parent session, and marks them as reported.
    ///
    /// This is called by the processor loop between iterations to inject
    /// background task results into the conversation.
    ///
    /// Note: Tasks with waiter_count > 0 are skipped because they are being
    /// actively waited on via wait_agents tool and should not be redundantly
    /// injected into the conversation.
    pub async fn drain_completed(&self, parent_session_id: &str) -> Vec<TaskEntry> {
        // P-11: fast path - if no background tasks have ever been spawned,
        // skip the lock acquisition and map scan entirely.
        if !self.has_pending_background.load(Ordering::Relaxed) {
            return Vec::new();
        }
        // PERF (FR-016): DashMap - iter_mut yields short-lived RefMut
        // guards one shard at a time. No global write lock held across
        // the entire scan.
        // Only TERMINAL tasks are drained: a `suspended` or `terminating` task
        // is still live, and treating it as finished would inject an empty
        // "completion" and then reap the entry, so a later resume reports
        // "not found" and the real result is lost.
        let mut completed = Vec::new();
        for mut entry in self.tasks.iter_mut() {
            if entry.parent_session_id == parent_session_id
                && entry.background
                && !entry.reported
                && entry.status.is_terminal()
                && entry.waiter_count == 0
            {
                entry.reported = true;
                // Detached tasks (fire-and-forget /spawn) are reaped but
                // never injected into the conversation - dropping them here
                // is the designed behavior.
                if !entry.detached {
                    completed.push(entry.clone());
                }
            }
        }
        // P-11: clear the flag when no unreported background tasks remain
        // for this parent, so subsequent loop steps skip the lock+scan.
        // R-2: Reap completed, reported, non-running entries with no active
        // waiters so the DashMap does not grow without bound. Each entry holds
        // its full `result: Arc<str>` (up to 32 KB) and prompt string; without
        // reaping, every sub-agent ever spawned stays in memory for the
        // process lifetime. The reap is scoped to the same parent so a
        // concurrent drain from another parent cannot swallow this parent's
        // reported-but-not-yet-injected result.
        // The `any` scan and the `retain` share the same predicate family, so
        // they are fused into a single pass: `retain` reaps same-parent
        // entries, folding `still_pending` (same-parent, background,
        // unreported, non-running) out of the survivors.
        let mut still_pending = false;
        let mut reaped: Vec<TaskEntry> = Vec::new();
        self.tasks.retain(|_k, e| {
            let same_parent = e.parent_session_id == parent_session_id;
            if same_parent && e.reported && e.status.is_terminal() && e.waiter_count == 0 {
                // Reportable and drained: reap, keeping a payload-free record
                // so a frontend whose completion event was dropped can still
                // learn that this task finished ([`Self::reconcile_snapshot`]).
                reaped.push(reaped_record(e));
                return false;
            }
            // The flag is manager-wide, so it may only be cleared when NO
            // survivor of ANY parent still needs a drain: a background task
            // that is live or not yet injected, or a reported entry waiting to
            // be reaped. Scoping this to one parent cleared the flag under
            // another parent's pending result, and ignoring live tasks
            // cleared it while they ran, so their results were never drained.
            if (e.background && !e.reported) || (e.reported && e.status.is_terminal()) {
                still_pending = true;
            }
            true
        });
        if !still_pending {
            self.has_pending_background.store(false, Ordering::Relaxed);
        }
        self.remember_reaped(reaped);
        completed
    }

    /// Keep the records of the tasks just reaped, then evict whatever a
    /// snapshot has already carried.
    ///
    /// Called from [`Self::drain_completed`] after the reap itself, never while
    /// a task-map shard is held: the records log is a separate lock, and
    /// nesting it inside `DashMap::retain` would widen the window a task-map
    /// reader waits on to cover work that does not touch the map.
    fn remember_reaped(&self, reaped: Vec<TaskEntry>) {
        if reaped.is_empty() {
            return;
        }
        let mut log = self.recently_finished.lock();
        let carried_at = log.snapshots;
        for entry in reaped {
            log.records.push_back(ReapedRecord { carried_at, entry });
        }
        log.purge();
    }

    /// The records of the tasks this registry has reaped, oldest first.
    ///
    /// A task id is unique per spawn, so a record can only ever match the row
    /// painted for its own run: a stale record is never mistaken for a newer
    /// task, which is why a record may outlive the row it retires.
    #[must_use]
    pub fn recently_finished(&self) -> Vec<TaskEntry> {
        self.recently_finished
            .lock()
            .records
            .iter()
            .map(|record| record.entry.clone())
            .collect()
    }

    /// The registry as a frontend's repair pass must see it: the live tasks
    /// plus the records of the tasks it has already reaped.
    ///
    /// [`Self::tasks_snapshot`] alone is not enough for that pass. A finished
    /// task is reaped as soon as it is reported, so a mirror that lost the
    /// completion event - the event bus is a bounded broadcast and a streaming
    /// burst makes a receiver lag - would compare a left-over running row
    /// against a registry that no longer mentions the task, keep the row, and
    /// spin it for ever. Including the reaped records lets the pass learn the
    /// terminal status of a task whose entry is gone.
    ///
    /// Serving a snapshot is also what makes its records evictable
    /// (`RecentFinishLog::purge`): the caller adopts what it is handed, so a
    /// record nothing has been handed yet is never the one dropped - which is
    /// what keeps a burst larger than [`RECENTLY_FINISHED_CAP`] from stranding
    /// the rows it finished.
    ///
    /// A consumer that reports what the registry *holds* (`list_agents`,
    /// `wait_agents`) keeps using [`Self::tasks_snapshot`]: reaped tasks are
    /// finished, reported work, and are not part of the live list.
    pub async fn reconcile_snapshot(&self) -> Vec<TaskEntry> {
        // The live map first, then the records: a task reaped between the two
        // reads is still carried by the records, so it cannot fall between
        // them. One reaped after both is caught by the next pass, whose purge
        // cannot have dropped it - it has never been carried.
        let mut snapshot = self.tasks_snapshot().await;
        let mut log = self.recently_finished.lock();
        // This call carries every record held now, so they are all evictable
        // from here on.
        log.snapshots = log.snapshots.saturating_add(1);
        snapshot.extend(log.records.iter().map(|record| record.entry.clone()));
        log.purge();
        snapshot
    }

    /// P-11: returns `true` when at least one background task has been
    /// spawned and not yet drained. The agent loop uses this to skip the
    /// `drain_completed` call (and its lock acquisition + map scan) on the
    /// common no-background-tasks path.
    #[must_use]
    pub fn has_pending_background(&self) -> bool {
        self.has_pending_background.load(Ordering::Relaxed)
    }

    /// M7-T3: Increments the waiter count for a task **only if the task
    /// exists and is still running**. Returns `true` if the increment
    /// succeeded (task found and running), `false` if the task was already
    /// completed (in which case the caller should collect its result
    /// directly rather than waiting for an event).
    ///
    /// This fixes the previous spurious-increment bug where `increment_waiter`
    /// was called for already-completed tasks, and the subsequent
    /// `decrement_waiter` for those same completed tasks caused
    /// `drain_completed` to inject results prematurely when another waiter
    /// was still waiting.
    /// A task still in flight is incremented and returns `true`; a task in any
    /// other state returns `false`, and the caller should collect its result
    /// directly rather than waiting for an event.
    ///
    /// A suspended task is still in flight (FR-030) and is therefore counted:
    /// a wait that is parked on a suspended task is an active waiter, so
    /// `list_agents`' `waiter_count` (FR-012) must not report the task as
    /// unawaited while a `wait_agents` call is blocked on it.
    ///
    /// This fixes the previous spurious-increment bug where `increment_waiter`
    /// was called for already-completed tasks, and the subsequent
    /// `decrement_waiter` for those same completed tasks caused
    /// `drain_completed` to inject results prematurely when another waiter
    /// was still waiting.
    #[must_use]
    pub async fn increment_waiter(&self, task_id: &str) -> bool {
        // PERF (FR-016): DashMap - get_mut returns a short-lived shard guard.
        if let Some(mut entry) = self.tasks.get_mut(task_id) {
            if matches!(entry.status, TaskStatus::Running | TaskStatus::Suspended) {
                entry.waiter_count = entry.waiter_count.saturating_add(1);
                tracing::debug!(
                    task_id,
                    waiter_count = entry.waiter_count,
                    status = %entry.status,
                    "Incremented waiter count (task still in flight)"
                );
                return true;
            }
            tracing::debug!(
                task_id,
                status = %entry.status,
                "increment_waiter skipped - task already completed"
            );
            return false;
        }
        tracing::debug!(task_id, "increment_waiter skipped - task not found");
        false
    }

    /// M7-T3: Decrements the waiter count for a task **only if it is > 0**.
    ///
    /// This fixes the previous spurious-decrement bug: the old
    /// `decrement_waiter` blindly decremented for any task ID in the wait
    /// set, including tasks that were already completed (and thus never had
    /// their waiter_count incremented). The spurious decrement could cause
    /// `drain_completed` to inject results prematurely when another waiter
    /// was still waiting. Now, `decrement_waiter` is a no-op if the task
    /// doesn't exist or if `waiter_count == 0`.
    pub async fn decrement_waiter(&self, task_id: &str) {
        // PERF (FR-016): DashMap - get_mut returns a short-lived shard guard.
        if let Some(mut entry) = self.tasks.get_mut(task_id) {
            if entry.waiter_count > 0 {
                entry.waiter_count = entry.waiter_count.saturating_sub(1);
                tracing::debug!(
                    task_id,
                    waiter_count = entry.waiter_count,
                    "Decremented waiter count"
                );
            } else {
                tracing::debug!(
                    task_id,
                    waiter_count = entry.waiter_count,
                    "decrement_waiter skipped - count already 0 (no spurious decrement)"
                );
            }
        }
    }

    /// The provider/model a sub-agent run will use, as `provider/model`.
    ///
    /// Resolves the agent and applies `model_override` (or the persisted
    /// `selected_model` fallback) exactly as the run itself does, so the
    /// model recorded on the task entry is the one the sub-agent actually
    /// runs with. `None` when the agent cannot be resolved or has no model.
    pub(crate) fn resolve_subagent_model(
        &self,
        agent_name: &str,
        model_override: Option<&str>,
        working_dir: &std::path::Path,
        config: &Config,
        log_kind: &str,
    ) -> Option<String> {
        // Resolution queries the provider registry (a provider's
        // `default_models` runs there), so a panicking provider must not take
        // the spawn caller down with it: the run itself resolves inside its
        // spawned task, where the panic surfaces as a task failure.
        std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
            let resolved = crate::agent::resolve_agent_with_customs_and_model(
                agent_name,
                config,
                working_dir,
                &self.processor.provider_registry,
            )
            .ok()?;
            let mut agent = Arc::unwrap_or_clone(resolved);
            apply_model_override(&mut agent, model_override, &self.processor, log_kind);
            agent
                .model
                .as_ref()
                .map(|model| format!("{}/{}", model.provider_id, model.model_id))
        }))
        .ok()
        .flatten()
    }

    /// Internal helper: resolve agent and run through the processor loop.
    /// Fails when `config`, which it is resolved in, could not be looked up.
    async fn run_subagent(
        &self,
        config: anyhow::Result<Arc<Config>>,
        child_session_id: &str,
        agent_name: &str,
        task_prompt: &str,
        model_override: Option<&str>,
        cancel_flag: Arc<AtomicBool>,
        working_dir: &std::path::Path,
        allowed_tools: Option<&[&str]>,
    ) -> anyhow::Result<Message> {
        let config = config?;
        let agent = crate::agent::resolve_agent_with_customs_and_model(
            agent_name,
            &config,
            working_dir,
            &self.processor.provider_registry,
        )?;
        let mut agent = Arc::unwrap_or_clone(agent);
        agent.mode = AgentMode::Subagent;
        if let Some(tools) = allowed_tools {
            agent.allowed_tools = Some(tools.iter().map(|tool| (*tool).to_string()).collect());
        }

        apply_model_override(&mut agent, model_override, &self.processor, "sub-agent");

        self.processor
            .process_message(child_session_id, task_prompt, &agent, cancel_flag)
            .await
    }

    /// Test-only helper: open an inbox for `child_session_id` as a running
    /// sub-agent loop would, without spawning one.
    #[doc(hidden)]
    pub fn open_inbox_for_test(&self, child_session_id: &str) {
        self.suspend_flags.insert(
            child_session_id.to_string(),
            Arc::new(AtomicBool::new(false)),
        );
        self.open_inbox(child_session_id);
    }

    /// Test-only helper: insert an already-completed task entry directly into
    /// the task map without spawning a real sub-agent.
    #[doc(hidden)]
    pub async fn seed_completed_for_test(&self, entry: TaskEntry) {
        self.tasks.insert(entry.id.clone(), entry);
    }

    /// Test-only helper: arm the P-11 `has_pending_background` flag the way a
    /// real spawn does, so tests that seed entries directly can exercise the
    /// `drain_completed` path without running a sub-agent.
    #[doc(hidden)]
    pub fn set_pending_background_for_test(&self) {
        self.has_pending_background.store(true, Ordering::Relaxed);
    }
}

/// The deliverable a sub-agent returned.
///
/// The sub-agent completion protocol requires the complete report in
/// `agent_complete(summary)`, and `Message::text_content()` ignores tool-call
/// parts, so read the completed `agent_complete` summary first. Fall back to
/// ordinary assistant text for agents that answered directly without calling
/// the completion tool.
fn subagent_deliverable_text(message: &Message) -> String {
    completion_summary(message).map_or_else(|| message.text_content(), str::to_string)
}

/// What a sub-agent said last: its completion summary, or else only the text
/// after its last tool call.
///
/// The message holds every step of the run in order, and each step's text
/// comes before its tool calls. Text before the last call was therefore written
/// without that call's result.
fn subagent_final_text(message: &Message) -> String {
    if let Some(summary) = completion_summary(message) {
        return summary.to_string();
    }
    let after_last_call = message
        .parts
        .iter()
        .rposition(|part| matches!(part, MessagePart::ToolCall { .. }))
        .map_or(0, |last_call| last_call + 1);
    message.parts[after_last_call..]
        .iter()
        .filter_map(|part| match part {
            MessagePart::Text { text } => Some(text.as_str()),
            MessagePart::ToolCall { .. }
            | MessagePart::Reasoning { .. }
            | MessagePart::Image(_) => None,
        })
        .collect()
}

/// The non-empty summary of a completed `agent_complete` call.
fn completion_summary(message: &Message) -> Option<&str> {
    message.parts.iter().rev().find_map(|part| match part {
        MessagePart::ToolCall { tool, state, .. }
            if tool == "agent_complete" && state.status == ToolCallStatus::Completed =>
        {
            state
                .input
                .get("summary")
                .and_then(serde_json::Value::as_str)
                .map(str::trim)
                .filter(|summary| !summary.is_empty())
        }
        _ => None,
    })
}

/// Parse a `provider/model` or `provider:model` string into a [`ModelRef`].
///
/// Returns `None` when the string carries no separator (a bare model id is
/// ambiguous without a default provider).
fn parse_model_ref(s: &str) -> Option<ModelRef> {
    ModelRef::split_slash_or_colon(s)
}

/// Apply an explicit model override to an agent, falling back to the user's
/// persisted `selected_model` setting when no override is given.
///
/// Shared by `spawn_background` and `run_subagent` so both paths resolve the
/// effective model identically.
fn apply_model_override(
    agent: &mut crate::agent::AgentInfo,
    model_override: Option<&str>,
    processor: &SessionProcessor,
    log_kind: &str,
) {
    // Apply explicit model override if provided.
    if let Some(model_str) = model_override {
        if let Some(model_ref) = parse_model_ref(model_str) {
            agent.model = Some(model_ref);
        } else {
            tracing::warn!(
                agent = %agent.name,
                override = %model_str,
                "Ignoring unparsable model override (expected 'provider/model' or 'provider:model')"
            );
        }
    } else if !agent.model_pinned || agent.model.is_none() {
        // No explicit override: fall back to the user's persisted
        // `selected_model` setting (same path the TUI uses via
        // `apply_selected_model_and_thinking`). Without this, the
        // agent would get `resolve_default_model`'s first-provider
        // pick (Anthropic), which typically has no API key configured.
        if let Ok(Some(model_str)) = processor
            .session_manager
            .storage()
            .get_setting("selected_model")
        {
            if let Some(model_ref) = parse_model_ref(&model_str) {
                tracing::info!(
                    agent = %agent.name,
                    selected_model = %model_str,
                    "Applied persisted selected_model to {log_kind}"
                );
                agent.model = Some(model_ref);
            }
        }
    }
}

/// The steps a run of `agent` in `working_dir` may take under `config`,
/// resolved as the run does it.
pub(crate) fn agent_max_steps(
    processor: &SessionProcessor,
    config: &Config,
    agent: &str,
    working_dir: &std::path::Path,
) -> u32 {
    crate::agent::resolve_agent_with_customs_and_model(
        agent,
        config,
        working_dir,
        &processor.provider_registry,
    )
    // INTENTIONAL: the run itself resolves the agent next and reports the error.
    .ok()
    .and_then(|agent| agent.max_steps)
    .unwrap_or(DEFAULT_MAX_STEPS)
}

/// Why the reply of a finished agent cannot be used, or `None` when it can:
/// a sub-agent also returns `Ok` when it was cancelled, cut off or stopped by
/// its limit of `max_steps`.
pub(crate) fn incomplete_reply(
    processor: &SessionProcessor,
    entry: &TaskEntry,
    max_steps: u32,
) -> Option<String> {
    if entry.status != TaskStatus::Completed {
        return Some(format!("the agent was {}", entry.status));
    }
    // The recorded reason says only that the turn was cut off. The loop counts a step before it checks the limit, so only
    // a run stopped there has counted more steps than it may take. The shared
    // loop can drop a plain-text reply given on the last allowed step, which
    // then reads as failed here: the safe direction.
    if processor.event_bus.current_step(&entry.child_session_id) > u64::from(max_steps) {
        return Some(format!("the agent reached its limit of {max_steps} steps"));
    }
    let Some(reason) = processor.last_message_end_reason(&entry.child_session_id) else {
        return Some("the agent stopped without finishing its reply".to_string());
    };
    let label = crate::session::finish_reason_label(&reason);
    match ReportStatus::from_finish_reason_label(label) {
        ReportStatus::Complete => None,
        ReportStatus::Continued | ReportStatus::Truncated => {
            Some(format!("the agent's reply was cut off ({label})"))
        }
    }
}

/// Truncate a string to `max_len` characters, appending `...` if truncated.
///
/// Returns a borrowed slice when no truncation is needed, avoiding an
/// allocation on the common no-op path. The budget counts visible characters
/// only, so `max_len` characters are kept and the `...` follows them
/// ([`codemason_types::strutil::truncate_chars_no_ellipsis`] plus the marker); the
/// `Cow` is the only part specific to this call site.
fn truncate_str(s: &str, max_len: usize) -> std::borrow::Cow<'_, str> {
    if s.chars().count() <= max_len {
        std::borrow::Cow::Borrowed(s)
    } else {
        // The cut is shared; the marker goes after the kept characters, so the
        // budget does not include it (unlike `truncate_chars`).
        let head = codemason_types::strutil::truncate_chars_no_ellipsis(s, max_len);
        std::borrow::Cow::Owned(format!("{head}..."))
    }
}

/// Whether a sub-agent run's error is a cancellation.
///
/// A cancel request normally ends the loop with `Ok` and a recorded
/// [`FinishReason::Cancelled`] (checked in the `Ok` arms). The `Err` path is
/// reached when a cancellation surfaces as an error instead, for example
/// `compaction cancelled` from the compaction stage. There is no typed
/// cancellation error to downcast to, so this matches "cancelled" in the
/// Display text of any error in the chain (`chain()` includes the top-level
/// error itself).
fn is_cancel_error(err: &anyhow::Error) -> bool {
    err.chain()
        .any(|source| source.to_string().to_lowercase().contains("cancelled"))
}

#[cfg(test)]
#[path = "../../tests/inline/task_mod_tests.rs"]
mod tests;

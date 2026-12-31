//! Per-session TUI state (spec MULTISESSION, milestone M2).
//!
//! [`SessionView`] holds the state that belongs to one session rather than to
//! the whole TUI. Today [`App`](super::App) owns exactly one view, the focused
//! session, in `App::session`; M3 keeps background sessions in a registry and
//! swaps them into that field on switch. Keeping the focused view as a plain
//! field (rather than behind an accessor) preserves disjoint field borrows
//! such as `self.session.messages` alongside other `App` fields.
//!
//! Fields move here group by group (see `docs/plans/MULTISESSION-M1.md`,
//! T1.1). Groups moved so far: S1 (transcript, scroll position and the
//! per-message render cache) and S2 (input line, draft, history cursor,
//! attachments and the input queue) and S3a (agent run lifecycle: session
//! id, active agent, processing/cancel/compaction flags and run timing) and
//! S3b (continuations that resume the session's run: plan approval and
//! delegation, rollback offer, reverse-spec chaining, `/spec impl`, role mode
//! and autopilot) and S4 (attention: queued permission and question
//! requests awaiting the user) and S5 (token usage, request stats, router
//! tier, the context-partition snapshot and the session's TODO cache) and S6
//! (the session's model, thinking level, provider health and execution
//! backend) and S7 (the team this session leads, its swarm, and the
//! selected agent and teammate).

use std::collections::{HashMap, VecDeque};
use std::sync::atomic::{AtomicBool, AtomicU8, AtomicU64, Ordering};
use std::sync::{Arc, Weak};

use codemason_agent::agent::AgentInfo;
use codemason_agent::event::CutOff;
use codemason_agent::message::Message;
use codemason_agent::permission::PermissionRequest;
use codemason_agent::team::{SwarmState, TeamConfig, TeamMember};

use codemason_types::cost::RequestCost;

use super::state::{
    ContextPartitionSnapshot, InputRenderCache, LlmRequestStat, MessageLineGroup, MessageOrigin,
    PendingForceCleanup, PendingQuestion, PlanApprovalState, QueuedInput, RoleMode,
    RollbackOfferState, SETTLED_PLANS_MAX, SETTLED_QUESTIONS_MAX, SettledPlan, SettledQuestion,
    SettledSpec, SpecImplState,
};
use super::workflow_drafting::WorkflowCard;
use crate::session_map::spec_is_paused;

/// Which turn the events of a session belong to once an `AgentError` came.
///
/// An `AgentError` names no turn, and more events of its turn can follow: a
/// second error, or a `MessageEnd` after a write to the database. What tells the
/// turns apart is the `cancel_flag` that each of them holds until its events are
/// out, and that each reports its `MessageStart` before anything else.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum TurnError {
    /// No error came since the last start or end of a turn.
    None,
    /// The turn still holds its flag, or has said that it failed, so its own
    /// `MessageEnd` ends it, or else the housekeeping pass once the flag is free.
    Running,
    /// The error has ended the turn. All its events were out by then, so what
    /// comes before the next `MessageStart` is of that turn and not of one that
    /// was sent since.
    Ended,
    /// The error has ended a turn that this session holds no flag of, and that has
    /// not reported its start. So before the next `MessageStart` only a
    /// `MessageEnd` that says it failed is known to be of that turn.
    EndedWithoutFlag,
}

/// Whether a good end of a turn completes the open task of the `/spec impl` run.
///
/// After a turn that did not finish its task, the next one can be about anything
/// the user asked, so its good end says nothing about the task.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum SpecPause {
    /// It does: the turn is the one that the run has sent.
    None,
    /// An error has ended the turn that the run has sent. Unless its own end still
    /// says that all went well, this is [`Self::Paused`] from the next start on.
    ByError,
    /// It does not: the run sends the task again, which leads back to
    /// [`Self::None`].
    Paused,
}

/// The second turn of `/spec add`: it writes the plan of the spec anew, once the
/// first turn has added the feature.
#[derive(Debug)]
pub(super) struct SpecAddUpdate {
    /// The spec that the feature was added to.
    pub(crate) spec_id: String,
    /// The `specs/` folder that holds it.
    pub(crate) specs_root: std::path::PathBuf,
    /// The agent of both turns.
    pub(crate) agent: AgentInfo,
}

/// The requests of a turn that have ended, collected from
/// `Event::RequestCosted`.
#[derive(Debug, Clone)]
pub(super) struct RecentTurn {
    /// The session of the turn: a view can go on with another one.
    pub(super) session_id: String,
    /// The turn, which is also the id of its stored row.
    pub(super) run_id: String,
    pub(super) requests: Vec<RequestCost>,
}

/// State owned by one open session.
pub struct SessionView {
    /// Tells this view from every other one, also before its session has an id.
    pub(super) serial: u64,
    /// Chat message history.
    pub messages: Vec<Message>,
    /// Scroll offset for the message view (lines from bottom).
    pub scroll_offset: u16,
    /// When true, the next assistant text delta starts a new message instead
    /// of appending to the current one. Set by `MessageEnd` events to
    /// separate init-exchange output from the main response.
    pub force_new_message: bool,
    /// Per-message cache of rendered `Line<'static>` groups, so `render_messages`
    /// can avoid re-rendering the entire timeline every frame.  Each entry
    /// holds the lines for one message; the cache is rebuilt incrementally
    /// when only the last message changes (streaming).
    pub message_line_cache: Vec<MessageLineGroup>,
    /// Terminal inner width when the `content_lines` and `wrapped_count`
    /// fields of `message_line_cache` were last computed.  When the width
    /// changes, all groups need re-wrapping (but not re-rendering).
    pub message_cache_width: u16,
    /// PERF-043: lowest message index whose cache group may be stale.
    ///
    /// Every site that mutates a message in place (the `Message::touch()`
    /// call sites) lowers this watermark to the mutated index, so the render
    /// path only has to scan `[message_cache_dirty_from, len)` for staleness
    /// instead of the whole transcript.  An idle frame performs zero
    /// iterations here.
    pub message_cache_dirty_from: usize,
    /// PERF-042: instant of the most recent throttled streaming re-render, or
    /// `None` when no re-render has been throttled yet.  While a message grows
    /// token-by-token its cache group is re-rendered at most once per
    /// `message_stream_min_interval`, bounding streaming CPU instead of
    /// re-parsing the whole reply on every token.
    pub message_stream_throttle_at: Option<std::time::Instant>,
    /// Plain-text lines from the last message pane render (for copy).
    pub message_content_lines: Vec<String>,
    /// PERF-041: `true` when `message_content_lines` no longer reflects the
    /// per-message wrapped rows and must be rebuilt before a copy reads it.
    /// Idle frames leave this `false`; a deferred streaming group, a width
    /// re-wrap, or a cache reconciliation sets it, and
    /// [`App::ensure_copy_content_lines`] rebuilds on demand.
    ///
    /// [`App::ensure_copy_content_lines`]: crate::app::state::App::ensure_copy_content_lines
    pub message_content_lines_dirty: bool,
    /// Maximum scroll value for the messages pane (set during render).
    pub message_max_scroll: u16,
    // ---- S2: input and draft ----
    /// Current text input buffer.
    pub input: String,
    /// Cursor position (character index) within the input line.
    pub input_cursor: usize,
    /// Keyboard selection anchor (character index). When `Some(n)`, the region
    /// between `n` and `input_cursor` forms the active keyboard selection.
    pub kb_select_anchor: Option<usize>,
    /// Current position when navigating history (`None` = new input).
    pub history_index: Option<usize>,
    /// Saved in-progress input while browsing history.
    pub history_draft: String,
    /// Image files staged to be sent with the next message (populated by Alt+V).
    pub pending_attachments: Vec<std::path::PathBuf>,
    /// PERF-046: last rendered chat-input rows, keyed on
    /// `(input text, cursor, keyboard selection, inner width)`.
    pub input_render_cache: InputRenderCache,
    /// The most recent prompt submitted by the user (chat message, slash
    /// command, bang command, or loop goal). Shown truncated in the status
    /// bar's top line.
    pub last_prompt: String,
    /// FIFO queue of messages submitted while the primary agent is executing
    /// (spec `inputqueue` FR-001): oldest entry first, bounded to
    /// [`MAX_INPUT_QUEUE`] entries (FR-004). Cleared whenever the session is
    /// reset and never persisted to disk (NFR-005).
    ///
    /// [`MAX_INPUT_QUEUE`]: crate::app::state::MAX_INPUT_QUEUE
    pub input_queue: VecDeque<QueuedInput>,
    /// Whether a queue-control `Next` selection is waiting to dispatch the oldest
    /// queued entry at the next turn boundary (spec `inputqueue` FR-024).
    ///
    /// A live turn cannot be dispatched over (FR-016), so selecting `Next` while
    /// the agent is executing cancels the turn and defers the dispatch here. The
    /// first turn boundary that can act consumes the flag and runs the oldest
    /// entry, which is why it fires exactly once. Cleared on session reset
    /// (NFR-005).
    pub queue_next_pending: bool,
    /// A queued slash command reached the front while this session was
    /// parked. Slash commands act on the focused view and project, so the
    /// drain stops and resumes once the session is focused (audit AC3-04).
    pub queue_awaits_focus: bool,
    /// A queued entry was left behind by a step that cannot await a drain - the
    /// compaction poll, or the end of a paused `/spec impl` run. The next
    /// housekeeping pass resumes the queue, so an entry queued behind a `/compact` is not stranded
    /// until some unrelated turn finishes (compaction emits no `MessageEnd`).
    pub queue_awaits_drain: bool,
    /// A skill that runs in a session of its own, and the `cancel_flag` it was
    /// started with. No event of this session tells its end, so the
    /// housekeeping pass looks for it and frees the boundary for the queue.
    pub(crate) forked_skill: Option<(tokio::task::JoinHandle<()>, Arc<AtomicBool>)>,
    /// The prompt of a failed automatic compaction went back into the input,
    /// and the queue was written after it. Read through
    /// [`Self::returned_prompt_waits`]; it ends when the person sends a
    /// message, picks the next queued entry, clears the queue or erases the
    /// input.
    pub queue_awaits_prompt: bool,
    /// The remote's default branch as the last accepted **Wrap it** press
    /// resolved it, so the re-check a queued instruction gets as it leaves the
    /// queue compares against the same answer without querying the remote
    /// again. Cleared with the queue, which is the only place it is used.
    pub wrap_it_default_branch: Option<String>,
    /// User message queued while auto-compaction runs: `(text, image_paths)`.
    pub pending_send_after_compact: Option<(String, Vec<std::path::PathBuf>)>,
    // ---- S3a: agent run lifecycle ----
    /// Current session identifier.
    pub session_id: Option<String>,
    /// Name of the active agent.
    pub agent_name: String,
    /// Resolved agent configuration.
    pub agent_info: AgentInfo,
    /// Index into `cycleable_agents` for the currently active agent.
    pub current_agent_index: usize,
    /// Saved agent stack for returning from sub-agents (e.g. plan -> general).
    pub agent_stack: Vec<AgentInfo>,
    /// Whether the agent is currently processing a message.
    pub is_processing: bool,
    /// Turns removed by `/undo`, newest last, kept for `/redo`.
    pub undo_stack: Vec<crate::app::undo::UndoneTurn>,
    /// Cancellation flag shared with the processor task; set to `true` on ESC.
    pub cancel_flag: Option<Arc<AtomicBool>>,
    /// Whether the last agent run was halted by the user (ESC).
    pub agent_halted: bool,
    /// True while an automatic pre-send compaction run is active.
    pub auto_compact_in_progress: bool,
    /// True while any compaction run (manual or auto) is active.
    /// Used to trigger message-history replacement when the LLM finishes.
    pub compact_in_progress: bool,
    /// True while a `/compress` compression pipeline is running.
    pub compress_in_progress: bool,
    /// Set when an auto-compaction run returns an error.
    pub auto_compact_failed: bool,
    /// Pending result from an async compaction call: the replacement history
    /// (`[compaction, ...recent]`) on success, or the error message.
    pub compact_result: Arc<std::sync::Mutex<Option<Result<Vec<Message>, String>>>>,
    /// Wall-clock instant when the current prompt was sent (for total elapsed time).
    pub prompt_start_time: Option<std::time::Instant>,
    /// Cumulative time spent in tool calls during this processing cycle.
    pub tool_time_ms: u64,
    /// Cumulative time spent waiting for LLM responses during this processing cycle.
    pub llm_time_ms: u64,
    /// Timestamp of the last `TaskCompleted` event received for this session.
    /// Used to suppress the autopilot auto-continue when the agent already
    /// signalled completion during the current turn.
    pub last_task_completed_at: Option<std::time::Instant>,
    /// Transient one-line run-complete banner shown after an agent run ends.
    ///
    /// Populated from `Event::RunCostSummary` and dismissed on the next
    /// keypress or after `RUN_COST_BANNER_EXPIRY_SECS` seconds. The full
    /// summary is always logged to the log panel regardless of this banner's
    /// visibility.
    pub run_cost_banner: Option<String>,
    /// When the run-cost banner was first shown, for auto-dismissal.
    pub run_cost_banner_at: Option<std::time::Instant>,
    /// Cached `created_at` timestamp for the lead session, so the teams
    /// panel does not read `storage.get_session()` every frame (FR-009).
    pub lead_session_created_at: Option<chrono::DateTime<chrono::Utc>>,
    /// Shell working directory as reported after each bash command.
    ///
    /// Updated by `ShellCwdChanged` events. `None` until the first bash
    /// command is executed in this session.
    pub shell_cwd: Option<String>,
    // ---- S3b: plan, rollback, spec and autopilot continuations ----
    /// Currently active role mode. None = normal (general-purpose) mode.
    pub role_mode: Option<RoleMode>,
    /// the agent to restore on approval.
    pub plan_approval_pending: Option<PlanApprovalState>,
    /// Pending plan delegation: `(task, context)` set by `AgentSwitchRequested`,
    /// consumed by `MessageEnd` to auto-send the task to the plan agent.
    pub pending_plan_task: Option<(String, String)>,
    /// Pending agent restore: summary from `AgentRestoreRequested`,
    /// consumed by `MessageEnd` to pop the agent stack and inject the summary.
    pub pending_plan_restore: Option<String>,
    /// Pending rollback offer after a terminated loop (FR-020, T-013).
    pub pending_rollback: Option<RollbackOfferState>,
    /// What to put back when the loop that is being resumed does not go on.
    pub(super) pending_resume: Option<crate::app::loop_commands::PendingResume>,
    /// Pending result from the async loop-rollback task (FR-020/T-013):
    /// `Ok(true)` restored the pre-loop snapshot, `Ok(false)` there was no
    /// pending capture, `Err(reason)` the restore failed (capture kept for
    /// retry). Drained by `poll_rollback_result` on the UI thread; the
    /// spawned task only logs, so this slot is what keeps the UI status from
    /// being stuck at "rolling back..." forever.
    pub rollback_result: Arc<std::sync::Mutex<Option<Result<bool, String>>>>,
    /// The offer again, from that task: files have changed that it did not name,
    /// so it has to be answered once more. Drained with `rollback_result`.
    pub(crate) rollback_asks: Arc<std::sync::Mutex<Option<RollbackOfferState>>>,
    /// The second turn of a `/spec add` whose first one runs, consumed by the
    /// `MessageEnd` of that one.
    pub(super) pending_spec_add_update: Option<SpecAddUpdate>,
    /// Pending `/spec reverse --create <name>` chaining: the spec name is stored
    /// here before the LLM generation task spawns, and consumed by `MessageEnd`
    /// to invoke `/spec create <name> <generated-prompt>` once the LLM
    /// finishes (FR-012).
    pub pending_reverse_create: Option<String>,
    /// Pending `/spec reverse --folder <path> --create <name>` chaining: the
    /// scaffolded project folder, when one was scaffolded. Consumed by
    /// `MessageEnd` alongside [`Self::pending_reverse_create`] so the chained
    /// `/spec create` writes `specs/<name>/` inside the scaffolded project
    /// rather than the invoking directory (FR-027).
    pub pending_reverse_create_folder: Option<String>,
    /// What the model has answered so far in the turn that
    /// [`Self::pending_reverse_create`] waits for. Kept apart from
    /// `messages`, where replies of commands, notices and workflow reports
    /// look like the model's own text.
    pub pending_reverse_answer: String,
    /// Active `/spec impl` run, if any. Drives tasks one at a time: after each
    /// agent turn ends, the TUI checks the just-run task's status and, if
    /// completed, dispatches the next task's prompt.
    pub spec_impl_state: Option<SpecImplState>,
    /// Whether that run was paused since it last sent a task.
    pub(super) spec_pause: SpecPause,
    /// The message that says so after an error, until the end of its turn or the
    /// start of the next one.
    pub(crate) spec_pause_line: Option<String>,
    /// Currently active spec ID for context injection.
    pub active_spec: Option<String>,
    /// True when autopilot mode is active. Agent continues autonomously until
    /// agent_complete is called, limits are hit, or the user runs /autopilot off.
    pub autopilot_enabled: bool,
    /// Maximum number of tokens to consume before stopping autopilot.
    pub autopilot_token_budget: Option<u64>,
    /// Maximum wall-clock seconds to run before stopping autopilot.
    pub autopilot_time_limit_secs: Option<u64>,
    /// Wall-clock instant when autopilot was started (for time-limit enforcement).
    pub autopilot_started_at: Option<std::time::Instant>,
    /// Pending autopilot continuation: when Some, the next render tick will
    /// auto-send this text to the agent to continue processing.
    pub autopilot_pending_continue: Option<String>,
    /// Set to `true` inside a single event-loop wake once an autopilot
    /// continuation has been dispatched, so multiple events arriving in the
    /// same drain cannot re-enter `dispatch_user_message`.
    pub autopilot_continued_this_wake: bool,
    // ---- S4: attention (pending permission and question requests) ----
    /// Queue of pending permission requests awaiting user resolution.
    /// The front of the queue is the currently displayed dialog; subsequent
    /// requests are shown one-at-a-time as earlier ones are resolved.
    pub permission_queue: VecDeque<PermissionRequest>,
    /// The id of the front permission request that was drawn last, and since when it
    /// is on the screen, for the answer guard (`App::permission_answerable`).
    pub permission_front: Option<(String, std::time::Instant)>,
    /// Pending questions awaiting the user's answer, each carrying its own
    /// draft, selection and answer-delay stamp (spec `userquestion` FR-003).
    ///
    /// Replaces the former session-wide `question_queue`, `question_front`,
    /// `pending_question_input` and `question_selected_index` slots: nothing is
    /// designated "the front", so no question reads another's answer state
    /// (FR-031).
    pub questions: Vec<PendingQuestion>,
    /// Questions that are no longer pending, oldest first, so each one's
    /// settled record stays readable in this session's transcript (spec
    /// `userquestion` FR-005).
    ///
    /// Capped at [`SETTLED_QUESTIONS_MAX`] by [`SessionView::settle_question`]:
    /// a settled record is a look-back card, not history, so the oldest record
    /// is dropped once the cap is reached. A request that is no longer pending
    /// is drawn from here instead of as a widget (FR-030).
    pub settled_questions: Vec<SettledQuestion>,
    /// Plans whose review has finished, oldest first, so each one's settled
    /// record stays readable in this session's transcript.
    ///
    /// Capped at [`SETTLED_PLANS_MAX`] by [`SessionView::settle_plan`]. A
    /// pending plan is drawn as a widget; once it settles the widget is
    /// replaced by the record kept here.
    pub settled_plans: Vec<SettledPlan>,
    /// The last `/spec impl` run this session finished or stopped, drawn where
    /// its progress card stood.
    ///
    /// One slot, not a list: a session drives one run at a time, and starting
    /// the next one replaces the record of the last. The live run lives in
    /// [`Self::spec_impl_state`], which is cleared when the run ends - this is
    /// what the transcript shows from then on.
    pub spec_settled: Option<SettledSpec>,
    /// The transcript message the live `/spec impl` run's progress card is
    /// drawn after: the message that was last when the run was asked for.
    ///
    /// A transcript concern, so it lives here beside the settled record rather
    /// than on [`SpecImplState`], which the driver may build without a
    /// transcript at all.
    pub spec_anchor: Option<String>,
    /// The lines about workflows that the agent of this session handed over, oldest
    /// first. They are not stored. The oldest go once there are more than
    /// [`SETTLED_WORKFLOW_CARDS_MAX`](super::SETTLED_WORKFLOW_CARDS_MAX).
    pub workflow_cards: Vec<WorkflowCard>,
    // ---- S5: usage, context snapshot and TODO cache ----
    /// Cumulative (input, output) token counts.
    pub token_usage: (u64, u64),
    /// Completed LLM request samples used to compute `/llmstats`.
    pub llm_request_stats: Vec<LlmRequestStat>,
    /// The turns that `/cost` can know before they are stored: the running one and
    /// the one before it, newest last.
    pub(super) recent_turns: Vec<RecentTurn>,
    /// Input token count from the most recent LLM request (used for context-window % display).
    pub last_input_tokens: u64,
    /// Bytes received from the current LLM streaming response (reset per request).
    pub stream_in_bytes: u64,
    /// Bytes sent in the current LLM request payload (reset per request).
    pub stream_out_bytes: u64,
    /// Number of LLM security-analyzer verdicts published this session
    /// (spec `openhands` T-015; FR-006, FR-017). Displayed by `/security status`.
    pub security_verdicts: u64,
    /// The last tier selected by the router for the most recent request.
    /// `None` when no request has been routed yet or the router is not active.
    pub router_current_tier: Option<String>,
    /// The last downstream model selected by the router (format "provider:model"),
    /// for the most recent request.
    /// `None` when no request has been routed yet or the router is not active.
    pub router_current_model: Option<String>,
    /// Cached partition snapshot consumed by the Context panel render
    /// (T-013/FR-015: disk/SQLite-backed partitions are computed off the UI
    /// thread and adopted here, so per-frame renders never block).
    pub context_snapshot_cache: Option<ContextPartitionSnapshot>,
    /// Deposit box for background context-snapshot computations
    /// (T-013/FR-015). The blocking task writes its result here; the UI
    /// thread adopts it in `poll_context_snapshot_refresh`.
    pub context_snapshot_result: Arc<std::sync::Mutex<Option<ContextPartitionSnapshot>>>,
    /// Whether a context snapshot refresh is currently running off the UI
    /// thread (guards against stacking blocking tasks).
    pub context_refresh_inflight: bool,
    /// Cached task rows for the Tasks side panel so the render path does
    /// not query SQLite every frame.  Refreshed only when
    /// `tasks_cache_dirty` is `true` (set on task mutations and cleared
    /// after the panel reads the cache).  Stores the rows and the derived
    /// DAG so both expensive computations are amortised.
    pub tasks_cache_rows: Vec<codemason_storage::TaskRow>,
    /// `true` when `tasks_cache_rows` is stale and needs a SQLite refresh
    /// on the next `render_tasks_panel` call.
    pub tasks_cache_dirty: bool,
    // ---- S6: model selection ----
    /// Currently selected model in `"provider/model"` format, if any.
    pub selected_model: Option<String>,
    /// C-006: cached status-bar model label. Recomputed only when
    /// `selected_model` / `configured_provider` / thinking level changes
    /// (invalidated in `refresh_provider`, `finalize_model_selection`,
    /// `try_restore_provider_model`, `select_router_as_active`, and the
    /// thinking-level setter). `None` means "not yet computed".
    pub cached_provider_model_label: Option<String>,
    /// Context window size (tokens) for the currently selected model.
    /// Set during model selection; used when `resolve_model()` cannot find the model
    /// (e.g. dynamically discovered ollama/ollama_cloud models).
    pub selected_model_ctx_window: Option<usize>,
    /// Persisted thinking level for the currently selected model.
    pub selected_thinking_level: Option<codemason_types::ThinkingLevel>,
    /// Whether the configured provider/model is reachable.
    /// `0` = not yet checked, `1` = available, `2` = unavailable.
    pub provider_health: Arc<AtomicU8>,
    /// The active execution backend for this session (spec `openhands`
    /// FR-008, FR-019): a kind, or the entry id the session itself stores.
    /// Seeded from the loaded config at startup and updated by a `/backend`
    /// switch. The actual dispatch still resolves the backend from the
    /// per-turn config, so this is the surfaced label the TUI shows.
    pub active_backend: String,
    // ---- S7: team and swarm ----
    /// The currently active team config, if the lead is managing a team.
    pub active_team: Option<TeamConfig>,
    /// Current members of the active team (updated from events).
    pub team_members: Vec<TeamMember>,
    /// Per-teammate message counters: `agent_id -> (sent, received)`.
    pub team_message_counts: HashMap<(String, String), (u32, u32)>,
    // -- Teams panel caches (FR-003, FR-009) ---------------------------------
    /// Cached per-agent task counts `(claimed, completed)` for the teams
    /// panel.  Updated by `TeamTaskClaimed` / `TeamTaskCompleted` events
    /// so the render path never reads the task store from disk (FR-009).
    pub team_task_counts: HashMap<String, (usize, usize)>,
    /// `true` when `team_task_counts` needs a one-shot disk refresh (set
    /// when a team is first opened).  The render path checks this flag,
    /// loads from disk once, then clears it so subsequent frames use the
    /// in-memory cache only.
    pub team_task_counts_dirty: bool,
    /// Currently focused teammate as `(team_name, agent_id)`. When set, the
    /// status bar shows a focus indicator and the input box routes messages
    /// to this teammate's mailbox instead of the lead session. The team name
    /// is part of the key because agent ids repeat across teams.
    pub focused_teammate: Option<(String, String)>,
    /// Active swarm state (if a /swarm is running).
    pub swarm_state: Option<SwarmState>,
    /// Pending result from an async `/swarm` LLM decomposition call.
    pub swarm_result: Arc<std::sync::Mutex<Option<Result<String, String>>>>,
    /// When swarm unblock was last polled (debounces filesystem I/O).
    pub swarm_unblock_last_poll: std::time::Instant,
    /// When swarm completion was last polled (debounces filesystem I/O).
    pub swarm_completion_last_poll: std::time::Instant,
    /// The swarm's task auto-completion while it runs off the frontend's
    /// thread (`App::poll_swarm_completion`, `App::poll_swarm_unblock`);
    /// `Some` is the in-flight flag.
    pub(super) swarm_autocomplete: Option<crate::app::swarm::SwarmAutoComplete>,
    /// Session ID of the currently selected agent in the agents panel.
    /// When set, messages and logs are filtered to show only from this session.
    /// When `None`, shows primary session messages/logs.
    pub selected_agent_session_id: Option<String>,
    /// Pending confirmation for destructive force-cleanup modal.
    pub pending_forcecleanup: Option<PendingForceCleanup>,
    // ---- M3: background attention ----
    /// `true` when a run finished while this session was in the background
    /// and the user has not focused it since (spec MULTISESSION FR-04).
    pub unread: bool,
    /// `true` when a run failed while this session was in the background
    /// and the user has not focused it since (FR-04).
    pub errored: bool,
    /// Whether the last turn that reported failed, whether or not the user has
    /// looked since. [`Self::last_turn_failed`] is what to ask: a turn that is
    /// on its way has not reported yet.
    pub(crate) turn_failed: bool,
    /// The message whose `MessageEnd` will close a turn that failed.
    /// [`Self::turn_failed`] cannot say so while the turn runs: a turn can
    /// survive an error it reported.
    pub(crate) failed_message: Option<String>,
    /// What an `AgentError` meant for the turn it came in.
    pub(super) turn_error: TurnError,
    /// The `MessageStart` of the turn in flight was handled, so its `MessageEnd`
    /// can come after the error that has ended it.
    pub(crate) turn_has_started: bool,
    /// The `cancel_flag` of the turn that the queue has waited one pass for, because
    /// its task was over and nothing had been heard of it. A flag and not a `bool`,
    /// so that it says nothing about any other turn, and weak, as a turn runs while
    /// anyone but the session holds its flag.
    pub(super) unheard_turn: Weak<AtomicBool>,
    /// The message whose `MessageEnd` will close a turn that was cut off, and
    /// what cut it off.
    pub(crate) cut_off_message: Option<(String, CutOff)>,
    /// The last turn that ended was cut off or its reply was blocked, so a
    /// `/spec impl` run of this session waits for the user. It is no failure of
    /// the session.
    pub(crate) cut_off: bool,
    // ---- M6: per-session working directory ----
    /// The directory this session works in (`sessions.directory`). Empty
    /// until the session is created or loaded; focusing the session makes it
    /// the TUI's `cwd_path` (spec MULTISESSION M6).
    pub directory: std::path::PathBuf,
    /// The `ToolTableView` built by each `/tools list` command, keyed by the
    /// message id the report record went into (spec `metatoolspec` NFR-005:
    /// the report is built once per command and reused by the GUI block,
    /// never rebuilt from the record rows).
    pub tool_list_views: HashMap<String, crate::tool_list_view::ToolTableView>,
}

/// What a session needs from the user, derived from its state
/// (spec MULTISESSION FR-04). Ordered from most to least urgent.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Attention {
    /// A permission request or question is waiting for the user.
    Waiting,
    /// The agent is running a turn.
    Running,
    /// A run failed while the session was in the background.
    Error,
    /// A run finished while the session was in the background.
    Unread,
    /// Nothing pending.
    Idle,
}

impl SessionView {
    /// Whether the queue and autopilot wait for the prompt that a failed
    /// compaction gave back: it is still in the input. Pictures alone cannot
    /// be sent, so an input without text holds nothing to wait for.
    ///
    /// # Returns
    ///
    /// `true` while no queued entry and no autopilot message may go out by
    /// itself.
    #[must_use]
    pub fn returned_prompt_waits(&self) -> bool {
        self.queue_awaits_prompt && !self.input.trim().is_empty()
    }

    /// Whether a turn or a compaction keeps the queue from going on. The end of
    /// either comes back for it. A view that is no session yet has no queue.
    pub(super) fn is_queue_held(&self) -> bool {
        self.session_id.is_none()
            || self.is_processing
            || self.compact_in_progress
            || self.auto_compact_in_progress
            || self.pending_send_after_compact.is_some()
    }

    /// Whether a turn was dispatched that has not ended. `is_processing` says so only
    /// from its first event on.
    ///
    /// The job of a turn holds the cancel flag until it is over. So this also sees the
    /// end of one that no event tells: a prompt that could not be stored, or a skill
    /// that ran in a session of its own. The flag alone stays set after those.
    pub(super) fn is_turn_dispatched(&self) -> bool {
        self.cancel_flag
            .as_ref()
            .is_some_and(|flag| Arc::strong_count(flag) > 1)
    }

    /// The position of the queued entry that goes out next, or `None` when none
    /// may. This is the oldest one, but while the `/spec impl` run of the session
    /// is paused the wake-ups of Auto-fix keep their places and wait: only a
    /// prompt of the user continues the run.
    pub(super) fn next_queued(&self) -> Option<usize> {
        let paused = spec_is_paused(self);
        let mut queue = self.input_queue.iter();
        queue.position(|entry| !paused || entry.origin != MessageOrigin::Autofix)
    }

    /// Whether the entry that goes out next ([`Self::next_queued`]) is a slash
    /// command that a person typed.
    pub(super) fn next_queued_is_command(&self) -> bool {
        self.next_queued()
            .and_then(|next| self.input_queue.get(next))
            .is_some_and(|e| e.origin == MessageOrigin::User && e.text.starts_with('/'))
    }

    /// Creates the view for a session that has not been created or resumed
    /// yet: empty transcript and input, no session id, idle run state.
    ///
    /// # Arguments
    ///
    /// * `agent_name` - display name of the active agent.
    /// * `agent_info` - resolved configuration of the active agent.
    /// * `current_agent_index` - index of that agent in the cycleable list.
    ///
    /// # Returns
    ///
    /// A view in its initial state for the given agent. No model is selected
    /// and `active_backend` is empty; the caller sets the session's model and
    /// backend (see `App::new`).
    pub fn new(agent_name: String, agent_info: AgentInfo, current_agent_index: usize) -> Self {
        static NEXT_SERIAL: AtomicU64 = AtomicU64::new(0);
        Self {
            serial: NEXT_SERIAL.fetch_add(1, Ordering::Relaxed),
            messages: Vec::new(),
            scroll_offset: 0,
            force_new_message: false,
            message_line_cache: Vec::new(),
            message_cache_width: 0,
            message_cache_dirty_from: 0,
            message_stream_throttle_at: None,
            message_content_lines: Vec::new(),
            message_content_lines_dirty: false,
            message_max_scroll: 0,
            input: String::new(),
            input_cursor: 0,
            kb_select_anchor: None,
            history_index: None,
            history_draft: String::new(),
            pending_attachments: Vec::new(),
            input_render_cache: InputRenderCache::default(),
            last_prompt: String::new(),
            input_queue: VecDeque::new(),
            queue_next_pending: false,
            queue_awaits_focus: false,
            queue_awaits_drain: false,
            forked_skill: None,
            queue_awaits_prompt: false,
            wrap_it_default_branch: None,
            pending_send_after_compact: None,
            session_id: None,
            agent_name,
            agent_info,
            current_agent_index,
            agent_stack: Vec::new(),
            is_processing: false,
            undo_stack: Vec::new(),
            cancel_flag: None,
            agent_halted: false,
            auto_compact_in_progress: false,
            compact_in_progress: false,
            compress_in_progress: false,
            auto_compact_failed: false,
            compact_result: Arc::new(std::sync::Mutex::new(None)),
            prompt_start_time: None,
            tool_time_ms: 0,
            llm_time_ms: 0,
            last_task_completed_at: None,
            run_cost_banner: None,
            run_cost_banner_at: None,
            lead_session_created_at: None,
            shell_cwd: None,
            role_mode: None,
            plan_approval_pending: None,
            pending_plan_task: None,
            pending_plan_restore: None,
            pending_rollback: None,
            pending_resume: None,
            rollback_result: Arc::new(std::sync::Mutex::new(None)),
            rollback_asks: Arc::new(std::sync::Mutex::new(None)),
            pending_spec_add_update: None,
            pending_reverse_create: None,
            pending_reverse_create_folder: None,
            pending_reverse_answer: String::new(),
            spec_impl_state: None,
            spec_pause: SpecPause::None,
            spec_pause_line: None,
            active_spec: None,
            autopilot_enabled: false,
            autopilot_token_budget: None,
            autopilot_time_limit_secs: None,
            autopilot_started_at: None,
            autopilot_pending_continue: None,
            autopilot_continued_this_wake: false,
            permission_queue: VecDeque::new(),
            permission_front: None,
            questions: Vec::new(),
            settled_questions: Vec::new(),
            settled_plans: Vec::new(),
            spec_settled: None,
            spec_anchor: None,
            workflow_cards: Vec::new(),
            token_usage: (0, 0),
            llm_request_stats: Vec::new(),
            recent_turns: Vec::new(),
            last_input_tokens: 0,
            stream_in_bytes: 0,
            stream_out_bytes: 0,
            security_verdicts: 0,
            router_current_tier: None,
            router_current_model: None,
            context_snapshot_cache: None,
            context_snapshot_result: Arc::new(std::sync::Mutex::new(None)),
            context_refresh_inflight: false,
            tasks_cache_rows: Vec::new(),
            // Starts stale so the first Tasks-panel render loads from SQLite.
            tasks_cache_dirty: true,
            selected_model: None,
            cached_provider_model_label: None,
            selected_model_ctx_window: None,
            selected_thinking_level: None,
            provider_health: Arc::new(AtomicU8::new(0)),
            active_backend: String::new(),
            active_team: None,
            team_members: Vec::new(),
            team_message_counts: HashMap::new(),
            team_task_counts: HashMap::new(),
            team_task_counts_dirty: false,
            focused_teammate: None,
            swarm_state: None,
            swarm_result: Arc::new(std::sync::Mutex::new(None)),
            swarm_unblock_last_poll: std::time::Instant::now(),
            swarm_completion_last_poll: std::time::Instant::now(),
            swarm_autocomplete: None,
            selected_agent_session_id: None,
            pending_forcecleanup: None,
            unread: false,
            errored: false,
            turn_failed: false,
            failed_message: None,
            turn_error: TurnError::None,
            turn_has_started: false,
            unheard_turn: Weak::new(),
            cut_off_message: None,
            cut_off: false,
            directory: std::path::PathBuf::new(),
            tool_list_views: HashMap::new(),
        }
    }

    /// Drop everything this view holds for `team_name` once that team is
    /// closed or removed: the open team with its member list and task counts
    /// when it is the view's team, a focused teammate of that team, its
    /// message counters, and a swarm state that names it.
    ///
    /// The one copy of this reset (audit AC-02): six hand-written copies had
    /// drifted, so deleting a leader left `swarm_state` set (a stale
    /// `/swarm status`, and `start_swarm` refusing "already active").
    ///
    /// # Arguments
    ///
    /// * `team_name` - the team that went away.
    pub(crate) fn forget_team(&mut self, team_name: &str) {
        if self
            .active_team
            .as_ref()
            .is_some_and(|team| team.name == team_name)
        {
            self.active_team = None;
            self.team_members.clear();
            // A removed team's tasks are gone with it, so the cached counts
            // are cleared rather than only marked stale.
            self.team_task_counts.clear();
            self.team_task_counts_dirty = true;
        }
        // The focus is keyed by its own team, which need not be the active
        // one: another tracked team's teammate can be focused.
        if self
            .focused_teammate
            .as_ref()
            .is_some_and(|(team, _)| team == team_name)
        {
            self.focused_teammate = None;
        }
        self.team_message_counts
            .retain(|(team, _), _| team != team_name);
        if self
            .swarm_state
            .as_ref()
            .is_some_and(|swarm| swarm.team_name == team_name)
        {
            self.swarm_state = None;
        }
    }

    /// Whether a turn runs, or has been sent and has yet to report its start.
    pub(crate) fn turn_in_flight(&self) -> bool {
        self.is_processing || self.cancel_flag.is_some()
    }

    /// Whether the task of the turn that this session waits for is over: nothing
    /// but this session holds its `cancel_flag`. There is no such flag for a turn
    /// of a client of the web API, so the processor says whether that one works.
    pub(crate) fn turn_task_is_over(&self) -> bool {
        match (&self.cancel_flag, &self.session_id) {
            (Some(flag), _) => Arc::strong_count(flag) == 1,
            (None, Some(id)) => !codemason_agent::session::working::is_working(id),
            (None, None) => true,
        }
    }

    /// Whether an event that ends a turn is of the one before the turn that was
    /// sent last. See [`TurnError::Ended`].
    pub(crate) fn end_is_of_an_old_turn(&self) -> bool {
        self.turn_error == TurnError::Ended && self.turn_in_flight()
    }

    /// Whether the last turn failed and no other has been started since,
    /// looked at or not. A turn the user stopped has not failed.
    pub(crate) fn last_turn_failed(&self) -> bool {
        self.turn_failed && !self.turn_in_flight()
    }

    /// Returns what this session needs from the user right now.
    ///
    /// # Returns
    ///
    /// [`Attention::Waiting`] while a permission request, a question or a plan
    /// awaiting review is pending, otherwise [`Attention::Running`] while a
    /// turn runs, otherwise [`Attention::Error`] when a background run failed
    /// unseen, otherwise [`Attention::Unread`] when a background run finished
    /// unseen, otherwise [`Attention::Idle`].
    pub fn attention(&self) -> Attention {
        if !self.permission_queue.is_empty()
            || !self.questions.is_empty()
            // A plan awaiting review blocks the run exactly as a question does:
            // nothing proceeds until the reader decides, so the session needs
            // the user and must not read as merely running or idle.
            || self.plan_approval_pending.is_some()
        {
            Attention::Waiting
        } else if self.is_processing {
            Attention::Running
        } else if self.errored {
            Attention::Error
        } else if self.unread {
            Attention::Unread
        } else {
            Attention::Idle
        }
    }

    /// Record that a question of this session has settled, so its transcript
    /// block can be drawn from the settled record instead of as a widget
    /// (spec `userquestion` FR-005, FR-030).
    ///
    /// The record is appended after any earlier ones (so records read in the
    /// order the questions settled) and the list is trimmed to its newest
    /// [`SETTLED_QUESTIONS_MAX`] entries, dropping the oldest first. A record
    /// for a `request_id` already present is not added twice, so an answer and
    /// its late echo cannot produce a duplicate card.
    ///
    /// # Arguments
    ///
    /// * `record` - the settled record built by
    ///   [`SettledQuestion::new`](super::state::SettledQuestion::new).
    pub fn settle_question(&mut self, record: SettledQuestion) {
        if self
            .settled_questions
            .iter()
            .any(|r| r.request_id == record.request_id)
        {
            return;
        }
        self.settled_questions.push(record);
        if self.settled_questions.len() > SETTLED_QUESTIONS_MAX {
            let excess = self.settled_questions.len() - SETTLED_QUESTIONS_MAX;
            self.settled_questions.drain(..excess);
        }
    }

    /// The settled record kept for `request_id`, if this session has one.
    ///
    /// # Arguments
    ///
    /// * `request_id` - the request whose record is wanted.
    ///
    /// # Returns
    ///
    /// The record that replaced the widget, so a renderer holding a stale
    /// pending request can draw it rather than a widget (FR-030).
    #[must_use]
    pub fn settled_question(&self, request_id: &str) -> Option<&SettledQuestion> {
        self.settled_questions
            .iter()
            .find(|r| r.request_id == request_id)
    }

    /// Record that a plan's review has finished, replacing its transcript
    /// widget with a settled record.
    ///
    /// The record is appended after any earlier ones and the list is trimmed to
    /// its newest [`SETTLED_PLANS_MAX`] entries, dropping the oldest first.
    ///
    /// # Arguments
    ///
    /// * `record` - the settled record to keep.
    pub fn settle_plan(&mut self, record: SettledPlan) {
        self.settled_plans.push(record);
        if self.settled_plans.len() > SETTLED_PLANS_MAX {
            let excess = self.settled_plans.len() - SETTLED_PLANS_MAX;
            self.settled_plans.drain(..excess);
        }
    }
}

impl std::fmt::Debug for SessionView {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("SessionView")
            .field("messages", &self.messages.len())
            .field("scroll_offset", &self.scroll_offset)
            .field("force_new_message", &self.force_new_message)
            .field("message_line_cache", &self.message_line_cache.len())
            .field("message_cache_width", &self.message_cache_width)
            .field("message_cache_dirty_from", &self.message_cache_dirty_from)
            .field("message_max_scroll", &self.message_max_scroll)
            .field("input_len", &self.input.len())
            .field("input_cursor", &self.input_cursor)
            .field("input_queue", &self.input_queue.len())
            .field("pending_attachments", &self.pending_attachments.len())
            .field("session_id", &self.session_id)
            .field("agent_name", &self.agent_name)
            .field("is_processing", &self.is_processing)
            .field("agent_halted", &self.agent_halted)
            .field("active_spec", &self.active_spec)
            .field("autopilot_enabled", &self.autopilot_enabled)
            .field("permission_queue", &self.permission_queue.len())
            .field("questions", &self.questions.len())
            .field("settled_questions", &self.settled_questions.len())
            .field("settled_plans", &self.settled_plans.len())
            .field("spec_settled", &self.spec_settled.is_some())
            .field("spec_anchor", &self.spec_anchor)
            .field("workflow_cards", &self.workflow_cards.len())
            .field("token_usage", &self.token_usage)
            .field("last_input_tokens", &self.last_input_tokens)
            .field("selected_model", &self.selected_model)
            .field("active_backend", &self.active_backend)
            .field("team_members", &self.team_members.len())
            .field("swarm_active", &self.swarm_state.is_some())
            .field("unread", &self.unread)
            .field("errored", &self.errored)
            .field("turn_failed", &self.turn_failed)
            .field("failed_message", &self.failed_message)
            .field("cut_off_message", &self.cut_off_message)
            .field("cut_off", &self.cut_off)
            .field("spec_pause", &self.spec_pause)
            .field("spec_pause_line", &self.spec_pause_line)
            .field("directory", &self.directory)
            .finish_non_exhaustive()
    }
}

//! Performance optimizations for session processing.
//!
//! This module implements Milestone 3 from perfplan.md:
//! - System prompt component caching
//! - Incremental history management
//! - Context window pre-compression

use std::sync::Arc;
use std::sync::Mutex;

use crate::llm::{ChatMessage, ToolDefinition};
use crate::session::history::history_version_of;
use crate::tool::ToolRegistry;
use codemason_config::compaction::CompactionConfig;
use codemason_types::ThinkingConfig;

/// Cache key for the tool-definition lists (FR-015).
///
/// The registry version alone is not enough: `tools.expose_alias_names` and the
/// alias table are per-turn config values that change what the outbound list
/// contains without a tool being registered, so both are part of the key.
type ToolCacheKey = (u64, bool, crate::tool::alias_table::AliasTable);

/// System prompt cache that tracks components separately.
///
/// Each component is stored with the inputs it was built from and rebuilt when
/// they change, so nothing has to invalidate it.
#[derive(Debug)]
pub struct SystemPromptCache {
    /// Sorted tool definition cache - changes only on tool registration.
    ///
    /// The key is `(tool-registry version, expose_alias_names, the alias
    /// table)`: FR-015's advertising switch is a per-turn config value that the
    /// registry version does not observe, so it is part of the key rather than a
    /// silent staleness.
    tool_definitions: Mutex<Option<(ToolCacheKey, Arc<Vec<ToolDefinition>>)>>,
    /// PERF-034: the subagent wire surface (tool definitions with interactive
    /// tools removed), keyed the same way. Sub-agent turns share one immutable
    /// filtered vector instead of rebuilding it every step.
    subagent_tool_definitions: Mutex<Option<(ToolCacheKey, Arc<Vec<ToolDefinition>>)>>,
    /// Codeindex guidance section and the index state it was built for.
    codeindex_guidance: Mutex<Option<(bool, String)>>,
}

impl Default for SystemPromptCache {
    fn default() -> Self {
        Self::new()
    }
}

impl SystemPromptCache {
    /// Create a new empty system prompt cache.
    #[must_use]
    pub fn new() -> Self {
        Self {
            tool_definitions: Mutex::new(None),
            subagent_tool_definitions: Mutex::new(None),
            codeindex_guidance: Mutex::new(None),
        }
    }

    /// Get or compute the cached sorted tool definitions.
    ///
    /// `alias_table` and `expose_alias_names` are the FR-015 advertising inputs:
    /// a cache entry is reused only while the registry version **and** both of
    /// them are unchanged, so switching `tools.expose_alias_names` on takes
    /// effect on the next turn instead of serving a stale list.
    pub fn get_tool_definitions(
        &self,
        tool_registry: &ToolRegistry,
        alias_table: &crate::tool::alias_table::AliasTable,
        expose_alias_names: bool,
    ) -> Option<Arc<Vec<ToolDefinition>>> {
        let current_version = tool_registry.version();
        let mut cache = self.tool_definitions.lock().ok()?;

        if let Some((key, defs)) = cache.as_ref() {
            if key.0 == current_version && key.1 == expose_alias_names && key.2 == *alias_table {
                return Some(Arc::clone(defs));
            }
        }

        let defs =
            alias_table.outbound_definitions(&tool_registry.definitions(), expose_alias_names);
        let key = (current_version, expose_alias_names, alias_table.clone());
        *cache = Some((key, Arc::clone(&defs)));
        Some(defs)
    }

    /// PERF-034: get or compute the subagent wire surface - the tool
    /// definitions with interactive tools removed, keyed by the tool-registry
    /// version so repeated sub-agent steps share one immutable vector.
    pub fn get_subagent_tool_definitions(
        &self,
        tool_registry: &ToolRegistry,
        alias_table: &crate::tool::alias_table::AliasTable,
        expose_alias_names: bool,
    ) -> Option<Arc<Vec<ToolDefinition>>> {
        let current_version = tool_registry.version();
        let mut cache = self.subagent_tool_definitions.lock().ok()?;

        if let Some((key, defs)) = cache.as_ref() {
            if key.0 == current_version && key.1 == expose_alias_names && key.2 == *alias_table {
                return Some(Arc::clone(defs));
            }
        }

        let filtered: Arc<Vec<ToolDefinition>> = Arc::new(
            alias_table
                .outbound_definitions(&tool_registry.definitions(), expose_alias_names)
                .iter()
                .filter(|def| !crate::session::permissions::is_interactive_tool(&def.name))
                .cloned()
                .collect(),
        );
        let key = (current_version, expose_alias_names, alias_table.clone());
        *cache = Some((key, Arc::clone(&filtered)));
        Some(filtered)
    }

    /// Get or compute the cached codeindex guidance section.
    ///
    /// The two compute closures are passed as a single `compute` callback
    /// that receives a `bool` indicating the active/disabled state, which
    /// sidesteps the "no two closures have the same type" issue without
    /// requiring callers to box their closures.
    pub fn get_codeindex_guidance<F>(&self, code_index_active: bool, compute: F) -> Option<String>
    where
        F: FnOnce(bool) -> String,
    {
        let mut cache = self.codeindex_guidance.lock().ok()?;

        if let Some((active, value)) = cache.as_ref()
            && *active == code_index_active
        {
            return Some(value.clone());
        }

        let value = compute(code_index_active);
        *cache = Some((code_index_active, value.clone()));
        Some(value)
    }
}

/// Session state with incremental history management.
///
/// Maintains a cached version of the chat message list and only
/// recomputes the parts that have changed since the last access.
#[derive(Debug)]
pub struct SessionState {
    /// Cached chat messages (converted from internal Message format).
    ///
    /// PERF-032: held as an `Arc` so handing it out on a cache hit (and
    /// storing a freshly-built list) is an O(1) refcount operation rather
    /// than a deep clone of the whole transcript.
    cached_chat_messages: Arc<Vec<ChatMessage>>,
    /// Number of messages last time we checked
    last_message_count: usize,
    /// Count of internal history messages the cached transcript was built from.
    ///
    /// PERF-033: together with `cached_prefix_version` this lets the loop
    /// detect a pure append (the incoming history grew and the cached prefix is
    /// unchanged) and convert only the newly appended messages instead of
    /// rebuilding the whole vector.
    cached_history_len: usize,
    /// Version of the cached internal-history prefix (`messages[..cached_history_len]`)
    /// recorded when the transcript was stored (PERF-033).
    cached_prefix_version: u64,
    /// Last time the cache was updated
    last_updated: std::time::Instant,
    /// Session ID this state belongs to
    session_id: String,
    /// Current session-level thinking configuration.
    thinking: ThinkingConfig,
    /// History version last time the cache was populated.
    ///
    /// FR-006 / FR-007 (AgentPerf T-007): the agent loop computes a
    /// `history_version` (count, last-id, last-modified-ms) at the start
    /// of each step and only re-runs `history_to_chat_messages` when the
    /// version changes.  This avoids re-converting the same message list
    /// to provider-specific chat messages on every iteration of the
    /// tool-call loop.
    last_history_version: u64,
    /// The version a cache miss asked for, made current only when
    /// [`Self::store_chat_messages`] stores its rebuilt transcript. Recording
    /// it on the miss itself let a rebuild dropped before it stored (a
    /// cancelled turn) leave the previous transcript marked current.
    pending_history_version: u64,
    /// Cached serialised form of the most recent `ChatRequest` whose
    /// history did not change.  Used by the FR-007 fast path so a step
    /// that does not mutate the history can skip the JSON serialisation
    /// step as well.
    cached_serialised: Option<Vec<u8>>,
    /// Provider-reported input token count from the most recent LLM request.
    ///
    /// Persisted across turns so the pre-send compaction check can use the same
    /// usage value shown in the TUI status bar instead of falling back to the
    /// tool-heavy local estimate every turn.
    last_reported_input_tokens: u64,
    /// Local estimate of the request [`Self::last_reported_input_tokens`]
    /// describes, or `None` when unknown.
    ///
    /// Stored as a pair with the reported count so a later turn can measure how
    /// much the history has grown since that request
    /// ([`crate::compaction::anchored_request_tokens`]). Without it a new turn
    /// had no anchor and fell back to comparing the raw local estimate - which
    /// charges every tool definition - against the threshold, so compaction
    /// fired while the provider-reported usage was far below it.
    reported_anchor_estimate: Option<usize>,
    /// Estimate of the system prompt and the tool definitions of the last
    /// request, which no compaction makes smaller; `0` before the first one.
    fixed_tokens: usize,
    /// The request that the last compaction of this session left, or could not
    /// make smaller; `None` without one.
    compacted: Option<CompactedRequest>,
}

/// The request that a compaction left, or could not make smaller.
#[derive(Debug, Clone, Copy)]
struct CompactedRequest {
    /// Its size without what was added since; only the conversation until the
    /// first request goes out.
    tokens: usize,
    /// The context window it was made for, `0` until the first request goes out.
    context_window: usize,
    /// Whether the compaction failed because its summary was cut off.
    cut_off: bool,
}

impl SessionState {
    /// Create a new session state for the given session ID.
    #[must_use]
    pub fn new(session_id: impl Into<String>) -> Self {
        Self {
            cached_chat_messages: Arc::new(Vec::new()),
            last_message_count: 0,
            cached_history_len: 0,
            cached_prefix_version: 0,
            last_updated: std::time::Instant::now(),
            session_id: session_id.into(),
            thinking: ThinkingConfig::default(),
            last_history_version: 0,
            pending_history_version: 0,
            cached_serialised: None,
            last_reported_input_tokens: 0,
            reported_anchor_estimate: None,
            fixed_tokens: 0,
            compacted: None,
        }
    }

    /// Get the session ID.
    #[must_use]
    pub fn session_id(&self) -> &str {
        &self.session_id
    }

    /// Get the session's current thinking configuration.
    #[must_use]
    pub fn thinking(&self) -> &ThinkingConfig {
        &self.thinking
    }

    /// Clear all cached state (e.g., after compression or reset).
    pub fn clear(&mut self) {
        self.cached_chat_messages = Arc::new(Vec::new());
        self.last_message_count = 0;
        self.cached_history_len = 0;
        self.cached_prefix_version = 0;
        self.last_updated = std::time::Instant::now();
        self.last_history_version = 0;
        self.pending_history_version = 0;
        self.cached_serialised = None;
        self.clear_reported_input_tokens();
        // A new history: nothing was compacted in it.
        self.compacted = None;
    }

    /// Return the provider-reported input token count from the most recent LLM request.
    #[must_use]
    pub fn last_reported_input_tokens(&self) -> u64 {
        self.last_reported_input_tokens
    }

    /// Record the provider-reported input token count and the local estimate of
    /// the request it describes, so a later turn can measure growth since that
    /// request instead of trusting the raw estimate.
    ///
    /// # Arguments
    ///
    /// * `tokens` - provider-reported `input_tokens` of the request. The first
    ///   count after a compaction, less what was added since, is the size that
    ///   the compaction left.
    /// * `anchor_estimate` - local estimate of that same request, or `None`
    ///   when it is unknown.
    pub fn set_reported_input_tokens(&mut self, tokens: u64, anchor_estimate: Option<usize>) {
        if tokens > 0
            && self.last_reported_input_tokens == 0
            && let Some(compacted) = self.compacted.as_mut()
        {
            let added = anchor_estimate.map_or(0, |all| all.saturating_sub(compacted.tokens));
            compacted.tokens = (tokens as usize).saturating_sub(added);
        }
        self.last_reported_input_tokens = tokens;
        self.reported_anchor_estimate = anchor_estimate;
    }

    /// Return the local estimate of the request the last reported count
    /// describes, or `None` when unknown.
    #[must_use]
    pub fn reported_anchor_estimate(&self) -> Option<usize> {
        self.reported_anchor_estimate
    }

    /// Drop the provider-reported count and its anchor because a compaction
    /// replaced the history.
    ///
    /// A compaction's `compressed_tokens` is a *local estimate* of the new
    /// history, not something a provider reported about a request it received.
    /// Storing it as a reported count would freeze the effective size at that
    /// figure - with no anchor, [`crate::compaction::anchored_request_tokens`]
    /// returns the count unchanged - so the history could grow back to the
    /// threshold without ever triggering compaction again. Clearing both leaves
    /// the local estimate to decide until the provider reports a real count for
    /// a request that carries the compacted history.
    pub fn clear_reported_input_tokens(&mut self) {
        self.set_reported_input_tokens(0, None);
    }

    /// Estimate of the part of the last request that no compaction makes
    /// smaller, or `0` when no request was measured.
    #[must_use]
    pub fn fixed_tokens(&self) -> usize {
        self.fixed_tokens
    }

    /// Set the size of the system prompt and the tool definitions when no
    /// request was measured yet, as after a restart.
    pub fn assume_fixed_tokens(&mut self, fixed_tokens: usize) {
        if self.fixed_tokens == 0 {
            self.fixed_tokens = fixed_tokens;
        }
    }

    /// Record that a compaction replaced the history. No provider count
    /// describes the new one, so the last count goes
    /// ([`Self::clear_reported_input_tokens`]).
    ///
    /// # Arguments
    ///
    /// * `history_tokens` - estimate of the compacted conversation.
    pub fn note_compaction(&mut self, history_tokens: usize) {
        self.clear_reported_input_tokens();
        self.compacted = Some(CompactedRequest {
            tokens: history_tokens,
            context_window: 0,
            cut_off: false,
        });
    }

    /// Record an automatic compaction that failed because its summary was cut
    /// off. Another try would end the same way, so it counts as one that could
    /// not make the request smaller, but is made before the window is full
    /// ([`crate::compaction::estimator::CUT_OFF_HOLD_MAX_FRACTION`]).
    ///
    /// # Arguments
    ///
    /// * `context_window` - the model's context window in tokens.
    /// * `request_tokens` - size of the request that was to be compacted.
    pub fn note_cut_off_compaction(&mut self, context_window: usize, request_tokens: usize) {
        self.compacted = Some(CompactedRequest {
            tokens: request_tokens,
            context_window,
            cut_off: true,
        });
    }

    /// Take note of the request that is sent now.
    ///
    /// # Arguments
    ///
    /// * `context_window` - the model's context window in tokens.
    /// * `fixed_tokens` - estimate of its system prompt and tool definitions.
    pub fn note_request(&mut self, context_window: usize, fixed_tokens: usize) {
        self.fixed_tokens = fixed_tokens;
        if let Some(compacted) = self.compacted.as_mut()
            && compacted.context_window == 0
        {
            compacted.context_window = context_window;
            compacted.tokens += fixed_tokens;
        }
    }

    /// Whether an automatic compaction of a request that is over the limit
    /// must wait, because it cannot help
    /// ([`crate::compaction::compaction_hold`]) or because no request went out
    /// since the last one. The agent loop and the check before a prompt is
    /// sent both ask this.
    ///
    /// # Arguments
    ///
    /// * `config` - compaction configuration.
    /// * `context_window` - the model's context window in tokens.
    /// * `current_tokens` - size of the request.
    #[must_use]
    pub fn holds_compaction(
        &self,
        config: &CompactionConfig,
        context_window: usize,
        current_tokens: u64,
    ) -> bool {
        // What a compaction left for another window says nothing here.
        let compacted = self
            .compacted
            .filter(|c| c.context_window == 0 || c.context_window == context_window);
        if compacted.is_some_and(|c| c.context_window == 0) {
            return true;
        }
        crate::compaction::compaction_hold(
            config,
            context_window,
            self.fixed_tokens,
            compacted.map(|c| c.tokens),
        )
        .map(|size| {
            if compacted.is_some_and(|c| c.cut_off) {
                let latest =
                    context_window as f64 * crate::compaction::estimator::CUT_OFF_HOLD_MAX_FRACTION;
                size.min(latest as usize)
            } else {
                size
            }
        })
        .is_some_and(|size| current_tokens <= size as u64)
    }

    /// Return the cached chat-message list when the supplied history
    /// version is unchanged (FR-006).
    ///
    /// The caller is responsible for computing the version (typically
    /// `(count, last_id, last_modified_ms)`).  When the version matches
    /// the cached one, the previously-converted list is returned
    /// without re-running `history_to_chat_messages`.  When it differs,
    /// `None` is returned, signalling that the caller should rebuild the
    /// list; the version becomes current only when the rebuilt list is
    /// stored with [`Self::store_chat_messages`].
    ///
    /// PERF-032: the cache-hit path returns a refcount bump on the cached
    /// `Arc`, never a copy of the transcript.
    pub fn cached_chat_messages_for_version(
        &mut self,
        history_version: u64,
    ) -> Option<Arc<Vec<ChatMessage>>> {
        if self.last_history_version == history_version && !self.cached_chat_messages.is_empty() {
            Some(Arc::clone(&self.cached_chat_messages))
        } else {
            self.pending_history_version = history_version;
            None
        }
    }

    /// PERF-033: take the cached transcript for a pure-append rebuild.
    ///
    /// Returns `Some((cached, base_len))` only when the cached transcript is
    /// non-empty, the incoming history is longer, and the cached prefix
    /// (`messages[..base_len]`) still hashes to the version recorded when the
    /// transcript was stored. The cached `Arc` is *moved out* of the state (its
    /// refcount drops to one) so the caller can extend it in place and hand it
    /// back to [`Self::store_chat_messages`] without any full-vector copy.
    pub fn take_cached_for_append(
        &mut self,
        messages: &[crate::message::Message],
    ) -> Option<(Arc<Vec<ChatMessage>>, usize)> {
        let base_len = self.cached_history_len;
        if base_len == 0
            || self.cached_chat_messages.is_empty()
            || messages.len() <= base_len
            || history_version_of(&messages[..base_len]) != self.cached_prefix_version
        {
            return None;
        }
        let cached = std::mem::take(&mut self.cached_chat_messages);
        Some((cached, base_len))
    }

    /// Record the internal-history prefix a freshly stored transcript was built
    /// from (PERF-033). Companion to [`Self::store_chat_messages`]: call it with
    /// the same history slice used to build the transcript so the next turn can
    /// detect a pure append.
    pub fn record_history_base(&mut self, history: &[crate::message::Message]) {
        self.cached_prefix_version = history_version_of(history);
        self.cached_history_len = history.len();
    }

    /// Store the rebuilt chat-message list and a serialised snapshot for
    /// the FR-007 fast path, stamped with the history version it was built
    /// from.
    ///
    /// The caller passes the version it computed before the rebuild rather
    /// than relying on shared pending state: two concurrent rebuilds for one
    /// session would otherwise stamp the earlier transcript with the later
    /// version, so a request for the later history would be served the wrong
    /// transcript.
    ///
    /// PERF-032: takes the `Arc<Vec<ChatMessage>>` the caller already holds so
    /// the just-built list is shared by refcount instead of deep-cloned.
    pub fn store_chat_messages_for_version(
        &mut self,
        messages: Arc<Vec<ChatMessage>>,
        serialised: Option<Vec<u8>>,
        history_version: u64,
    ) {
        self.last_message_count = messages.len();
        self.cached_chat_messages = messages;
        self.last_history_version = history_version;
        self.cached_serialised = serialised;
    }

    /// Store the rebuilt chat-message list using the version recorded by the
    /// preceding [`Self::cached_chat_messages_for_version`] miss.
    ///
    /// Kept for callers and tests that miss then store under one lock; the
    /// production transcript path uses
    /// [`Self::store_chat_messages_for_version`] with the version it actually
    /// built for.
    pub fn store_chat_messages(
        &mut self,
        messages: Arc<Vec<ChatMessage>>,
        serialised: Option<Vec<u8>>,
    ) {
        let version = self.pending_history_version;
        self.store_chat_messages_for_version(messages, serialised, version);
    }

    /// Return the cached serialised `ChatRequest` body from the previous
    /// step, if any (FR-007).
    #[must_use]
    pub fn cached_serialised(&self) -> Option<&[u8]> {
        self.cached_serialised.as_deref()
    }
}

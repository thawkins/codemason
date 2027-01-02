//! Core shared state for the TUI and GUI.
//!
//! This module contains the primary `App` state struct, related UI state enums,
//! and small helpers used by the TUI renderer and input handler.

use crate::styled::StyledLine;
use anyhow::Result;
use lru::LruCache;
use std::collections::{BTreeSet, HashMap, HashSet};
use std::sync::Arc;
use std::sync::atomic::AtomicBool;

use codemason_agent::agent::{AgentInfo, CustomAgentDef};
use codemason_agent::event::EventBus;
use codemason_agent::mcp::{McpServer, discovery::DiscoveredMcpServer};
use codemason_agent::provider::ProviderRegistry;
use codemason_agent::session::processor::SessionProcessor;
use codemason_agent::storage::Storage;
use codemason_connectors::{ALL_CATEGORY, CatalogueBrowser, CategoryFilter, CategoryFilterState};
use codemason_types::caret::{CaretEdit, TextCaret};
use codemason_types::question::{clamp_option_index, resolve_default_option_index};
use codemason_types::strutil::short_suffix;

use super::BackendPanelState;

pub use codemason_connectors::CatalogueBrowseStatus as ConnectorBrowseStatus;
use codemason_plugins::{StoreEntry, StoreIndex, StoreIndexFetcher, StoreKind};
use serde::Serialize;

use crate::app::helpers::short_id;
use crate::app::session_ops::{QUESTION_DISMISSED_MARKER, recover_poisoned};
use crate::status::StatusHistory;

// Pending confirmation field is stored on App (defined in app.rs) as Option<PendingForceCleanup>.

/// Atomically update a JSON config file with file locking.
///
/// 1. Opens (or creates) a sibling `.lock` file and acquires an exclusive
///    `flock` on it (a separate lock file avoids inode confusion caused by
///    the atomic rename below).
/// 2. Reads the current JSON (missing/empty file -> `{}`).
/// 3. Calls `updater` to mutate the parsed JSON value.
/// 4. Writes the result to a unique temp file in the same directory, then
///    atomically renames it over the original so readers never see a partial
///    write.
/// 5. Releases the lock.
///
/// # Errors
///
/// Returns an error string if any I/O or JSON (de)serialisation step fails.
pub fn atomic_config_update<F>(config_path: &std::path::Path, updater: F) -> Result<(), String>
where
    F: FnOnce(&mut serde_json::Value) -> Result<(), String>,
{
    use fs2::FileExt;
    use std::fs::OpenOptions;

    // Use a dedicated lock file so the flock survives the atomic rename of
    // the config file (flock is inode-based; renaming swaps inodes).
    let lock_path = config_path.with_extension("json.lock");
    let lock_file = OpenOptions::new()
        .write(true)
        .create(true)
        .truncate(false)
        .open(&lock_path)
        .map_err(|e| format!("open lock {}: {e}", lock_path.display()))?;

    lock_file
        .lock_exclusive()
        .map_err(|e| format!("lock {}: {e}", lock_path.display()))?;

    // Read current content while holding the lock. A missing file is a
    // legitimate empty start; a read failure on an existing file is not, so
    // surface it instead of silently treating it as empty.
    let raw = if config_path.exists() {
        std::fs::read_to_string(config_path)
            .map_err(|e| format!("read {}: {e}", config_path.display()))?
    } else {
        String::new()
    };

    let mut json: serde_json::Value = if raw.trim().is_empty() {
        serde_json::json!({})
    } else {
        serde_json::from_str(&raw).map_err(|e| format!("parse {}: {e}", config_path.display()))?
    };

    updater(&mut json)?;

    let out = serde_json::to_string_pretty(&json).map_err(|e| format!("serialise config: {e}"))?;

    // Write to a unique temp file in the same directory, then rename.
    let parent = config_path
        .parent()
        .ok_or_else(|| "config path has no parent directory".to_string())?;
    let tmp =
        tempfile::NamedTempFile::new_in(parent).map_err(|e| format!("create temp file: {e}"))?;
    std::fs::write(tmp.path(), &out).map_err(|e| format!("write temp file: {e}"))?;
    tmp.persist(config_path)
        .map_err(|e| format!("rename temp -> {}: {e}", config_path.display()))?;

    // The config is already persisted; the advisory lock releases on drop
    // anyway, so an unlock failure must not fail the (successful) update.
    if let Err(e) = lock_file.unlock() {
        tracing::warn!(error = %e, "config lock unlock failed (lock released on drop)");
    }

    Ok(())
}

/// Returns `true` if `path` has a recognised image file extension. An SVG
/// counts: it is rasterised to PNG when attached
/// ([`crate::clipboard::svg_to_png_temp`]).
pub fn is_image_path(path: &std::path::Path) -> bool {
    matches!(
        path.extension()
            .and_then(|e| e.to_str())
            .map(|e| e.to_ascii_lowercase())
            .as_deref(),
        Some("png" | "jpg" | "jpeg" | "gif" | "webp" | "bmp" | "tiff" | "tif" | "svg")
    )
}

/// The MIME type of the image at `path`, from its extension.
///
/// This is the `media_type`/`mimeType` the provider is told the bytes are, so a
/// wrong answer makes the provider decode the payload as a different format and
/// reject it ("could not process image"). Every format [`is_image_path`] accepts
/// therefore has its own arm: guessing `image/jpeg` for anything that was not
/// PNG or GIF labelled a WebP, BMP or TIFF attachment as JPEG, which no provider
/// decodes. The fallback is `image/png`, the format a rasterised SVG and a pasted
/// clipboard image are written in, and is only reached for a path with no
/// extension at all.
#[must_use]
pub fn image_mime_type(path: &std::path::Path) -> &'static str {
    match path
        .extension()
        .and_then(|e| e.to_str())
        .map(|e| e.to_ascii_lowercase())
        .as_deref()
    {
        Some("jpg" | "jpeg") => "image/jpeg",
        Some("gif") => "image/gif",
        Some("webp") => "image/webp",
        Some("bmp") => "image/bmp",
        Some("tiff" | "tif") => "image/tiff",
        Some("svg") => "image/svg+xml",
        // `png`, and a path with no extension (a PNG written by
        // `clipboard_image_to_temp` or by the SVG rasteriser).
        _ => "image/png",
    }
}

/// Decode `%XX` percent-encoding in a file-URI path component.
///
/// Decodes percent-encoded bytes into raw bytes and constructs a [`PathBuf`](std::path::PathBuf).
/// On Unix, raw bytes are preserved via `OsStr::from_bytes` so non-UTF-8 paths
/// round-trip correctly.  On other platforms, invalid UTF-8 is replaced with
/// the Unicode replacement character (lossy).
pub fn percent_decode_path(s: &str) -> std::path::PathBuf {
    let input = s.as_bytes();
    let mut bytes = Vec::with_capacity(input.len());
    let mut i = 0;
    while i < input.len() {
        if input[i] == b'%' && i + 2 < input.len() {
            if let Ok(decoded) =
                u8::from_str_radix(std::str::from_utf8(&input[i + 1..i + 3]).unwrap_or(""), 16)
            {
                bytes.push(decoded);
                i += 3;
                continue;
            }
        }
        bytes.push(input[i]);
        i += 1;
    }
    bytes_to_path(&bytes)
}

fn bytes_to_path(bytes: &[u8]) -> std::path::PathBuf {
    #[cfg(unix)]
    {
        use std::os::unix::ffi::OsStrExt;
        std::path::PathBuf::from(std::ffi::OsStr::from_bytes(bytes))
    }
    #[cfg(not(unix))]
    {
        std::path::PathBuf::from(String::from_utf8_lossy(bytes).into_owned())
    }
}

/// The `/mcp` report shown when a server id is neither in `codemason.json` nor
/// contributed by a plugin.
///
/// Shared by the pre-ledger guard and the (in practice unreachable) post-guard
/// re-check in [`AppState::set_mcp_server_enabled`] so the wording lives in one
/// place.
fn unknown_mcp_server_msg(server_id: &str) -> String {
    format!(
        "From: /mcp\n\n[err] `{server_id}` is not a known MCP server \
         (not in codemason.json and not contributed by a plugin)."
    )
}

/// Encode `arboard::ImageData` (raw RGBA pixels) as a PNG saved to a
/// securely-created temp file.
///
/// This is a backward-compatible wrapper around [`crate::clipboard::clipboard_image_to_temp`].
pub fn save_clipboard_image_to_temp(
    img_data: &arboard::ImageData<'_>,
) -> Result<std::path::PathBuf> {
    crate::clipboard::clipboard_image_to_temp(img_data)
}

/// Severity level for a log entry displayed in the log panel.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum LogLevel {
    /// Informational message (prompts sent, session created, etc.).
    Info,
    /// Tool-related activity (call start, call end).
    Tool,
    /// Warning or recoverable issue.
    Warn,
    /// Unrecoverable error.
    Error,
}

/// One finished `/plugins stores --check` report waiting for the UI thread.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct StoreProbeReport {
    /// The session that ran the command; `None` when it had no id.
    pub origin_session: Option<String>,
    /// The rendered report markdown.
    pub report: String,
}

/// The `/github login` that waits for the person to enter its code.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct GithubLogin {
    /// The session that ran the command; `None` when it had no id.
    pub origin_session: Option<String>,
    /// The code the person enters on GitHub.
    pub user_code: String,
    /// The page where the code is entered.
    pub verification_uri: String,
    /// When the login counts as over even if its outcome never arrived, so
    /// that a lost event does not refuse every later login.
    pub expires_at: std::time::Instant,
}

/// One finished `/websearch` report waiting for the UI thread.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct WebsearchReport {
    /// The session that ran the command; `None` when it had no id.
    pub origin_session: Option<String>,
    /// The status line shown once the report is surfaced.
    pub status: &'static str,
    /// The rendered report markdown.
    pub report: String,
}

/// A single entry in the log panel.
#[derive(Debug, Clone)]
pub struct LogEntry {
    /// Wall-clock timestamp (UTC).
    pub timestamp: chrono::DateTime<chrono::Utc>,
    /// Severity / category.
    pub level: LogLevel,
    /// Human-readable log message.
    pub message: String,
    /// Session ID this log entry belongs to (for filtering by agent).
    pub session_id: Option<String>,
    /// Agent ID that produced this log (for distinguishing teammates in multi-agent scenarios).
    pub agent_id: Option<String>,
    /// Monotonic per-entry sequence number (the `log_seq` value assigned at
    /// push time). Used by the log-line cache so a new entry only invalidates
    /// its own rendered group, not the whole cache.
    pub seq: u64,
}

/// A background shell task spawned via the `bg` tool, as displayed in the TUI.
#[derive(Debug, Clone)]
pub struct BgTaskView {
    /// Unique task identifier.
    pub id: String,
    /// Session this task belongs to.
    pub session_id: String,
    /// Shell command being executed.
    pub command: String,
    /// Current status: `running`, `completed`, `failed`, or `cancelled`.
    pub status: String,
    /// When the task was created.
    pub created_at: chrono::DateTime<chrono::Utc>,
    /// When the task completed, if finished.
    pub completed_at: Option<chrono::DateTime<chrono::Utc>>,
    /// The process exit code once it has exited, if it reported one.
    pub exit_code: Option<i32>,
}

/// One retained entry of the Agents window's completed-history section
/// (spec `agentssetup` FR-021, FR-028).
///
/// The live section is a projection of [`App::active_tasks`], which drops a
/// row the moment the task finishes. This is the frozen copy taken *before*
/// that removal, so a finished task's final status, its duration and the path
/// to its durable report stay inspectable in the panel (FR-021) even though
/// the registry entry is gone.
///
/// The entry is a snapshot rather than a registry lookup: the registry reaps
/// finished tasks (`drain_completed`), so a history row cannot re-read them
/// and must carry everything the panel paints.
#[derive(Debug, Clone)]
pub struct CompletedTaskRow {
    /// Task identifier as the registry recorded it.
    pub id: String,
    /// Child session id of the run (the agent instance).
    pub child_session_id: String,
    /// The session that spawned the run; the Sessions pane lists the
    /// finished row under it.
    pub parent_session_id: String,
    /// Agent definition name the run used.
    pub agent_name: String,
    /// Provider/model the run used, as `provider/model`, when it was known.
    pub model: Option<String>,
    /// The prompt the run was given; its first line is shown on the row.
    pub task_prompt: String,
    /// Terminal status the run finished with: `completed`, `failed`,
    /// `cancelled` or `timed_out` (FR-021).
    pub status: codemason_agent::task::TaskStatus,
    /// The run's execution contract, as the registry recorded it (FR-020).
    pub background: bool,
    /// Whether the run was fire-and-forget (FR-020).
    pub detached: bool,
    /// When the run started, used to derive its duration.
    pub created_at: chrono::DateTime<chrono::Utc>,
    /// When the run finished; the duration is derived from this and
    /// `created_at`.
    pub completed_at: chrono::DateTime<chrono::Utc>,
    /// The report state the run finished with, as derived from its finish
    /// reason (FR-048): a truncated report must stay visible after the row
    /// moves into history, not only while it is live.
    pub report_status: codemason_agent::task::ReportStatus,
    /// Durable copy of the full report (`log/subagents/<task-id>.md`), or
    /// `None` when the in-memory result is the only copy - the history row
    /// then says so rather than leaving the column blank (FR-032, FR-043).
    pub output_file: Option<std::path::PathBuf>,
}

impl CompletedTaskRow {
    /// The explicit no-durable-copy note for this history row, or [`None`]
    /// when a durable copy exists (spec `agentssetup` FR-032, FR-043).
    ///
    /// Every history row is finished by construction, so absence is decided by
    /// `output_file` alone: a row that carries no path had its
    /// `persist_task_output` fail, and saying nothing would let a reader
    /// assume a report file exists. The wording is
    /// [`IN_MEMORY_REPORT_NOTE`](codemason_agent::tool::wait_agents::IN_MEMORY_REPORT_NOTE),
    /// the same constant `list_agents` and `wait_agents` print, so the panel
    /// and the tools cannot describe one condition two ways.
    #[must_use]
    pub fn durable_copy_absence(&self) -> Option<&'static str> {
        if self.output_file.is_some() {
            return None;
        }
        Some(codemason_agent::tool::wait_agents::IN_MEMORY_REPORT_NOTE)
    }

    /// The wall-clock duration of the run, in seconds.
    ///
    /// Derived rather than stored so a history row cannot disagree with its
    /// own timestamps; a clock that moved backwards (or a task that finished
    /// within the same second) yields `0` instead of a negative or wrapped
    /// value.
    #[must_use]
    pub fn duration_secs(&self) -> u64 {
        (self.completed_at - self.created_at)
            .num_seconds()
            .max(0)
            .unsigned_abs()
    }
}

/// A single completed LLM request used for `/llmstats` aggregation.
#[derive(Debug, Clone)]
pub struct LlmRequestStat {
    /// Provider/model identifier captured when the response completed.
    pub model_ref: String,
    /// Round-trip time for the request in milliseconds.
    pub elapsed_ms: u64,
    /// Prompt/input tokens reported by the provider.
    pub input_tokens: u64,
    /// Output/completion tokens reported by the provider.
    pub output_tokens: u64,
}

/// Aggregated LLM performance metrics for a single model in the current session.
#[derive(Debug, Clone, Copy)]
pub struct LlmStatsSummary {
    /// Number of completed request samples.
    pub samples: usize,
    /// Average round-trip latency in milliseconds.
    pub avg_elapsed_ms: f64,
    /// Average prompt/input throughput in tokens per second.
    pub avg_prompt_tps: f64,
    /// Average output throughput in tokens per second.
    pub avg_output_tps: f64,
}

/// One named contributor inside a context partition (a tool, a skill, a
/// memory entry, an instruction file or a message role), with its token
/// estimate.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct ContextItem {
    /// What the item is called in the Context panel, e.g. `bash` or
    /// `github: create_issue`.
    pub name: String,
    /// Token estimate of the item's share of its partition.
    pub tokens: u64,
    /// For a tool item, whether the next request sends its definition:
    /// `Some(true)` advertised (base or loaded), `Some(false)` deferred behind
    /// `load_tools`, `None` for a non-tool item.
    pub sent: Option<bool>,
    /// For a tool item, the bundle that groups it (its permission family,
    /// `core`, `mcp:<server-id>` or `plugin:<plugin-id>`); `None` for a
    /// non-tool item. The tool lists are grouped by this and sorted by tool name
    /// inside each group.
    pub group: Option<String>,
}

impl ContextItem {
    /// A non-tool item, with no sent/deferred marker and no group.
    #[must_use]
    pub fn new(name: String, tokens: u64) -> Self {
        Self {
            name,
            tokens,
            sent: None,
            group: None,
        }
    }
}

/// The per-item breakdown of the context partitions. The tool lists hold every
/// tool the session can advertise: the ones the next request sends
/// (`sent: Some(true)`) plus the deferred ones behind `load_tools`
/// (`sent: Some(false)`, lazy mode only). They are grouped by bundle
/// (`group`, in `/tools list` section order) and sorted by tool name inside
/// each group. The advertised tools' tokens equal
/// [`ContextPartitionSnapshot::tool_catalog_tokens`]; the deferred ones are not
/// part of that partition. The other lists (skills, memories, instruction
/// files, history) are sorted largest first and are breakdowns of their
/// partition and may sum to less (section headers are not items).
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct ContextItems {
    /// Tools built into codemason (and plugin tools).
    pub built_in_tools: Vec<ContextItem>,
    /// Tools bridged from MCP servers, named `server: tool`.
    pub mcp_tools: Vec<ContextItem>,
    /// Skills listed in the system prompt.
    pub skills: Vec<ContextItem>,
    /// Memory entries injected into the system prompt.
    pub memories: Vec<ContextItem>,
    /// The instruction file (AGENTS.md, CLAUDE.md, ...) loaded into the
    /// system prompt.
    pub instruction_files: Vec<ContextItem>,
    /// The conversation history, by message role.
    pub history: Vec<ContextItem>,
}

/// Snapshot of every context-window partition for the Context side panel.
///
/// FR-012: `total_tokens` is the sum of the four top-level partitions the
/// model actually receives (`system_prompt` - which itself includes the
/// [`Self::skills_tokens`], [`Self::memory_tokens`] and
/// [`Self::agents_md_tokens`] sub-breakdowns - plus tool catalog, tool
/// metadata/wrapper overhead and the conversation history), so the sub-
/// partitions are displayed as a breakdown and never added twice.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct ContextPartitionSnapshot {
    /// Byte/token estimate of the assembled system prompt (FR-005),
    /// inclusive of the skills, memory and AGENTS.md sub-partitions below.
    pub system_prompt_tokens: u64,
    /// Byte/token estimate of the visible tool catalog definitions (FR-006).
    pub tool_catalog_tokens: u64,
    /// Per-tool provider wire-envelope overhead added to the catalog
    /// (FR-007).
    pub tool_metadata_tokens: u64,
    /// Number of tool definitions the next request advertises: the adopted
    /// set's size in lazy mode, the registry's in eager mode (spec
    /// `metatoolspec` FR-018).
    pub tool_advertised_count: usize,
    /// Number of deferred tool definitions the session can load with
    /// `load_tools` (0 when lazy mode is off).
    pub tool_deferred_count: usize,
    /// Number of tools loaded into the adopted set this session.
    pub tool_loaded_count: usize,
    /// Estimated tokens of the deferred definitions. Not counted in
    /// [`Self::tool_catalog_tokens`], which counts the advertised definitions
    /// only (FR-018).
    pub tool_deferred_tokens: u64,
    /// Byte/token estimate of the conversation history (FR-008).
    pub history_tokens: u64,
    /// Number of messages in the conversation history (FR-008): the stored
    /// history the agent loads, when the session has one.
    pub history_message_count: usize,
    /// Number of messages in the frontend's in-memory history when the
    /// snapshot was taken; `App::poll_context_snapshot_refresh` drops a
    /// snapshot whose count no longer matches (the history changed while it
    /// was computed).
    pub memory_message_count: usize,
    /// Skills context injected into the system prompt (FR-009 sub-partition).
    pub skills_tokens: u64,
    /// Memory injections inside the system prompt (FR-009 sub-partition).
    pub memory_tokens: u64,
    /// AGENTS.md guideline block inside the system prompt
    /// (FR-009 sub-partition).
    pub agents_md_tokens: u64,
    /// Model context-window capacity when the provider advertises one
    /// (FR-010); `None` equals "unknown" (FR-011).
    pub context_window_tokens: Option<usize>,
    /// Provider-reported input tokens of the last LLM request, i.e. the
    /// actual context size sent to the model on the most recent turn
    /// (mirrors the status bar's `ctx:` indicator). Zero until the first
    /// `TokenUsage` event of the session arrives.
    pub last_input_tokens: u64,
    /// The per-item breakdown of the partitions above.
    pub items: ContextItems,
}

impl ContextPartitionSnapshot {
    /// Sum of the top-level partitions sent to the model (FR-012).
    ///
    /// The skills/memory/AGENTS.md fields are sub-slices of
    /// `system_prompt_tokens` and are deliberately excluded from the sum to
    /// avoid double counting.
    #[must_use]
    pub fn total_tokens(&self) -> u64 {
        self.system_prompt_tokens
            + self.tool_catalog_tokens
            + self.tool_metadata_tokens
            + self.history_tokens
    }

    /// Tokens the last request used: the provider-reported input count once
    /// the provider has reported one, and the sum of the partitions before
    /// that (FR-012).
    ///
    /// The two measure the same thing differently - [`Self::total_tokens`]
    /// counts what codemason assembled, `last_input_tokens` is what the
    /// provider counted on the wire - and the reported count wins whenever
    /// there is one, because it is what the model actually received. Every
    /// surface that shows context usage (the status bar, the dock tab and the
    /// Context panel's header) reads this, so none of them can report a
    /// different figure for the same window.
    #[must_use]
    pub fn used_tokens(&self) -> u64 {
        if self.last_input_tokens > 0 {
            self.last_input_tokens
        } else {
            self.total_tokens()
        }
    }

    /// Remaining context-window headroom in tokens (FR-012), or `None` when
    /// the model's capacity is unknown (FR-011). It is measured from
    /// [`Self::used_tokens`], so it is the reported headroom once the provider
    /// has reported a count, and saturates at zero when the estimate exceeds
    /// the advertised window.
    #[must_use]
    pub fn remaining_tokens(&self) -> Option<u64> {
        self.context_window_tokens
            .map(|window| (window as u64).saturating_sub(self.used_tokens()))
    }

    /// Percentage of the context window consumed by a partition value
    /// (FR-010), or `None` when the capacity is unknown (FR-011).
    /// The result is capped at 100% so the panel never displays values
    /// above 100% when the estimator briefly exceeds the advertised window.
    #[must_use]
    pub fn percent_of_window(&self, tokens: u64) -> Option<f64> {
        let window = self.context_window_tokens?;
        if window == 0 {
            return None;
        }
        Some(((tokens as f64 / window as f64) * 100.0).min(100.0))
    }

    /// Percentage of the context window consumed by all top-level
    /// partitions (FR-010/FR-012).
    #[must_use]
    pub fn total_percent(&self) -> Option<f64> {
        self.percent_of_window(self.total_tokens())
    }
}

/// Providers that codemason can connect to.
///
/// Local/keyless providers are listed first so users can quickly find them,
/// followed by cloud providers in rough priority order.
pub const PROVIDER_LIST: &[(&str, &str)] = &[
    ("ollama", "Ollama (Local)"),
    ("ollama_cloud", "Ollama Cloud"),
    ("anthropic", "Anthropic (Claude)"),
    ("openai", "OpenAI (GPT)"),
    ("openai_account", "OpenAI Account (ChatGPT)"),
    ("gemini", "Google Gemini"),
    ("xai", "xAI (Grok)"),
    ("huggingface", "Hugging Face"),
    ("generic_openai", "Generic OpenAI API"),
    ("azure_foundry", "Azure AI Foundry"),
    ("azure_resource", "Azure Resource (File)"),
    ("bedrock", "Amazon Bedrock"),
    ("copilot", "GitHub Copilot"),
    ("openrouter", "OpenRouter"),
    ("router", "Model Router"),
];

/// Entry in the model picker with full metadata for table display.
#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct ModelPickerEntry {
    /// The provider identifier this model belongs to (e.g. "ollama").
    pub provider_id: String,
    /// Model identifier (e.g. "gpt-4o").
    pub id: String,
    /// Human-readable display name.
    pub name: String,
    /// Runtime context budget in tokens (what compaction and the context panel
    /// measure against).
    pub context_window: usize,
    /// The provider's advertised maximum context window, when it reports one
    /// larger than [`Self::context_window`]; display surfaces (the model
    /// picker, `/provider show`) show this through
    /// [`Self::display_context_window`].
    pub max_context_window: Option<usize>,
    /// Max output tokens, if specified.
    pub max_output: Option<usize>,
    /// Input cost per million tokens.
    pub cost_input: f64,
    /// Output cost per million tokens.
    pub cost_output: f64,
    /// Whether the model supports reasoning.
    pub reasoning: bool,
    /// Whether the model supports vision.
    pub vision: bool,
    /// Whether the model supports tool use.
    pub tool_use: bool,
    /// Supported thinking levels for this model.
    pub thinking_levels: Vec<codemason_types::ThinkingLevel>,
    /// Effective default thinking configuration for this model after config overlays.
    pub thinking_config: Option<codemason_types::ThinkingConfig>,
    /// Cost tier label (e.g., "Free", "Low", "Medium", "High", "Premium").
    /// For Copilot, this shows the premium request tier based on multiplier.
    pub cost_tier: String,
    /// Cost multiplier relative to baseline (e.g., "0x", "1x", "3x", "10x").
    /// For Copilot, this is the premium request multiplier from GitHub docs.
    /// For other providers, this is relative to the least expensive model.
    pub cost_multiplier: String,
}

impl ModelPickerEntry {
    /// The context window to show for this model: the advertised maximum when
    /// the provider reports one, else the runtime budget in
    /// [`Self::context_window`].
    #[must_use]
    pub fn display_context_window(&self) -> usize {
        self.max_context_window
            .map_or(self.context_window, |max| max.max(self.context_window))
    }
}

/// Cached rendered lines for a single message (FR-003, FR-006).
///
/// The raw `lines` are width-independent (they are the un-wrapped
/// [`StyledLine`] values produced by `message_to_lines`).  The `wrapped_lines` are
/// the same lines pre-wrapped at the cached terminal width (styles were
/// preserved); `wrapped_count` is `wrapped_lines.len()`, and `content_lines`
/// is the plain-text projection of the wrapped rows (for text-selection
/// copy).  Scroll geometry and the visible-window slice are both taken from
/// `wrapped_lines` so the two coordinate systems can never diverge.
#[derive(Clone)]
pub struct MessageLineGroup {
    /// Un-wrapped rendered lines for this message.
    pub lines: Vec<StyledLine>,
    /// Pre-wrapped styled lines at the cached width (one per display row).
    pub wrapped_lines: Vec<StyledLine>,
    /// Word-wrapped plain-text content lines (for text-selection copy).
    pub content_lines: Vec<String>,
    /// Number of wrapped lines this message occupies at the cached width.
    pub wrapped_count: u16,
    /// `Message::edit_seq` of the message this group was rendered from.
    pub edit_seq: u64,
}

/// Cached rendered lines for a single log entry.
///
/// Mirrors [`MessageLineGroup`] for the log panel: the un-wrapped `Line`
/// values are width-independent and rendered once per entry; the wrapped
/// rows, `content_lines`, and `wrapped_count` are recomputed only when the
/// terminal width changes.  The `version` mirrors the entry's own `seq`, so
/// only newly-added entries are re-rendered.
#[derive(Clone)]
pub struct LogLineGroup {
    /// Un-wrapped rendered lines for this log entry.
    pub lines: Vec<StyledLine>,
    /// Pre-wrapped styled lines at the cached width (one per display row).
    pub wrapped_lines: Vec<StyledLine>,
    /// Word-wrapped plain-text content lines (for text-selection copy).
    pub content_lines: Vec<String>,
    /// Number of wrapped lines this entry occupies at the cached width.
    pub wrapped_count: u16,
    /// `LogEntry::seq` of the entry this group was rendered for.
    pub version: u64,
}

/// Spinner state shown while a provider is fetching its model list.
#[derive(Debug, Clone)]
pub struct ModelLoadingState {
    /// Provider identifier.
    pub provider_id: String,
    /// Human-readable provider name.
    pub provider_name: String,
    /// When the loading started (for spinner animation).
    pub started_at: std::time::Instant,
}

/// Progress state shown while a provider is downloading a model.
#[derive(Debug, Clone)]
pub struct ModelDownloadState {
    /// Provider identifier.
    pub provider_id: String,
    /// Model identifier being downloaded.
    pub model_id: String,
    /// Current download progress (0.0-100.0).
    pub percent: f32,
    /// When the download started (for elapsed time display).
    pub started_at: std::time::Instant,
}

/// Which product is running a device-authorization flow.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum DeviceFlowKind {
    /// GitHub Copilot provider setup.
    Copilot,
    /// GitHub VCS tools setup (`/github login`).
    GitHub,
    /// OpenAI account provider setup (spec `codexauth` FR-002).
    OpenAiAccount,
}

/// State of the interactive provider-setup dialog.
#[derive(Debug, Clone)]
pub enum ProviderSetupStep {
    /// Choosing which provider to configure.
    SelectProvider {
        /// Index of the highlighted provider in [`PROVIDER_LIST`].
        selected: usize,
        /// When `true` (invoked by `/provider`) the API-key prompt is always
        /// shown after selecting a provider, even when a key is already
        /// registered, so the user can edit it. When `false` (invoked by
        /// `/model`) selecting an already-configured provider skips straight
        /// to the model list.
        force_key_entry: bool,
    },
    /// Asking before a provider's stored credential is cleared.
    ///
    /// Asked from [`Self::SelectProvider`] by a provider row's Clear button.
    /// Enter clears the stored credential and returns to the provider list;
    /// Esc returns to the list without clearing anything.
    ClearCredentialConfirm {
        /// The provider whose stored credential would be cleared.
        provider_id: String,
        /// The provider's display name, named in the question.
        provider_name: String,
        /// Index of the highlighted provider in [`PROVIDER_LIST`], so answering
        /// returns to the same list step.
        selected: usize,
        /// The `force_key_entry` of the list step the question was asked from.
        force_key_entry: bool,
    },
    /// Entering an API key for the chosen provider.
    EnterKey {
        /// The provider id (e.g. "anthropic").
        provider_id: String,
        /// Human-readable display name.
        provider_name: String,
        /// The key text entered so far.
        key_field: crate::input_field::InputField,
        /// Optional API base URL (used by Generic OpenAI API provider).
        endpoint_field: crate::input_field::InputField,
        /// Which field is currently focused (0 = key, 1 = endpoint).
        active_field: u8,
        /// Optional error message from a previous attempt.
        error: Option<String>,
    },
    /// Waiting for the user to complete device-flow authorisation.
    DeviceFlowPending {
        /// Which product flow this dialog represents.
        flow: DeviceFlowKind,
        /// Short code the user enters at the verification URL.
        user_code: String,
        /// URL the user must visit (e.g. `https://github.com/login/device`).
        verification_uri: String,
        /// Error shown in the dialog when the flow failed (FR-011), if any.
        error: Option<String>,
    },
    /// Offering to import an existing Codex CLI ChatGPT sign-in (spec `codexauth`
    /// FR-012).
    OfferCodexImport {
        /// Codex CLI auth file being offered, shown to the reader.
        path: String,
        /// Error shown in the dialog when the import could not be completed.
        error: Option<String>,
    },
    /// Choosing an Azure deployment from the user's azureresources.json file.
    SelectAzureResource {
        /// Parsed entries from the file.
        entries: Vec<codemason_agent::provider::azure_resource::AzureResourceEntry>,
        /// Index of the highlighted entry.
        selected: usize,
        /// Optional error message (e.g. file not found).
        error: Option<String>,
    },
    /// Loading the model list for a provider (shows a spinner popup).
    LoadingModels {
        /// The provider id (e.g. "anthropic").
        provider_id: String,
        /// Human-readable provider display name.
        provider_name: String,
    },
    /// Choosing which model to use from the selected provider.
    SelectModel {
        /// The provider id (e.g. "anthropic").
        provider_id: String,
        /// Human-readable provider display name.
        provider_name: String,
        /// Available models with full metadata.
        models: Vec<ModelPickerEntry>,
        /// Index of the highlighted model.
        selected: usize,
    },
    /// Choosing which thinking level to use for the selected model.
    SelectThinkingLevel {
        /// The provider id (e.g. "anthropic").
        provider_id: String,
        /// Human-readable provider display name.
        provider_name: String,
        /// The selected model entry.
        model: ModelPickerEntry,
        /// Index of the highlighted thinking level.
        selected: usize,
    },
    /// Setup complete - briefly confirm success.
    Done {
        /// Provider that was just configured.
        provider_name: String,
        /// Model that was selected, if any.
        model_name: Option<String>,
    },
    /// Choosing which agent to switch to.
    SelectAgent {
        /// Available agent names, descriptions, and custom flag.
        agents: Vec<(String, String, bool)>,
        /// Index of the highlighted agent.
        selected: usize,
    },
    /// Choosing which already-configured provider to switch to.
    ///
    /// Distinct from `SelectProvider` which lists *all* providers for first-time
    /// setup. This variant lists only those that have usable credentials, and is
    /// used by the `/model` slash-command flow.
    SelectConfiguredProvider {
        /// Configurable providers that have usable credentials.
        providers: Vec<ConfiguredProvider>,
        /// Index of the highlighted provider.
        selected: usize,
    },
    /// Choosing which provider to show configuration for.
    ShowProviderConfig {
        /// Configurable providers that have usable credentials.
        providers: Vec<ConfiguredProvider>,
        /// Index of the highlighted provider.
        selected: usize,
    },
    /// Choosing which provider to reset and remove credentials for.
    ResetProvider {
        /// Index of the highlighted provider in [`PROVIDER_LIST`].
        selected: usize,
    },
    // -- GitLab setup steps --------------------------------------------
    /// Multi-field GitLab configuration: instance URL, PAT, username.
    ///
    /// Tab cycles between fields; Enter validates and saves.
    GitLabSetup {
        /// The instance URL entered so far (e.g. `https://gitlab.com`), with
        /// its caret and selection.
        url: crate::input_field::InputField,
        /// The personal access token entered so far, with its caret and
        /// selection.
        token: crate::input_field::InputField,
        /// Which field is currently focused (0 = URL, 1 = Token).
        active_field: u8,
        /// Optional error message from a previous attempt.
        error: Option<String>,
    },
    /// GitLab token validation in progress (async background task).
    GitLabValidating {
        /// Instance URL being validated.
        instance_url: String,
        /// Token being validated.
        token: String,
    },
    // -- Router (Model Router) setup steps -----------------------------
    /// Configure the router virtual provider cluster: provider multi-selection
    /// and tier-bucket assignment (FR-003).
    SetupRouter {
        /// Configured concrete providers that can feed the router buckets.
        providers: Vec<ConfiguredProvider>,
        /// IDs of providers that have been selected for the cluster palette.
        selected_provider_ids: Vec<String>,
        /// Currently highlighted provider in the multi-selection list.
        selected_provider_index: usize,
        /// In-memory draft [`RouterConfig`] being edited.
        ///
        /// [`RouterConfig`]: codemason_llm::providers::router_config::RouterConfig
        draft_config: codemason_llm::providers::router_config::RouterConfig,
        /// Which of the four buckets is active when the right pane is focused.
        active_bucket: codemason_llm::providers::router_config::Tier,
        /// Which item is active in the active bucket (0 = first model).
        active_bucket_index: usize,
        /// Whether the left provider pane (true) or right bucket pane (false)
        /// has input focus.
        left_pane_focused: bool,
        /// Optional error or validation message shown in the panel footer.
        error: Option<String>,
    },
    /// Model picker shown after selecting a provider in the router setup flow.
    /// The chosen model is assigned to the currently selected bucket.
    SelectRouterModel {
        /// Provider being configured for the active bucket.
        provider_id: String,
        /// Provider display name.
        provider_name: String,
        /// Available models with full metadata.
        models: Vec<ModelPickerEntry>,
        /// Index of the highlighted model.
        selected: usize,
        /// Which tier bucket the model will be assigned to.
        target_tier: codemason_llm::providers::router_config::Tier,
    },
}

impl ProviderSetupStep {
    /// The GitLab setup form with `url` and `token` filled in, the URL field
    /// active and both carets at the start of their text.
    ///
    /// # Arguments
    ///
    /// * `url` - the instance URL to show.
    /// * `token` - the personal access token to show.
    /// * `error` - the message from a previous attempt, if any.
    #[must_use]
    pub fn gitlab_setup(url: String, token: String, error: Option<String>) -> Self {
        let mut url_field = crate::input_field::InputField::new();
        url_field.set_text(url, 0);
        let mut token_field = crate::input_field::InputField::new();
        token_field.set_text(token, 0);
        Self::GitLabSetup {
            url: url_field,
            token: token_field,
            active_field: 0,
            error,
        }
    }
}

/// Information about a configured provider.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ConfiguredProvider {
    /// Provider identifier (e.g. "anthropic").
    pub id: String,
    /// Human-readable name.
    pub name: String,
    /// How the key was found.
    pub source: ProviderSource,
}

/// Where a provider key came from.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ProviderSource {
    /// From an environment variable.
    EnvVar,
    /// From the codemason database.
    Database,
    /// Auto-discovered (e.g. Copilot IDE config).
    AutoDiscovered,
}

/// The triggers taken by built-in commands and user-invocable skills: the
/// collision surface for user-defined and plugin-contributed commands.
fn builtin_and_skill_triggers(working_dir: &std::path::Path) -> BTreeSet<String> {
    let mut existing: BTreeSet<String> = SLASH_COMMANDS
        .iter()
        .map(|c| c.trigger.to_string())
        .collect();
    let skill_dirs = codemason_agent::Config::load()
        .map(|c| c.skill_dirs)
        .unwrap_or_default();
    let registry = codemason_agent::skill::SkillRegistry::load(working_dir, &skill_dirs);
    existing.extend(
        registry
            .list_user_invocable()
            .into_iter()
            .map(|s| s.name.clone()),
    );
    existing
}

/// Resolve the plugin-contributed slash commands for the current session
/// (spec `plugins` FR-031). The built-in `SLASH_COMMANDS` triggers and any
/// user-invocable skill names are passed as the collision surface so a plugin
/// command registers under its bare name only when free, otherwise under the
/// namespaced `plugin:<id>:<name>` trigger (or is dropped if both are taken).
#[must_use]
pub fn plugin_commands_for_surface(
    working_dir: &std::path::Path,
) -> Vec<codemason_agent::plugin::PluginCommand> {
    plugin_commands_with_running(working_dir, &[])
}

/// [`plugin_commands_for_surface`] plus the commands the `running` plugins
/// registered in JavaScript.
#[must_use]
pub fn plugin_commands_with_running(
    working_dir: &std::path::Path,
    running: &[RunningPluginCommand],
) -> Vec<codemason_agent::plugin::PluginCommand> {
    let mut existing = builtin_and_skill_triggers(working_dir);
    existing.extend(
        codemason_agent::user_command::load_user_commands(working_dir, &existing)
            .0
            .into_iter()
            .map(|c| c.name),
    );
    codemason_agent::plugin::plugin_commands_with_running(working_dir, &existing, running)
}

/// A slash command a running plugin handles in JavaScript, with the plugin's id.
pub type RunningPluginCommand = (String, codemason_plugins::PluginCommandDef);

/// Resolve the user-defined slash commands (`commands/*.md`) for the current
/// session. A file whose name is already a built-in command or a
/// user-invocable skill is skipped and logged at `warn!`.
#[must_use]
pub fn user_commands_for_surface(
    working_dir: &std::path::Path,
) -> Vec<codemason_agent::user_command::UserCommand> {
    let (commands, diagnostics) = codemason_agent::user_command::load_user_commands(
        working_dir,
        &builtin_and_skill_triggers(working_dir),
    );
    for diagnostic in diagnostics {
        tracing::warn!(%diagnostic, "skipped user command file");
    }
    commands
}

/// A registered slash command.
#[derive(Debug, Clone)]
pub struct SlashCommandDef {
    /// The trigger word (without the leading `/`).
    pub trigger: &'static str,
    /// Short description shown in the menu.
    pub description: &'static str,
}

/// All available slash commands.
pub const SLASH_COMMANDS: &[SlashCommandDef] = &[
    SlashCommandDef {
        trigger: "about",
        description: "Show application info, version, and authors",
    },
    SlashCommandDef {
        trigger: "agent",
        description: "Switch the active agent: /agent [<name>] | /agent help",
    },
    SlashCommandDef {
        trigger: "agents",
        description: "List all agents - built-in and custom",
    },
    SlashCommandDef {
        trigger: "browse_refresh",
        description: "Refresh the @ file-picker project index",
    },
    SlashCommandDef {
        trigger: "bench",
        description: "Benchmark runner: /bench list|init <suite-or-all-or-full>|show|run <target>|status|open last|cancel",
    },
    SlashCommandDef {
        trigger: "backend",
        description: "Execution backend: /backend [<kind>] | open the switcher, or switch to a kind",
    },
    SlashCommandDef {
        trigger: "desk",
        description: "Let models look at windows you share: /desk | on | off | windows | help",
    },
    SlashCommandDef {
        trigger: "sandboxes",
        description: "Sandboxes on other systems: /sandboxes | list | stop <session> | delete <session> [--yes] | cleanup [--yes] | help",
    },
    SlashCommandDef {
        trigger: "clear",
        description: "Clear message history for the current session",
    },
    SlashCommandDef {
        trigger: "clip",
        description: "Copy the rendered message-window contents to the system clipboard",
    },
    SlashCommandDef {
        trigger: "cancel",
        description: "Cancel a background task (/cancel <task_id_prefix> | /cancel help)",
    },
    SlashCommandDef {
        trigger: "config",
        description: "Configuration: /config show|save|list|help",
    },
    SlashCommandDef {
        trigger: "context",
        description: "Manage context cache: /context refresh | /context help",
    },
    SlashCommandDef {
        trigger: "scheduled",
        description: "Scheduled jobs: /scheduled [list] | add <name> <agent> <schedule> \"<prompt>\" | add --workflow <workflow> <name> <schedule> [input=value ...] | remove|enable|disable|detail|run <id> | log [id] | help",
    },
    SlashCommandDef {
        trigger: "compact",
        description: "Summarise and compact the conversation history; `prune [--all] [--dry-run]` deletes superseded summaries",
    },
    SlashCommandDef {
        trigger: "gcf",
        description: "Toggle GCF encoding of tool results: /gcf on|off|show|help",
    },
    SlashCommandDef {
        trigger: "inbox",
        description: "Triage inbox: /inbox list|claim <id>|dismiss <id>|clear|help",
    },
    SlashCommandDef {
        trigger: "cost",
        description: "Show session token usage and cost: /cost [refresh [on|off]]",
    },
    SlashCommandDef {
        trigger: "help",
        description: "Show available slash commands",
    },
    SlashCommandDef {
        trigger: "history",
        description: "Browse and re-use previous inputs; /history [filter] restricts to matching entries (^/v to select, Enter to insert, c to copy to clipboard); /history help",
    },
    SlashCommandDef {
        trigger: "log",
        description: "Log panel: /log [clear subagents|panics|research|editlog|help]",
    },
    SlashCommandDef {
        trigger: "loop",
        description: "Goal-driven agent loop: /loop opens setup, /loop <agent> <goal> starts, /loop pause|resume|stop|status act on it, /loop help shows usage",
    },
    SlashCommandDef {
        trigger: "stats",
        description: "Usage and cost across sessions: /stats [--days N] [--project] [--json] | /stats help",
    },
    SlashCommandDef {
        trigger: "llmstats",
        description: "Show average LLM response time and token throughput",
    },
    SlashCommandDef {
        trigger: "model",
        description: "Switch the active model, or show metadata with /model show (/model help for usage)",
    },
    SlashCommandDef {
        trigger: "thinking",
        description: "Switch the current thinking level: /thinking auto|off|low|medium|high",
    },
    SlashCommandDef {
        trigger: "provider",
        description: "Change provider, show config, or configure model router: /provider [show|router|help]",
    },
    SlashCommandDef {
        trigger: "provider_reset",
        description: "Reset the current provider and remove stored credentials",
    },
    SlashCommandDef {
        trigger: "queue",
        description: "Inspect the message input queue: /queue [list|clear|next|help]",
    },
    SlashCommandDef {
        trigger: "quit",
        description: "Exit codemason",
    },
    SlashCommandDef {
        trigger: "exit",
        description: "Exit codemason (alias of /quit)",
    },
    SlashCommandDef {
        trigger: "reload",
        description: "Reload customizations (/reload [all|config|mcp|skills|agents])",
    },
    SlashCommandDef {
        trigger: "session",
        description: "Sessions: /session [list] | new | switch | close | rename | pin | archive",
    },
    SlashCommandDef {
        trigger: "autofix",
        description: "PR/MR Auto-fix: /autofix [status] | bind [number|url] | unbind | on | off",
    },
    SlashCommandDef {
        trigger: "review",
        description: "PR review: /review [<number or URL>] | on | off | model [<provider>/<model>|default] | status | help",
    },
    SlashCommandDef {
        trigger: "project",
        description: "Projects: /project [show] | list | add | rename | model | refresh | prune | remove",
    },
    SlashCommandDef {
        trigger: "resume",
        description: "Resume the agent from where it was halted (/resume help)",
    },
    SlashCommandDef {
        trigger: "system",
        description: "Override the agent system prompt (/system <prompt> | /system help)",
    },
    SlashCommandDef {
        trigger: "template",
        description: "List and apply reusable prompt templates: /template [name] [args]",
    },
    SlashCommandDef {
        trigger: "skills",
        description: "List all registered skills and their descriptions (/skills help)",
    },
    SlashCommandDef {
        trigger: "skill",
        description: "Load or inspect skill packs (/skill [name] | /skill list | /skill help)",
    },
    SlashCommandDef {
        trigger: "mcp",
        description: "MCP servers: /mcp [status] | /mcp config | /mcp discover | /mcp connect <id> | /mcp disconnect <id> | /mcp help",
    },
    SlashCommandDef {
        trigger: "task",
        description: "Toggle the TASKS side panel, or list/help tasks: /task [list|help]",
    },
    SlashCommandDef {
        trigger: "team",
        description: "Team management (/team help|status|show [name]|create/delete <name>|close|message <id> <text>|tasks|clear|cleanup|test)",
    },
    SlashCommandDef {
        trigger: "teams",
        description: "Alias of /team (supports /teams show <name>)",
    },
    SlashCommandDef {
        trigger: "swarm",
        description: "Auto-decompose a goal into parallel subtasks (/swarm <prompt> | /swarm status | /swarm help)",
    },
    SlashCommandDef {
        trigger: "spawn",
        description: "Spawn a detached background sub-agent that nothing waits on: /spawn <agent> <prompt...> | /spawn help",
    },
    SlashCommandDef {
        trigger: "bash",
        description: "Manage bash command lists: /bash add|remove allow|deny <entry> [--global] | show | help",
    },
    SlashCommandDef {
        trigger: "dirs",
        description: "Manage directory/file permission lists: /dirs add|remove allow|deny <pattern> [--global] | show | help",
    },
    SlashCommandDef {
        trigger: "theme",
        description: "Switch the colour theme: /theme opens the picker, /theme <name>|system|dark|light switches (/theme help)",
    },
    SlashCommandDef {
        trigger: "verbosity",
        description: "Set how much the transcript shows: /verbosity low|medium|high",
    },
    SlashCommandDef {
        trigger: "thinking-display",
        description: "Set how thinking text shows: /thinking-display show|hide|collapse",
    },
    SlashCommandDef {
        trigger: "yolo",
        description: "Toggle YOLO mode - bypass all command validation and tool restrictions (/yolo help)",
    },
    SlashCommandDef {
        trigger: "spec",
        description: "Specification management: /spec create|add|delete|list|search|validate|status|task|govcreate <specid> <content-ref> <target-folder> [flags]|help",
    },
    SlashCommandDef {
        trigger: "plugins",
        description: "Plugin management: /plugins list [--verbose] | add <source> [--force] | remove <pluginid> | enable <pluginid> | disable <pluginid> | test <pluginid> | stores | marketplace show | help",
    },
    SlashCommandDef {
        trigger: "connectors",
        description: "Connector management: /connectors list [--verbose] [--category <name>] | claude [query] [--category <name>] [--refresh] | add <id|source> [--force] [--url <address>] | remove <id> | enable <id> | disable <id> | connect <id> | disconnect <id> | auth <id> | test <id> | stores [--check] | marketplace show | help",
    },
    SlashCommandDef {
        trigger: "research",
        description: "Research system: /research create [--mode tiered|supervisor|competitive] [--summarization-model <model>] [--evaluate] [other flags] <name> <topic...> | list | open | search | show | delete | archive | cluster | deck <name> [--from DATE] [--to DATE] [--elements LIST] [--include-old] [--out PATH] [--force]",
    },
    SlashCommandDef {
        trigger: "new",
        description: "Scaffold a new project: /new --language <lang> --type <type> [--stack <name>] [--github | --gitlab] | /new help",
    },
    SlashCommandDef {
        trigger: "autopilot",
        description: "Autonomous operation: /autopilot on [--max-tokens N] [--max-time N] | off | status | help",
    },
    SlashCommandDef {
        trigger: "plan",
        description: "Delegate planning to the plan agent: /plan <task description> | /plan help",
    },
    SlashCommandDef {
        trigger: "mode",
        description: "Set agent role mode: /mode architect|coder|reviewer|debugger|tester|off|help",
    },
    SlashCommandDef {
        trigger: "memory",
        description: "Memory panel (Alt+M): /memory | /memory show | /memory clear | /memory help",
    },
    SlashCommandDef {
        trigger: "db",
        description: "Session database: /db prune [--days N] [--dry-run] deletes old messages (sessions are kept) | /db help",
    },
    SlashCommandDef {
        trigger: "github",
        description: "GitHub integration: /github login | logout | status | help",
    },
    SlashCommandDef {
        trigger: "gitlab",
        description: "GitLab integration: /gitlab setup | logout | status | help",
    },
    SlashCommandDef {
        trigger: "update",
        description: "Check for or install updates: /update | /update install | /update help",
    },
    SlashCommandDef {
        trigger: "doctor",
        description: "Run system diagnostics (providers, git, ripgrep, MCP, memory); /doctor help for details",
    },
    SlashCommandDef {
        trigger: "webapi",
        description: "Manage the HTTP REST API: /webapi enable | disable | help",
    },
    SlashCommandDef {
        trigger: "websearch",
        description: "Web search engine diagnostics: /websearch show | test | help",
    },
    SlashCommandDef {
        trigger: "init",
        description: "Analyse the project and write a summary, or create a default config: /init [config|help]",
    },
    SlashCommandDef {
        trigger: "codeindex",
        description: "Manage codebase index: /codeindex on|off|show|lang|reindex|rebuild|graph <build|export|lang>|explain <symbol>|path <A> <B>|communities|godnodes|help",
    },
    SlashCommandDef {
        trigger: "status",
        description: "Show status message history: /status [clear]",
    },
    SlashCommandDef {
        trigger: "mouse",
        description: "Toggle mouse support: /mouse on | off | help",
    },
    SlashCommandDef {
        trigger: "tools",
        description: "List every registered tool or control lazy loading: /tools (help) | /tools list [<filter>]|show [<filter>] | /tools lazy on|off|auto[:N]|show|refresh|help | /tools help",
    },
    SlashCommandDef {
        trigger: "router",
        description: "Model router management: /router on|off|status|tiers|weights|boundaries|test|reload|help",
    },
    SlashCommandDef {
        trigger: "startup",
        description: "Show startup timing breakdown for the current session",
    },
    SlashCommandDef {
        trigger: "editlog",
        description: "Edit-operation logging: /editlog on|off|status|show|analyse|clear",
    },
    SlashCommandDef {
        trigger: "bug-report",
        description: "Generate diagnostic bug report with redacted session data (output to log/)",
    },
    SlashCommandDef {
        trigger: "triggers",
        description: "Manage trigger rules: /triggers [list|enable|disable|remove|status|help]",
    },
    SlashCommandDef {
        trigger: "undo",
        description: "Remove the last turn and restore the files it changed; /redo puts it back (/undo help)",
    },
    SlashCommandDef {
        trigger: "redo",
        description: "Restore the turn the last /undo removed (/redo help)",
    },
    SlashCommandDef {
        trigger: "editor",
        description: "Edit the prompt in $VISUAL or $EDITOR (GUI)",
    },
    SlashCommandDef {
        trigger: "name",
        description: "Set a human-readable display name for the session: /name <display-name> | /name help",
    },
    SlashCommandDef {
        trigger: "alog",
        description: "Activity log: /alog help|on|off|config|list|status|delete <run-id> --yes|export <run-id> --yes",
    },
    SlashCommandDef {
        trigger: "toolchain",
        description: "Language toolchain report: /toolchain list [lang] [--json] | /toolchain help",
    },
    SlashCommandDef {
        trigger: "prompt",
        description: "Agent system-prompt inspector: /prompt help|primary [agent]|subagent [agent]|list|<agent>",
    },
    SlashCommandDef {
        trigger: "blueprints",
        description: "List installed team blueprints: /blueprints help|list",
    },
    SlashCommandDef {
        trigger: "osinfo",
        description: "Report host OS and hardware info: /osinfo show [--no-probe]|help",
    },
    SlashCommandDef {
        trigger: "i18n",
        description: "UI language: /i18n on|off|status|list|<locale> | /i18n help",
    },
    SlashCommandDef {
        trigger: "security",
        description: "LLM security analyzer: /security on|off|status|revert | /security help",
    },
    SlashCommandDef {
        trigger: "drift",
        description: "Drift watcher: /drift | on | off | label <value> | export <path> | help",
    },
    SlashCommandDef {
        trigger: "workflow",
        description: "Multi-agent workflows: /workflow [list] | show|validate|run|edit|new <name> | runs | status|view|approve|reject|answer|decline|cancel|resume <run> | help",
    },
];
/// A single entry in the slash-command autocomplete menu.
#[derive(Debug, Clone)]
pub struct SlashMenuEntry {
    /// The trigger word (without the leading `/`).
    pub trigger: String,
    /// Short description shown in the menu.
    pub description: String,
    /// Whether this entry is a skill (vs. a builtin command).
    pub is_skill: bool,
    /// Suggested completions for this command (e.g., team names, agent names).
    pub suggestions: Vec<String>,
    /// Parameter hint shown after command (e.g., `<query>` or `[clear]`).
    pub parameter_hint: Option<String>,
}
/// State of the slash-command autocomplete menu.
#[derive(Debug, Clone)]
pub struct SlashMenuState {
    /// Entries that match the current filter.
    pub matches: Vec<SlashMenuEntry>,
    /// Currently highlighted index within `matches`.
    pub selected: usize,
    /// The filter text typed after `/` (e.g. `"mo"` for `/mo`).
    pub filter: String,
}

/// Pending confirmation for a destructive force-cleanup operation.
#[derive(Debug, Clone)]
pub struct PendingForceCleanup {
    /// The name of the active team (for display).
    pub team_name: String,
    /// Active teammate display names (for modal listing).
    pub active_members: Vec<String>,
}

/// The session worktree a delete confirmation offers to remove as well.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct DeleteWorktree {
    /// The checkout's directory.
    pub path: std::path::PathBuf,
    /// The branch it has checked out, when git could tell.
    pub branch: Option<String>,
}

/// The row action a confirmation dialog is asking about (spec `agentui`
/// T-009): a Sessions pane agent row's Pause, Run or Delete, or a session
/// delete. Nothing runs until the user answers with the action's verb.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum RowAction {
    /// Permanently delete a session and its sub-agent sessions (spec
    /// SESSIONMENU FR-13).
    DeleteSession {
        /// The session the answer deletes.
        session_id: String,
        /// The session title (or `untitled <id>`), for the dialog body.
        title: String,
        /// How many sub-agent, teammate and skill sessions go with it.
        children: usize,
        /// The checkout the session works in, when it has one: the answer also
        /// removes it - and its branch - when the dialog's worktree choice is
        /// ticked ([`PendingRowAction::also_worktree`]).
        worktree: Option<DeleteWorktree>,
    },
    /// Permanently delete several sessions and their sub-agent sessions
    /// (the sidebar's selection menu).
    DeleteSessions {
        /// The sessions the answer deletes.
        session_ids: Vec<String>,
        /// Where they come from (`the selection`).
        label: String,
    },
    /// Delete a project and every session in it; its folder stays on disk
    /// (the project menu).
    DeleteProject {
        /// The project the answer deletes.
        project_id: String,
        /// Its name, for the questions.
        name: String,
        /// All that goes with it, as the dialog lists it.
        contents: Arc<super::ProjectContents>,
        /// Whether this is the second question, about the active sessions.
        asks_sessions: bool,
        /// How many questions came before this one; it tells them apart.
        round: u64,
    },
    /// Remove every message of a session and leave the session itself in
    /// place, unused (the sidebar's `Reset`).
    ResetSession {
        /// The session the answer empties.
        session_id: String,
        /// The session title (or `untitled <id>`), for the dialog body.
        title: String,
        /// How many stored messages go.
        messages: usize,
    },
    /// Pause, run or delete an agent row of the Sessions pane (its row
    /// icons, its menu, `Space` / `Delete`); see [`crate::agent_rows`].
    Agent {
        /// What the answer does.
        verb: crate::agent_rows::AgentVerb,
        /// The row it does it to.
        target: crate::agent_rows::AgentTarget,
        /// The row's name, for the question (`team-leader: alpha`).
        name: String,
        /// How many teammates the action cascades to (leaders only).
        members: usize,
    },
    /// Stop watching a pull/merge request: drop the session's binding, as
    /// `/autofix unbind` does, from the Auto-fix panel's card menu.
    ///
    /// The binding is named, not just the session, because a background bind
    /// can replace a session's request while the dialog is open (a `gh pr
    /// create` in a Bash call binds the new request and forgets the old one).
    /// Answering with only the session id would then unbind the *replacement*,
    /// which the reader never saw and did not ask about, so the answer checks
    /// `forge`/`host`/`repo`/`number` against the live binding - the same four
    /// fields a bind treats as one binding's identity - and leaves a different
    /// one alone.
    RemoveAutofix {
        /// The bound session the request is watched for.
        session_id: String,
        /// `github` or `gitlab`.
        forge: String,
        /// The host the request lives on, e.g. `github.com`.
        host: String,
        /// The repository path, e.g. `owner/name`.
        repo: String,
        /// The PR number or MR iid.
        number: u64,
        /// The request's label, for the question (`PR #12` / `MR !5`).
        label: String,
    },
}

/// The footer hints for the modal row-action dialog (spec `teamssetup` FR-028,
/// FR-032).
///
/// Row verbs are modal: `Space`/`Del` open a two-option dialog whose default
/// is `No`, so an `Enter` on an un-toggled dialog DISMISSES the action. The
/// toggle line names the key pair, and the outcome line names which option
/// performs and which cancels, so "pressed `Enter` and nothing happened" is
/// never the observed behaviour. The confirming option is labelled with the
/// action's own verb ([`RowAction::confirm_label`]), not a generic `Yes`.
pub const ROW_ACTION_TOGGLE_HINT: &str = "Left/Right toggle the selection";

/// The second toggle line, shown only when the dialog offers a session's
/// worktree as well: `W` ticks or unticks that choice without moving the
/// yes/no cursor.
///
/// The worktree choice is a checkbox rather than a third option, so it is one
/// key of its own instead of another stop on the Left/Right cycle, and Enter
/// keeps meaning exactly one thing: the option the cursor is on.
pub const ROW_ACTION_WORKTREE_HINT: &str = "W toggles the session's worktree and branch";

/// The row-action dialog's outcome hint for `action`: the verb's own label,
/// then what Enter and Esc do.
///
/// # Arguments
///
/// * `action` - the pending destructive action.
///
/// # Returns
///
/// One line naming both options and the escape.
#[must_use]
pub fn row_action_outcome_hint(action: &RowAction) -> String {
    format!(
        "Enter on {} performs  Enter on Cancel changes nothing  Esc cancels",
        action.confirm_label()
    )
}

impl RowAction {
    /// The dialog title naming the action (spec `agentui` T-009, FR-036,
    /// FR-037, FR-040).
    ///
    /// A title is fixed text for the four destructive verbs. `ResumeTeammate`
    /// is the one verb the operator reaches for when the popup has told them a
    /// member is stuck, so its title names the member as well as the action
    /// (spec `teamssetup` FR-029): the confirmation has to say *whom* it is
    /// about, not only *what* it does.
    #[must_use]
    pub fn title(&self) -> String {
        match self {
            Self::DeleteSession { .. } => " Delete session? ".to_string(),
            Self::DeleteSessions { session_ids, .. } => {
                format!(" Delete {} sessions? ", session_ids.len())
            }
            Self::DeleteProject {
                contents,
                asks_sessions: true,
                ..
            } => {
                let active = contents.active.len();
                let sessions = if active == 1 { "session" } else { "sessions" };
                format!(" Delete its {active} active {sessions} too? ")
            }
            Self::DeleteProject { .. } => " Delete project? ".to_string(),
            Self::ResetSession { .. } => " Reset session? ".to_string(),
            Self::Agent {
                verb,
                target,
                name,
                members,
            } => crate::agent_rows::question(*verb, target, name, *members),
            Self::RemoveAutofix { label, .. } => {
                format!(" Remove {label} from Auto-fix? ")
            }
        }
    }

    /// The verb its confirming button carries (spec `agentui` T-009).
    ///
    /// The button names what pressing it does. A generic `Yes` next to a
    /// destructive verb makes the reader re-derive the action from the title,
    /// and for the four verbs that end something (`kill`, `cancel`, `shut
    /// down`, `delete`) the dialog's most dangerous click is the one button
    /// whose label says the least. The same word is used in the dialog's
    /// hint, so the button and the key legend name one thing.
    #[must_use]
    pub fn confirm_label(&self) -> &'static str {
        match self {
            Self::DeleteSession { .. }
            | Self::DeleteSessions { .. }
            | Self::DeleteProject { .. } => "Delete",
            Self::ResetSession { .. } => "Reset",
            Self::Agent { verb, target, .. } => crate::agent_rows::confirm_label(*verb, target),
            Self::RemoveAutofix { .. } => "Remove",
        }
    }

    /// What goes with a project, for the dialog to list; `None` for every
    /// other action.
    #[must_use]
    pub fn project_contents(&self) -> Option<&super::ProjectContents> {
        match self {
            Self::DeleteProject { contents, .. } => Some(contents),
            Self::DeleteSession { .. }
            | Self::DeleteSessions { .. }
            | Self::ResetSession { .. }
            | Self::Agent { .. }
            | Self::RemoveAutofix { .. } => None,
        }
    }

    /// The one-line body naming the target the action applies to (spec
    /// `agentui` T-009: the dialog names the target as well as the action).
    #[must_use]
    pub fn body(&self) -> String {
        match self {
            Self::DeleteSession {
                title,
                children,
                worktree,
                ..
            } => {
                let with = match children {
                    0 => String::new(),
                    1 => " and 1 sub-session".to_string(),
                    n => format!(" and {n} sub-sessions"),
                };
                // The checkout is named whenever the session has one, so the
                // reader knows the dialog's worktree choice is about this
                // session's own directory and branch rather than a leftover.
                let kept = if worktree.is_some() {
                    "; its worktree and branch are kept unless chosen"
                } else {
                    ""
                };
                format!("{}{with}; cannot be undone{kept}", short_suffix(title, 40))
            }
            Self::DeleteSessions { session_ids, label } => format!(
                "{} session(s) in {} and their sub-sessions; cannot be undone",
                session_ids.len(),
                short_suffix(label, 30)
            ),
            Self::DeleteProject {
                name,
                contents,
                asks_sessions: true,
                ..
            } => {
                let name = short_suffix(name, 40);
                let all = match contents.jobs.len() {
                    0 => format!("{name} and all its sessions"),
                    1 => format!("{name}, all its sessions and its 1 scheduled job"),
                    n => format!("{name}, all its sessions and its {n} scheduled jobs"),
                };
                format!("{all} are deleted; cannot be undone. Its folder is kept")
            }
            Self::DeleteProject { name, contents, .. } => {
                let mut with = Vec::new();
                match contents.sessions().count() {
                    0 => {}
                    1 => with.push("its 1 session".to_string()),
                    n => with.push(format!("its {n} sessions")),
                }
                match contents.jobs.len() {
                    0 => {}
                    1 => with.push("its 1 scheduled job".to_string()),
                    n => with.push(format!("its {n} scheduled jobs")),
                }
                let with = if with.is_empty() {
                    String::new()
                } else {
                    format!(" with {}, which cannot be undone", with.join(" and "))
                };
                let name = short_suffix(name, 40);
                format!("{name} is removed from the list{with}. Its folder is kept")
            }
            Self::ResetSession {
                title, messages, ..
            } => {
                let count = match messages {
                    0 => "no stored messages".to_string(),
                    1 => "1 stored message".to_string(),
                    n => format!("{n} stored messages"),
                };
                format!(
                    "{} keeps its id and place; {count} are removed and cannot be recovered",
                    short_suffix(title, 40)
                )
            }
            Self::Agent { verb, target, .. } => crate::agent_rows::consequence(*verb, target),
            Self::RemoveAutofix { label, .. } => {
                format!("{label} is no longer watched or woken; the request itself is left open")
            }
        }
    }
}

/// State of the destructive row-action confirmation dialog (spec `agentui`
/// T-009). Reuses the shape of the queue-clear / memory-clear confirmations: a
/// selected option whose default is `No`, so a stray `Enter` cannot run the
/// action (FR-069).
#[derive(Debug, Clone)]
pub struct PendingRowAction {
    /// The action the dialog asks about; the `Yes` answer dispatches it.
    pub action: RowAction,
    /// Selected option index within the dialog:
    /// [`ROW_ACTION_CONFIRM_YES`] (`Yes`) or [`ROW_ACTION_CONFIRM_NO`] (`No`).
    pub selected: usize,
    /// Whether the dialog's worktree choice is ticked: a session delete then
    /// removes the session's checkout and its branch as well as the session.
    /// Off when the dialog opens, so the default leaves the worktree on disk,
    /// which is what the delete did before the choice existed.
    pub also_worktree: bool,
}

/// The request an Agent-ribbon **Merge it** press asks about
/// ([`crate::app::merge_it`]).
///
/// A merge lands a whole pull request on a shared branch, so the press asks
/// first. Reuses the shape of the queue-clear / memory-clear confirmations: a
/// selected option whose default is `No`, so a stray `Enter` merges nothing.
#[derive(Debug, Clone)]
pub struct PendingMergeIt {
    /// The session the press was made in: the forge's answer is applied there,
    /// and one that lands after the reader moved on is dropped.
    pub session_id: String,
    /// The request the dialog names - and the one the merge acts on, so what
    /// was confirmed is what merges even if the binding changed meanwhile.
    pub request: codemason_storage::SessionRequest,
    /// Selected option index within the dialog:
    /// [`MERGE_IT_CONFIRM_YES`] (`Merge`) or [`MERGE_IT_CONFIRM_NO`] (`Cancel`).
    pub selected: usize,
}

/// Pending rollback offer after a goal-driven loop terminated (FR-020, T-013).
///
/// Populated when [`Event::LoopChangeSummary`] arrives: the user is offered a
/// one-key rollback to the pre-loop workspace snapshot. `Enter` accepts
/// (restores the snapshot), `Esc` declines (changes are kept).
///
/// [`Event::LoopChangeSummary`]: codemason_types::event::Event::LoopChangeSummary
#[derive(Debug, Clone, Default)]
pub struct RollbackOfferState {
    /// Session whose loop terminated and whose capture is pending.
    pub session_id: String,
    /// Termination status label (mirrors `LoopTerminated`).
    pub status: String,
    /// Number of completed iterations.
    pub iterations: u64,
    /// Aggregate diffstat summary from the change summary.
    pub diffstat: String,
    /// Affected workspace paths (sorted, relative to the workspace root).
    pub files: Vec<String>,
    /// Those of `files` that something else than the loop has changed, or can
    /// have. With any, accepting asks once more.
    pub changed_while_paused: Vec<String>,
    /// The second question, once it is asked: whether `Overwrite` is selected.
    pub overwrite: Option<bool>,
}

/// State of the `/history` picker overlay.
#[derive(Debug, Clone)]
pub struct HistoryPickerState {
    /// A snapshot of the history entries, newest first.
    pub entries: Vec<String>,
    /// Currently highlighted row (0 = top = newest).
    pub selected: usize,
    /// Scroll offset for the list (rows from the top).
    pub scroll_offset: usize,
}

/// State of the `/theme` picker overlay.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ThemePickerState {
    /// What can be picked: `system`, then the catalog's theme names.
    pub entries: Vec<String>,
    /// Currently highlighted row; the window previews this theme.
    pub selected: usize,
    /// The selection to restore when the picker is cancelled.
    pub original: crate::theme_tokens::ThemeSelection,
}

/// State of the theme editor overlay, opened from a theme picker row.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ThemeEditorState {
    /// The name of the theme being edited.
    pub name: String,
    /// The theme as it was when the editor opened; Cancel keeps it.
    pub original: std::sync::Arc<crate::theme_tokens::ThemeTokens>,
    /// The edited theme; the window previews it while the editor is open.
    pub draft: crate::theme_tokens::ThemeTokens,
    /// The draft's contrast failures, recomputed after every edit.
    pub warnings: Vec<String>,
    /// Whether the theme is built in, so Reset to default applies.
    pub builtin: bool,
    /// Whether one Esc already warned about unsaved edits, so the next Esc
    /// discards them. Any further edit clears it.
    pub discard_armed: bool,
}

/// State of the `/config list` save-picker overlay.
///
/// Lists timestamped backup files discovered in the global config `saves/`
/// subdirectory. The user navigates with `Up`/`Down`, restores the highlighted
/// entry with `Enter`, or cancels with `Esc`.
#[derive(Debug, Clone)]
pub struct ConfigSavePickerState {
    /// Backup file paths discovered in the `saves/` directory, newest first.
    pub entries: Vec<std::path::PathBuf>,
    /// Currently highlighted row (0 = top = newest).
    pub selected: usize,
    /// Scroll offset for the list (rows from the top).
    pub scroll_offset: usize,
    /// Resolved global config directory (for the title display and restore target).
    pub config_dir: std::path::PathBuf,
}

/// An entry in the `@` file reference autocomplete menu.
#[derive(Debug, Clone)]
pub struct FileMenuEntry {
    /// Display string shown in the menu.
    pub display: String,
    /// Relative path to the file or directory.
    pub path: std::path::PathBuf,
    /// Whether this entry is a directory.
    pub is_dir: bool,
}

/// The `@` picker row that leaves the folder it is browsing and searches the
/// whole project tree again.
///
/// It is offered only inside a folder: the browser's root is the project
/// itself, where a typed query already searches every folder.
pub const BACK_TO_FUZZY: &str = "<back to fuzzy>";

/// What a folder held when a person entered it in the `@` browser.
#[derive(Debug, Clone)]
pub(super) struct FileListing {
    /// The folder, absolute.
    pub(super) directory: std::path::PathBuf,
    /// Its entries by name, the hidden ones included; `None` when it could not
    /// be found.
    pub(super) entries: Option<Vec<FileMenuEntry>>,
}

/// State of the `@` file reference autocomplete menu.
#[derive(Debug, Clone)]
pub struct FileMenuState {
    /// Entries that match the current query.
    pub matches: Vec<FileMenuEntry>,
    /// Currently highlighted index within `matches`.
    pub selected: usize,
    /// Scroll offset for long result lists.
    pub scroll_offset: usize,
    /// The query text typed after `@` (e.g. `"main"` for `@main`).
    pub query: String,
    /// If set, the menu is currently showing the contents of this directory
    /// (relative to the project root). `None` means fuzzy/global mode, which
    /// is also what the root of the browser is: a query typed there searches
    /// the whole tree rather than filtering one folder.
    pub current_dir: Option<std::path::PathBuf>,
}

/// Identifies which pane a scrollbar drag is acting on.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ScrollbarDragPane {
    /// Dragging the messages pane scrollbar.
    Messages,
    /// Dragging the log pane scrollbar.
    Log,
    /// Dragging the Tasks pane scrollbar.
    Tasks,
    /// Dragging the Memory pane scrollbar.
    Memory,
    /// Dragging the Context pane scrollbar.
    ContextPanel,
}

/// Identifies which pane a text selection lives in.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SelectionPane {
    /// Selection in the messages pane.
    Messages,
    /// Selection in the log pane.
    Log,
    /// Selection in the Tasks pane.
    Tasks,
    /// Selection in the Memory pane.
    Memory,
    /// Selection in the Context panel.
    ContextPanel,
    /// Selection in the chat-screen input widget.
    Input,
}

/// A mouse-driven text selection within a pane.
#[derive(Debug, Clone)]
pub struct TextSelection {
    /// Which pane the selection is in.
    pub pane: SelectionPane,
    /// Anchor point (where the mouse was first pressed), screen coordinates.
    pub anchor: (u16, u16),
    /// Current endpoint (where the mouse is now), screen coordinates.
    pub endpoint: (u16, u16),
}

impl TextSelection {
    /// Return `(start, end)` with start <= end in row-major order.
    ///
    /// # Examples
    ///
    /// ```rust
    /// use codemason_app_core::app::{TextSelection, SelectionPane};
    ///
    /// let sel = TextSelection {
    ///     pane: SelectionPane::Messages,
    ///     anchor: (10, 5),
    ///     endpoint: (3, 2),
    /// };
    /// let ((start_col, start_row), (end_col, end_row)) = sel.normalized();
    /// assert_eq!((start_col, start_row), (3, 2));
    /// assert_eq!((end_col, end_row), (10, 5));
    /// ```
    pub fn normalized(&self) -> ((u16, u16), (u16, u16)) {
        if self.anchor.1 < self.endpoint.1
            || (self.anchor.1 == self.endpoint.1 && self.anchor.0 <= self.endpoint.0)
        {
            (self.anchor, self.endpoint)
        } else {
            (self.endpoint, self.anchor)
        }
    }
}

/// Which action the context menu item represents.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ContextAction {
    /// Copy selected text then delete it from the input.
    Cut,
    /// Copy selected text to the clipboard.
    Copy,
    /// Insert clipboard text at the current input cursor.
    Paste,
    /// Copy the right-clicked message's source (its Markdown).
    CopyMarkdown,
    /// Quote the right-clicked message into the prompt.
    QuoteReply,
}

/// State for the right-click context menu.
#[derive(Debug, Clone)]
pub struct ContextMenuState {
    /// Screen column where the menu top-left should appear.
    pub x: u16,
    /// Screen row where the menu top-left should appear.
    pub y: u16,
    /// The pane that was right-clicked.
    pub pane: SelectionPane,
    /// Currently highlighted item index.
    pub selected: usize,
    /// Items available in this context (enabled/disabled).
    pub items: Vec<(ContextAction, bool)>,
}

/// Target represented by the output overlay.
#[derive(Debug, Clone)]
pub enum OutputViewTarget {
    /// Show output for a team member (with optional linked session).
    TeamMember {
        /// Team name used in log prefixes.
        team_name: String,
        /// Teammate id (e.g. `tm-001`).
        agent_id: String,
        /// Human-friendly teammate name.
        teammate_name: String,
        /// Optional linked session id.
        session_id: Option<String>,
    },
}

/// Cached rendered lines for the output-view overlay (mirrors
/// [`MessageLineGroup`] / [`LogLineGroup`]).
///
/// Holds the pre-wrapped rows at the cached terminal width for the current
/// target.  The scroll geometry and visible-window slice both come from
/// `wrapped_lines`, so the coordinate systems cannot diverge and
/// whitespace-only rows do not gain phantom rows.  The un-wrapped source lines
/// are not retained (PERF-048): the viewers render one copy of their lines.
#[derive(Clone, Default)]
pub struct OutputViewLineCache {
    /// Pre-wrapped styled lines at the cached width (one per display row).
    pub wrapped_lines: Vec<StyledLine>,
    /// Word-wrapped plain-text content lines (for text-selection copy).
    pub content_lines: Vec<String>,
    /// Number of wrapped lines the target occupies at the cached width.
    pub wrapped_count: u16,
    /// Terminal inner width when `wrapped_lines` was last computed.
    pub cache_width: u16,
    /// Generation key of the source data used to build `wrapped_lines`.
    pub source_generation: u64,
}

/// PERF-046: cached wrapped rows and cursor position for the chat input.
///
/// The input area re-wrapped the whole buffer and re-measured the cursor on
/// every frame, even when nothing changed.  The wrapped rows and the cursor's
/// display position depend only on `(input text, keyboard selection, inner
/// width)` / `(input text, cursor, inner width)`, so they are rebuilt only when
/// one of those inputs changes and reused verbatim otherwise.
#[derive(Clone, Default)]
pub struct InputRenderCache {
    /// Input text the cached rows were built from.
    pub key: String,
    /// Character cursor offset the cached cursor position was measured at.
    pub cursor: usize,
    /// Keyboard-selection range the cached rows were built with.
    pub selection: Option<(usize, usize)>,
    /// Input-queue length the cached rows were built for (spec `inputqueue`).
    ///
    /// The prompt gains a two-digit queue counter when the queue is non-empty,
    /// so the cached rows, height, and cursor position depend on the queue
    /// length and must be rebuilt whenever it changes (FR-008, NFR-002).
    pub queue_len: usize,
    /// Inner width the cached rows were wrapped at.
    pub width: u16,
    /// Wrapped styled rows (one per display row).
    pub lines: Vec<StyledLine>,
    /// Height the input widget occupies at the cached width (rows + borders).
    pub height: u16,
    /// Cursor position (display row, column) inside the wrapped rows.
    pub cursor_pos: (usize, usize),
}

/// One team's section of the Teams pane.
#[derive(Debug, Clone)]
pub struct TeamSection {
    /// The team's name.
    pub name: String,
    /// The lead session's id, for the lead row.
    pub lead_session_id: String,
    /// The team's teammates, in roster order.
    pub members: Vec<codemason_agent::team::TeamMember>,
}

/// State for the scrollable output overlay panel.
#[derive(Clone)]
pub struct OutputViewState {
    /// Selected output target.
    pub target: OutputViewTarget,
    /// Vertical scroll offset from bottom (0 = newest content at bottom).
    pub scroll_offset: u16,
    /// Maximum scroll value computed during render.
    pub max_scroll: u16,
    /// Cached rendered / wrapped lines for this view.
    pub line_cache: OutputViewLineCache,
}

impl OutputViewState {
    /// Scroll the view by `delta` lines. Positive deltas move toward older
    /// content (increase offset), negative deltas move toward newer content.
    pub fn scroll_by(&mut self, delta: i16) {
        if delta >= 0 {
            self.scroll_offset = (self.scroll_offset + delta as u16).min(self.max_scroll);
        } else {
            self.scroll_offset = self.scroll_offset.saturating_sub((-delta) as u16);
        }
    }

    /// Jump to the oldest (top) content.
    pub fn jump_start(&mut self) {
        self.scroll_offset = self.max_scroll;
    }

    /// Jump to the newest (bottom) content.
    pub fn jump_end(&mut self) {
        self.scroll_offset = 0;
    }
}

/// State for the interactive `/mcp discover` dialog.
///
/// Shown as an overlay that lists discovered MCP servers under a block cursor.
/// `Up`/`Down` move the cursor (the list scrolls to keep it visible), `Space`
/// toggles the highlighted server's enabled state, and `Esc` dismisses the
/// dialog.
#[derive(Debug, Clone)]
pub struct McpDiscoverState {
    /// Servers found during discovery.
    pub servers: Vec<DiscoveredMcpServer>,
    /// Whether each server is currently enabled, parallel to `servers`.
    /// Snapshotted when the dialog opens and refreshed for a row after a toggle
    /// so the render pass never reads config or the ledger from disk.
    pub enabled: Vec<bool>,
    /// Currently highlighted row (0 = top of the list).
    pub selected: usize,
    /// Index of the first visible row. Re-clamped by the render pass so the
    /// block cursor is always on screen.
    pub scroll_offset: usize,
    /// Feedback message shown after a toggle action or on error.
    pub feedback: Option<String>,
}

/// Whether a discovered MCP server is currently enabled, combining its
/// `codemason.json` entry (if any) with the global enable ledger.
///
/// A server with no `codemason.json` entry is not enabled: discovery only proposes
/// it, and it must be added (which the `/mcp discover` dialog does on toggle)
/// before it can start. An entry with `disabled: true` is never enabled, however
/// the ledger reads, matching `codemason_agent::mcp::is_server_enabled`.
#[must_use]
pub fn discovered_mcp_enabled<S: std::hash::BuildHasher>(
    server_id: &str,
    configured: &std::collections::HashMap<String, codemason_agent::McpServerConfig, S>,
    ledger: &codemason_agent::mcp::McpEnableLedger,
) -> bool {
    // A server absent from the `codemason.json` `mcp` section is either a bridged one
    // (its definition belongs to a plugin or a connector, so it is enabled unless
    // the ledger records a disable) or a discovery the user has not adopted yet.
    // Only the dialog's own enabled vector distinguishes the two, so the caller
    // resolves the ambiguity; here an absent entry follows the ledger, which
    // counts an absent row as enabled.
    match configured.get(server_id) {
        Some(cfg) => !cfg.disabled && ledger.is_enabled(server_id),
        None => ledger.is_enabled(server_id),
    }
}

/// State for the interactive `/plugins list` dialog (spec `plugins` FR-009).
///
/// Shown as an overlay with the plugin table pinned at the top (a fixed column
/// heading above a scrollable list under a block cursor) and the capability
/// blocks - contributions, unsupported capabilities, errors, and summary -
/// listed at the end of the same scrollable body. `Up`/`Down` move the cursor
/// (the list scrolls to keep it visible) and `Esc` dismisses the dialog.
#[derive(Debug, Clone)]
pub struct PluginsListState {
    /// The pre-formatted view from [`codemason_plugins::PluginListView`]: the pinned
    /// table header/separator plus the scrollable body lines.
    pub view: codemason_plugins::PluginListView,
    /// The pinned table header line (dark-on-light), or `None` when nothing was
    /// discovered and only the notice body is shown.
    pub heading: Option<String>,
    /// Currently highlighted row (0 = first body line).
    pub selected: usize,
    /// Index of the first visible body line. Re-clamped by the render pass so the
    /// block cursor is always on screen.
    pub scroll_offset: usize,
    /// Whether the per-plugin telemetry block was requested (`--verbose`), kept
    /// so a toggle-triggered refresh re-renders with the same detail level.
    pub verbose: bool,
    /// Feedback message shown after a toggle (enable/disable) action or on error.
    pub feedback: Option<String>,
}

/// State for the interactive `/plugins list` dialog, built from a discovered view.
///
/// `workdir` is the project directory the plugin store is resolved against;
/// `verbose` selects the per-plugin telemetry block (FR-022); `mcp_tool_counts`
/// supplies the live per-server MCP tool counts (FR-030), an empty map leaving
/// every count `?`.
#[must_use]
pub fn plugins_list_state(
    workdir: &std::path::Path,
    verbose: bool,
    mcp_tool_counts: &std::collections::BTreeMap<String, usize>,
) -> PluginsListState {
    let view = codemason_plugins::run_plugin_list_view(workdir, verbose, mcp_tool_counts);
    let heading = view.header.clone();
    PluginsListState {
        view,
        heading,
        selected: 0,
        scroll_offset: 0,
        verbose,
        feedback: None,
    }
}

/// A question waiting for the user's answer: its prompt, options and the
/// default option.
///
#[derive(Debug, Clone)]
pub struct QuestionRequest {
    /// Unique id for this question request.
    pub id: String,
    /// Session the question belongs to.
    pub session_id: String,
    /// Prompt shown to the user.
    pub question: String,
    /// Optional multiple-choice options.
    pub options: Vec<String>,
    /// Zero-based index of the option pre-selected in the dialog and used
    /// automatically if the user does not answer before the timeout. `None`
    /// for a free-text question, which has no options to choose from.
    pub default_index: Option<usize>,
    /// Absolute wall-clock deadline (Unix milliseconds) at which the question
    /// settles on its own; `None` when it is untimed.
    ///
    /// **The deadline rule (spec `userquestion` FR-019, FR-031):** every
    /// question that reaches a frontend through
    /// [`App::handle_event`](super::App::handle_event) - option or free text,
    /// ordinary ask or a masked askpass prompt - is timed.
    /// `on_question_requested` stamps every arriving question with
    /// `now + QUESTION_TIMEOUT_SECS`, so a waiting tool call can never block
    /// forever. What a due question settles to depends on what it can be
    /// answered with, not on whether it was timed: one carrying options
    /// answers its resolved default (FR-014), one with no options has no
    /// default and publishes the dismissal marker instead (FR-028), so both
    /// kinds unblock their caller.
    ///
    /// `None` therefore means "this request was built without a deadline",
    /// which is only what a test or a frontend constructing a
    /// [`QuestionRequest`] directly does; it is not a rule any question kind
    /// follows. A `None` request is swept by nothing and stays pending until
    /// it is answered or dismissed.
    pub expire_at_ms: Option<u64>,
    /// Whether the typed answer is a credential (the sudo askpass password).
    ///
    /// When set, the free-text dialog renders each character as `*`, exactly as
    /// the provider API-key field already does, so a password is not painted in
    /// clear text (audit high finding).
    pub secret: bool,
}

impl QuestionRequest {
    /// The option index the widget should pre-select and the timeout should
    /// answer with.
    ///
    /// The single source of truth for the resolved default (spec
    /// `userquestion` FR-024): an index the request named (clamped into range),
    /// otherwise the first option whose text says `recommended` (not negated, as
    /// `not recommended` is), otherwise the first option. The widget's
    /// highlight, its `(default)` marker, its
    /// countdown target, the timeout answer and the seeded selection all read
    /// this value, so they cannot disagree.
    ///
    /// The recommended rule lives in [`codemason_types::question`] rather than
    /// here because the tool that publishes a question resolves an explicitly
    /// *named* default by name before it ever reaches the model; a request that
    /// arrives through another path (a remote backend, a research
    /// clarification) names no explicit default at all and still gets the
    /// marker.
    #[must_use]
    pub fn resolved_default_index(&self) -> usize {
        resolve_default_option_index(self.options.as_slice(), self.default_index).unwrap_or(0)
    }
}

/// How long a question's widget must have been on screen before its answer and
/// dismiss controls enable (spec `userquestion` FR-018).
///
/// It is the permission delay, for the same reason: longer than a double-click
/// or a key repeat, shorter than reading a question. The delay lives on each
/// pending question ([`PendingQuestion::mark_shown`] starts it and
/// [`PendingQuestion::answerable_at`] reads it), so nothing outside the
/// question has to track which one is "the front".
pub const QUESTION_ANSWER_DELAY: std::time::Duration = super::session_ops::PERMISSION_ANSWER_DELAY;

/// One outstanding question, with the answer state that belongs to it alone
/// (spec `userquestion` FR-003).
///
/// Each entry owns its own draft answer, its own selected option index and its
/// own first-shown instant, so two pending questions in one session can never
/// read each other's selection, draft or answer-delay guard. The request
/// itself (id, session, question text, options, deadline, secret flag) is
/// carried unchanged in [`request`](Self::request).
#[derive(Debug, Clone)]
pub struct PendingQuestion {
    /// The request as the agent published it.
    pub request: QuestionRequest,
    /// Text the user has typed for a question with no options.
    pub draft: String,
    /// Index of the highlighted option, for a question with options. Starts at
    /// the request's resolved default.
    pub selected_index: usize,
    /// When this question's widget was first drawn, for its answer delay
    /// (FR-018). `None` until a frontend draws it.
    pub shown_at: Option<std::time::Instant>,
    /// Where in the transcript the question was asked (FR-013): the id of the
    /// session's last message when the request arrived, or `None` when the
    /// transcript was empty then.
    ///
    /// A frontend draws the widget directly after that message, so the
    /// transcript that follows the call the question belongs to is drawn below
    /// the widget instead of above it. The anchor is a message id rather than a
    /// position because messages are evicted from the front of a long session
    /// and a position would then point at the wrong message; a question whose
    /// anchor message is gone is drawn at the top of the transcript. Set with
    /// [`PendingQuestion::anchored`].
    pub anchor: Option<String>,
}

impl PendingQuestion {
    /// A freshly arrived question: no draft typed, the resolved default
    /// highlighted, and a not-yet-started answer delay.
    ///
    /// The answer delay starts when the widget is first drawn
    /// ([`PendingQuestion::mark_shown`]), never on arrival: a question that has
    /// been pending for a while but only now became visible must stay
    /// unanswerable for its own first `QUESTION_ANSWER_DELAY` (FR-018).
    ///
    /// # Arguments
    ///
    /// * `request` - the request the agent published.
    ///
    /// # Returns
    ///
    /// The pending entry for that request.
    #[must_use]
    pub fn new(request: QuestionRequest) -> Self {
        let selected_index = request.resolved_default_index();
        Self {
            request,
            draft: String::new(),
            selected_index,
            shown_at: None,
            anchor: None,
        }
    }

    /// Anchor this question to the transcript message it was asked after
    /// (FR-013), so a frontend draws its widget at the point of the
    /// `AskUserQuestion` call rather than at the end of the transcript.
    ///
    /// The first anchor wins: a question is asked once, and re-anchoring it to
    /// whatever message happens to be last on a later frame would drift the
    /// widget down the transcript as the reply streams.
    ///
    /// # Arguments
    ///
    /// * `message_id` - the id of the asking session's last message, or `None`
    ///   when its transcript was empty.
    ///
    /// # Returns
    ///
    /// This entry, for use at the construction site.
    #[must_use]
    pub fn anchored(mut self, message_id: Option<String>) -> Self {
        if self.anchor.is_none() {
            self.anchor = message_id;
        }
        self
    }

    /// Start this question's answer delay, unless it already started.
    ///
    /// The first stamp wins, so redrawing the widget every frame does not keep
    /// pushing the delay out (FR-018). The stamp is this question's own, so one
    /// question's delay never touches another's (FR-003).
    ///
    /// # Arguments
    ///
    /// * `now` - the instant the widget is being drawn.
    pub fn mark_shown(&mut self, now: std::time::Instant) {
        if self.shown_at.is_none() {
            self.shown_at = Some(now);
        }
    }

    /// The request id this entry answers.
    ///
    /// # Returns
    ///
    /// The id the matching `Event::QuestionAnswered` must carry.
    #[must_use]
    pub fn id(&self) -> &str {
        &self.request.id
    }

    /// The option index a timeout answers with, clamped to the current option
    /// count.
    ///
    /// # Returns
    ///
    /// The entry's own selection clamped into range, so a shrunken option list
    /// can never be indexed out of bounds.
    #[must_use]
    pub fn clamped_selection(&self) -> Option<usize> {
        if self.request.options.is_empty() {
            None
        } else {
            Some(self.selected_index.min(self.request.options.len() - 1))
        }
    }

    /// Whether this question's controls may answer it at `now`: its widget has
    /// been on screen for [`QUESTION_ANSWER_DELAY`], so a keystroke or click
    /// aimed at a question that has just settled cannot answer this one before
    /// the user saw it (FR-018).
    ///
    /// A question no frontend has drawn yet is not answerable: its delay has
    /// not started.
    ///
    /// # Arguments
    ///
    /// * `now` - the instant to compare its first-shown stamp against.
    ///
    /// # Returns
    ///
    /// `true` when this question's own answer delay has passed.
    #[must_use]
    pub fn answerable_at(&self, now: std::time::Instant) -> bool {
        self.shown_at
            .is_some_and(|shown| now.saturating_duration_since(shown) >= QUESTION_ANSWER_DELAY)
    }
}

/// How a question stopped being pending (spec `userquestion` FR-005).
///
/// The settled record names the outcome so a reader can tell an answer the
/// user chose from one the countdown sent ("timed out") or a dismissal.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum QuestionOutcome {
    /// The user answered it, by picking an option or typing a reply.
    Answered,
    /// The user dismissed it with the Dismiss control or `Esc`.
    Dismissed,
    /// Its deadline passed, so it settled on its own (FR-019).
    TimedOut,
}

impl QuestionOutcome {
    /// The lowercase word the settled record shows for this outcome.
    ///
    /// # Returns
    ///
    /// `"answered"`, `"dismissed"` or `"timed out"`.
    #[must_use]
    pub fn label(self) -> &'static str {
        match self {
            Self::Answered => "answered",
            Self::Dismissed => "dismissed",
            Self::TimedOut => "timed out",
        }
    }
}

/// One question that is no longer pending, kept so its transcript block stays
/// readable after it settles (spec `userquestion` FR-005, FR-030).
///
/// A settled record is non-interactive: it carries what was asked, the answer
/// that was sent and how the question ended, for a renderer to draw as a
/// compact card. It holds no draft or selection, because nothing about it can
/// be answered any more.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SettledQuestion {
    /// The request id that settled, so a renderer holding a stale request can
    /// find the record that replaced it (FR-030).
    pub request_id: String,
    /// The question text as the agent asked it.
    pub question: String,
    /// The answer that was published. Empty for a secret question, whose text
    /// is deliberately not recorded (FR-021).
    pub response: String,
    /// How the question ended.
    pub outcome: QuestionOutcome,
    /// Whether the answer was a credential, so a renderer shows only that the
    /// question was answered rather than the text (FR-021).
    pub secret: bool,
    /// The transcript message the record replaces the widget after (FR-013):
    /// the pending entry's [`PendingQuestion::anchor`], carried across so a
    /// record is drawn where its widget was rather than at the end of the
    /// transcript.
    pub anchor: Option<String>,
}

impl SettledQuestion {
    /// Build the settled record for a question that has just left the pending
    /// list.
    ///
    /// # Arguments
    ///
    /// * `question` - the pending entry that settled; its id, text and secret
    ///   flag are copied into the record.
    /// * `response` - the answer that was published for it.
    /// * `outcome` - how it ended.
    ///
    /// # Returns
    ///
    /// The record to keep in `SessionView::settled_questions`. A secret
    /// question's answer text is not recorded, so a password never reaches the
    /// transcript (FR-021).
    #[must_use]
    pub fn new(question: &PendingQuestion, response: String, outcome: QuestionOutcome) -> Self {
        let secret = question.request.secret;
        Self {
            request_id: question.request.id.clone(),
            question: question.request.question.clone(),
            response: if secret { String::new() } else { response },
            outcome,
            secret,
            anchor: question.anchor.clone(),
        }
    }
}

/// The most settled question records one session keeps.
///
/// A settled record exists so a reader can look back at what was asked and
/// answered (FR-005), not as history: the cap bounds what one long session's
/// transcript can hold, and the oldest record is dropped first.
pub const SETTLED_QUESTIONS_MAX: usize = 32;

/// What the reader decided about a plan that was awaiting review.
///
/// A plan offered while a turn ends is the one block the reader has to act on,
/// so its decision is a small closed set rather than a pair of booleans: the
/// transcript widget offers each of these as one action, and the record that
/// replaces the widget names the one taken.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum PlanDecision {
    /// Discard the plan and have the plan agent revise it.
    Reject,
    /// Accept the plan and return to the ordinary agent, which keeps the plan
    /// in its context but starts no work.
    Approve,
    /// Accept the plan and dispatch an implementation turn at once.
    Implement,
    /// Accept the plan and hand its execution to a swarm.
    ImplementWithSwarm,
}

impl PlanDecision {
    /// The words the settled record shows for this decision.
    ///
    /// # Returns
    ///
    /// `"Rejected"`, `"Approved"`, `"Implement"` or `"Implement with a swarm"`.
    #[must_use]
    pub fn label(self) -> &'static str {
        match self {
            Self::Reject => "Rejected",
            Self::Approve => "Approved",
            Self::Implement => "Implement",
            Self::ImplementWithSwarm => "Implement with a swarm",
        }
    }

    /// Whether this decision accepts the plan, so the agent is restored rather
    /// than re-delegated for revision.
    ///
    /// # Returns
    ///
    /// `false` for [`Self::Reject`], `true` for every other decision.
    #[must_use]
    pub fn accepts(self) -> bool {
        !matches!(self, Self::Reject)
    }
}

/// One plan whose review has finished, kept so its transcript record stays
/// readable after the widget is gone.
///
/// A settled plan carries only the decision and where the record belongs: the
/// plan text is already in the transcript message the widget was anchored
/// after, so repeating it would draw the plan twice.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SettledPlan {
    /// The decision the reader took.
    pub decision: PlanDecision,
    /// The transcript message the widget was drawn after, so the record
    /// replaces the widget in place rather than moving to the end of the
    /// transcript.
    pub anchor: Option<String>,
}

/// The most settled plan records one session keeps.
///
/// A settled plan is a look-back card, not history: the cap bounds what one
/// long session's transcript can hold, and the oldest record is dropped first.
pub const SETTLED_PLANS_MAX: usize = 8;

/// Resolve a default option index against `option_count` alone.
///
/// `default_index` when in range, otherwise the last option; `0` when there
/// is no default or no options.
/// For a caller that holds the options themselves, use
/// [`QuestionRequest::resolved_default_index`] instead: this form cannot see an
/// option's text, so it cannot apply the `recommended` rule (spec `userquestion`
/// FR-024).
///
/// Delegates to [`codemason_types::question::clamp_option_index`], the one
/// implementation of the clamp, so a request that names an out-of-range index
/// resolves the same way here and in the shared default rule.
#[must_use]
pub fn resolve_default_index(option_count: usize, default_index: Option<usize>) -> usize {
    clamp_option_index(option_count, default_index)
}

/// Who wrote a message sent as a user turn, which decides how much of the
/// typed-input path it goes through.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub enum MessageOrigin {
    /// Typed by the user: `@` references are expanded, the text joins the
    /// input history, and a focused sub-agent or teammate receives it.
    #[default]
    User,
    /// An Auto-fix wake-up. Its text quotes review comments and CI logs
    /// written outside the project, so it is sent verbatim: an `@path` or
    /// `@https://...` in a reviewer's comment must never read a local file or
    /// fetch a URL into the prompt, and the prompt is neither the user's
    /// history nor addressed to whichever sub-agent happens to be focused.
    Autofix,
    /// A turn this app dispatched on the reader's behalf from the plan-review
    /// widget (`Implement`, `Implement with a swarm`). Its text is fixed by the
    /// app rather than typed, so it is not the user's history and cannot be a
    /// slash command.
    Plan,
    /// A turn this app dispatched from the Agent ribbon's **Wrap it** entry:
    /// commit, push, open the request, turn Auto-fix on. Its text is fixed by
    /// the app rather than typed, so it is not the user's history and cannot be
    /// a slash command.
    WrapIt,
    /// A turn this app dispatched from the Agent ribbon's **Merge it** entry:
    /// merge the request the session is bound to. Its text is fixed by the app
    /// rather than typed, so it is not the user's history and cannot be a slash
    /// command.
    MergeIt,
    /// A turn this app dispatched from the Agent ribbon's **Check it** entry:
    /// check the request the session is bound to. Its text is fixed by the app
    /// rather than typed, so it is not the user's history and cannot be a slash
    /// command.
    CheckIt,
}

/// One queued user message: the text plus any image attachments staged when the
/// message was submitted (spec `inputqueue` FR-001).
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct QueuedInput {
    /// The message text as typed by the user.
    pub text: String,
    /// Image files staged as attachments at submission time (may be empty).
    pub image_paths: Vec<std::path::PathBuf>,
    /// Who wrote it; see [`MessageOrigin`].
    pub origin: MessageOrigin,
}

/// What `App::dispatch_fixed_turn` did with an instruction the app wrote
/// rather than the reader.
///
/// A caller whose own report claims a turn is under way reads this instead of
/// assuming one started: a full queue starts nothing and queues nothing, so an
/// unconditional "on it" would describe work that never began.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum FixedTurnOutcome {
    /// A turn was started and owns the boundary.
    Dispatched,
    /// It was queued behind the running turn, and runs when that turn ends.
    Queued,
    /// The queue was full: nothing was started and nothing was queued.
    QueueFull,
}

/// The outcome of one off-loop `ENTER` install from the plugin-store browser
/// (spec `pluginstores` T-009; FR-006, FR-011, FR-014, FR-025, FR-026).
///
/// The spawned install worker runs `codemason_plugins::add(force = false)` off the
/// event loop and turns its result into this value, which the UI thread drains
/// in [`App::poll_plugin_store_install_result`]. Carrying the finished report
/// text (rather than the raw `AddOutcome`) keeps every field `Send`, so the
/// result crosses the worker boundary without the parsed manifest, and lets the
/// poll touch the message window and the panel without re-rendering the report.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PluginStoreInstallResult {
    /// The session the install was started in; `None` when it had no id.
    pub origin_session: Option<String>,
    /// The store the install was launched from (FR-007).
    pub kind: StoreKind,
    /// The plugin id the install committed (success) or was requested for
    /// (failure).
    pub id: String,
    /// Short panel-footer notice: `installed <id>` or `install failed: <cause>`
    /// (FR-006, FR-025).
    pub notice: String,
    /// The full message-window report: the success report naming the installed
    /// id and dialect (FR-006), or the `[err]` report naming the cause (FR-025).
    pub report: String,
    /// Whether the install committed, so the poll re-derives the installed set
    /// and the row re-colours (FR-011).
    pub succeeded: bool,
}

/// The outcome of one off-loop `ENTER` install from the connector-catalogue
/// browser.
///
/// The spawned install worker runs `codemason_connectors::add` off the event loop
/// and turns its result into this value, which the UI thread drains in
/// [`App::poll_connector_catalogue_install_result`]. Carrying the finished report
/// text (rather than the raw outcome) keeps every field `Send`, so the result
/// crosses the worker boundary without the installed descriptor.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ConnectorCatalogueInstallResult {
    /// The session the install was started in; `None` when it had no id.
    pub origin_session: Option<String>,
    /// The connector id the install committed (success) or was requested for
    /// (failure).
    pub id: String,
    /// Short panel-footer notice: `installed <id>` or `install failed: <cause>`.
    pub notice: String,
    /// The full message-window report.
    pub report: String,
    /// Whether the install committed, so the poll re-derives the installed set
    /// and the row re-colours.
    pub succeeded: bool,
}

/// Which TUI surface asked for a sub-agent launch (spec `agentssetup` D3).
///
/// Carried on a [`SubagentLaunch`] so one shared launch helper can report an
/// outcome in the words of the surface that requested it, without each surface
/// growing its own state machine.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum LaunchOrigin {
    /// The `/spawn` slash command (a detached fire-and-forget launch).
    SpawnCommand,
}

impl LaunchOrigin {
    /// The label this origin's reports are prefixed with.
    #[must_use]
    pub fn label(self) -> &'static str {
        match self {
            Self::SpawnCommand => "/spawn",
        }
    }
}

/// One in-flight sub-agent launch queued on the shared launch set
/// (spec `agentssetup` D3).
///
/// The launch is registered by `App::begin_subagent_launch`, which puts it on
/// [`App::subagent_launches`] and returns its id; the outcome lands in
/// [`App::subagent_launch_results`] under the same id and the next
/// [`App::poll_subagent_launch_results`] drains it. Ids are monotonic per
/// process, so a result can never be matched to the wrong request.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SubagentLaunch {
    /// Monotonic id correlating this request with its result.
    pub id: u64,
    /// The surface that requested the launch.
    pub origin: LaunchOrigin,
    /// The session that asked, which gets the outcome; `None` when it had no
    /// id.
    pub origin_session: Option<String>,
    /// The agent name requested (reported back in the outcome).
    pub agent: String,
}

/// The terminal outcome of one [`SubagentLaunch`] (spec `agentssetup` D3).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SubagentLaunchOutcome {
    /// The request this outcome answers.
    pub launch: SubagentLaunch,
    /// The registered task id on success, or the failure message.
    pub outcome: Result<String, String>,
}

/// Which of the plugin-store panel's three panes holds keyboard focus
/// (spec `pluginstores` FR-052).
///
/// The panel has a result list and a left column split vertically into the
/// category navigator (top) and the marketplace navigator (bottom). `Tab`/`BackTab`
/// cycle through the three panes in this order; `Up`/`Down` and `Enter` route to
/// whichever pane is focused, and the dialog's Clear button resets both navigators
/// to `ALL` whatever pane holds focus.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum StorePane {
    /// The result list; the initial focus.
    #[default]
    Results,
    /// The category navigator in the upper half of the left column.
    Categories,
    /// The marketplace navigator in the lower half of the left column.
    Marketplaces,
}

impl StorePane {
    /// The next pane in the `Tab` cycle (`Results` -> `Categories` ->
    /// `Marketplaces` -> `Results`).
    #[must_use]
    pub const fn next(self) -> Self {
        match self {
            Self::Results => Self::Categories,
            Self::Categories => Self::Marketplaces,
            Self::Marketplaces => Self::Results,
        }
    }

    /// The previous pane in the `BackTab` cycle (the reverse of [`Self::next`]).
    #[must_use]
    pub const fn previous(self) -> Self {
        match self {
            Self::Results => Self::Marketplaces,
            Self::Categories => Self::Results,
            Self::Marketplaces => Self::Categories,
        }
    }
}

/// The `Installed` pseudo-category row of the plugin-store category navigator
/// (spec `pluginstores` FR-054).
///
/// It is not a store category: selecting it filters the result list to the
/// plugins already present in the store scan
/// ([`PluginStoreBrowser::installed`]) rather than matching an entry's declared
/// `category` field, so a plugin that declares no category at all still appears
/// under it. The row is pinned directly after the `ALL` sentinel (navigator row
/// one) so the installed plugins are always one keypress away, and the name is
/// reserved: an entry whose declared `category` is this label never forms a
/// second row.
pub const INSTALLED_CATEGORY: &str = "Installed";

/// The load state of a plugin-store browser (spec `pluginstores` T-004;
/// FR-013, FR-016, FR-017).
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum PluginStoreStatus {
    /// The store index is being fetched; the panel renders a loading row.
    Loading,
    /// The index loaded and carries at least one entry.
    Ready,
    /// The index loaded but carries no entries.
    Empty,
    /// The fetch failed; the detail is rendered inline (FR-013).
    Failed(String),
}

/// Browser state for one plugin store (spec `pluginstores` T-004; FR-002,
/// FR-003, FR-007, FR-009, FR-015, FR-020).
///
/// One browser backs both `/plugins codex` and `/plugins claude` (A2); it holds
/// the fetched entry list, the current search query, the filtered index set,
/// the block-cursor position, the fetch status, the malformed-entry count, and
/// the derived installed-plugin id set. It performs no I/O itself: the off-loop
/// fetch (T-008) fills it through [`PluginStoreBrowser::set_index`] and
/// [`PluginStoreBrowser::set_failed`],
/// and the store scan (T-007) fills the installed set through
/// [`PluginStoreBrowser::set_installed`].
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PluginStoreBrowser {
    /// Which store this browser is showing (FR-001).
    pub kind: StoreKind,
    /// Plugin ids present in the store scan when this browser last refreshed
    /// (FR-005, A5). Derived from the store, never persisted here; the renderer
    /// paints a row in the installed colour, with an `[installed]` marker, when
    /// its id is in this set.
    pub installed: BTreeSet<String>,
    /// The current search query (FR-008, FR-009).
    pub query: String,
    /// Where the search field's caret sits in [`Self::query`], in characters
    /// from the start.
    ///
    /// The query is edited by the key router rather than by an `egui::TextEdit`
    /// (so the same keys reach it in the GUI, in `cdmn run` and in a test), so
    /// the field has no caret of its own: this is the caret `Left`/`Right`/
    /// `Home`/`End` move, `Delete` removes under and a mouse press places (see
    /// [`Self::edit_query`] and [`Self::set_query_caret`]).
    pub query_caret: TextCaret,
    /// Every entry fetched from the store index, sorted alphabetically by id
    /// (FR-003, FR-050).
    ///
    /// The list is sorted when the index lands ([`Self::set_index`]); filtering
    /// narrows it without reordering, so the survivors keep their alphabetical
    /// order. The navigator's derived category set is sorted separately
    /// (spec `catnav` FR-001).
    pub all: Vec<StoreEntry>,
    /// Indices into [`Self::all`] that match [`Self::query`], in order (FR-008).
    pub filtered: Vec<usize>,
    /// Block-cursor position within [`Self::filtered`].
    pub cursor: usize,
    /// Index of the first result row shown in the list viewport. Kept in sync
    /// with [`Self::cursor`] by [`Self::ensure_visible`] (FR-010).
    pub scroll: usize,
    /// How many index entries the parser skipped as malformed when this browser
    /// last loaded ([`StoreIndex::skipped`]). Zero for a hand-built entry list.
    /// Carried through [`Self::set_index`] so the panel can report a short list
    /// as a partial result instead of silently dropping the bad entries
    /// (FR-013, FR-025).
    pub skipped: usize,
    /// The fetch/parse status of this browser (FR-013, FR-016).
    pub status: PluginStoreStatus,
    /// Whether the launch requested a cache-bypassing re-fetch (FR-021).
    pub refresh: bool,
    /// The most recent install result shown in the panel footer (FR-006, FR-014).
    pub last_install: Option<String>,
    /// The category filter and its derived distinct-category set (spec `catnav`
    /// FR-001, FR-003, FR-018). Shared with the connector browser's
    /// [`CategoryFilterState`] - the `ALL` sentinel, a sorted case-insensitive
    /// distinct set, and an exact case-insensitive predicate - so the two
    /// panels agree on what a category is (A2, A6).
    pub categories: CategoryFilterState,
    /// Block-cursor position within the navigator's rows (spec `catnav` FR-002).
    /// Row `0` is the `ALL` sentinel; rows `1..=categories().len()` are the
    /// derived categories in sorted order. Kept in sync with the active category
    /// by [`Self::category_select_row`] and friends.
    pub category_cursor: usize,
    /// Index of the first navigator row shown in the navigator viewport, kept in
    /// sync with [`Self::category_cursor`] by [`Self::ensure_category_visible`]
    /// (spec `catnav` FR-007, FR-008, FR-012).
    ///
    /// The wheel over the navigator moves this directly (FR-012), so the viewport
    /// can scroll away from the category cursor without changing the active
    /// category; a keyboard move pulls it back so the cursor stays visible.
    pub category_scroll: usize,
    /// Height in rows of the navigator viewport, recorded by the renderer on every
    /// frame (spec `catnav` FR-007, FR-008, FR-012).
    ///
    /// The key and mouse handlers read it back to keep the category cursor visible
    /// after a move and to clamp the wheel scroll; a `0` (before the first render)
    /// parks the scroll at the top.
    pub category_viewport: usize,
    /// Which of the three panes holds keyboard focus (spec `pluginstores` FR-052).
    ///
    /// [`StorePane::Results`] - the result list focused - is the initial state;
    /// `Tab`/`BackTab` cycle through the three panes (FR-052). `Up`/`Down` route to
    /// whichever pane holds focus and the focused pane's cursor is rendered
    /// distinctly (FR-009, FR-017); the search query is edited by printable
    /// characters in any state (FR-017).
    pub focus: StorePane,
    /// The marketplace filter and its derived distinct-marketplace set (spec
    /// `pluginstores` FR-052). Shares [`CategoryFilterState`] with the category
    /// navigator - the `ALL` sentinel, a sorted case-insensitive distinct set, and
    /// an exact case-insensitive predicate - so the two navigators behave
    /// identically.
    pub marketplaces: CategoryFilterState,
    /// Block-cursor position within the marketplace navigator's rows (FR-052).
    /// Row `0` is the `ALL` sentinel; rows `1..=marketplaces().len()` are the
    /// derived marketplaces in sorted order.
    pub marketplace_cursor: usize,
    /// Index of the first marketplace row shown in its viewport (FR-052).
    pub marketplace_scroll: usize,
    /// Height in rows of the marketplace navigator viewport, recorded by the
    /// renderer on every frame (FR-052).
    pub marketplace_viewport: usize,
    /// A category filter requested by a `--category <name>` launch, held until
    /// the fetched index (and therefore the real category set) is known (spec
    /// `catnav` FR-022).
    ///
    /// A launch fixes the filter before any entry has been fetched, so the name
    /// cannot be validated yet. Holding it here lets
    /// [`Self::apply_pending_category`] validate it against the derived rows once,
    /// exactly as an in-panel selection is validated, and report an unknown name in
    /// the footer instead of leaving the panel silently empty.
    pub pending_category: Option<CategoryFilter>,
    /// Whether the off-loop manifest-metadata enrichment (spec `pluginstores`
    /// FR-048) has finished for the current index.
    ///
    /// The store index lands first, then each entry's own manifest is fetched
    /// off-loop to fill the version/description the index omitted; while this is
    /// `false` the panel renders a small `loading details...` hint in its title so
    /// a still-blank description reads as pending rather than missing. It is set
    /// `true` once the enrichment for the currently loaded index has drained.
    pub enriching: bool,
    /// Whether a forced re-fetch (Refresh) is in flight over the shown index;
    /// the dialog footer shows a `Refreshing...` note while it is.
    pub refreshing: bool,
    /// The cause of the last re-fetch that failed over the shown index, shown
    /// as a footer note until a later fetch lands.
    pub refresh_error: Option<String>,
}

impl PluginStoreBrowser {
    /// Build a browser for `kind`, applying the optional `prefill` query
    /// immediately so the filter is already applied on open (FR-020) and
    /// recording whether the launch asked for a re-fetch (FR-021).
    ///
    /// The status starts [`PluginStoreStatus::Loading`]: the entry list is empty
    /// until the off-loop fetch (T-008) calls [`Self::set_entries`].
    #[must_use]
    pub fn new(kind: StoreKind, prefill: &str, refresh: bool) -> Self {
        let mut browser = Self {
            kind,
            installed: BTreeSet::new(),
            query: String::new(),
            query_caret: TextCaret::default(),
            all: Vec::new(),
            filtered: Vec::new(),
            cursor: 0,
            scroll: 0,
            skipped: 0,
            status: PluginStoreStatus::Loading,
            refresh,
            last_install: None,
            categories: CategoryFilterState::new(),
            category_cursor: 0,
            category_scroll: 0,
            category_viewport: 0,
            focus: StorePane::Results,
            marketplaces: CategoryFilterState::new(),
            marketplace_cursor: 0,
            marketplace_scroll: 0,
            marketplace_viewport: 0,
            pending_category: None,
            enriching: false,
            refreshing: false,
            refresh_error: None,
        };
        if !prefill.is_empty() {
            browser.set_query(prefill.to_string());
        }
        browser
    }

    /// Whether the browser shows a fetched index (loaded, possibly empty), as
    /// opposed to its loading or failed state.
    #[must_use]
    pub fn shows_index(&self) -> bool {
        matches!(
            self.status,
            PluginStoreStatus::Ready | PluginStoreStatus::Empty
        )
    }

    /// Show the loading state again (a retry after a failed fetch is in flight).
    pub fn set_loading(&mut self) {
        self.status = PluginStoreStatus::Loading;
    }

    /// Replace a shown index with a re-fetched one without disturbing the user.
    ///
    /// Like [`Self::set_index`], but an entry that is still listed keeps the
    /// version and description the earlier index (or its enrichment) filled in
    /// where the new index leaves them blank, so enriched rows do not blank and
    /// refill. The query and the category/marketplace filters are kept as
    /// `set_index` keeps them, and the cursor stays on the same entry id (with
    /// the scroll offset left alone) while that entry still matches; otherwise
    /// it falls back to the first result. Clears any refresh failure note.
    pub fn refresh_index(&mut self, mut index: StoreIndex) {
        let selected = self.selected().map(|entry| entry.id.clone());
        let scroll = self.scroll;
        let previous: std::collections::HashMap<String, StoreEntry> = std::mem::take(&mut self.all)
            .into_iter()
            .map(|entry| (entry.id.clone(), entry))
            .collect();
        for entry in &mut index.entries {
            if let Some(old) = previous.get(&entry.id) {
                if entry.version.trim().is_empty() {
                    entry.version = old.version.clone();
                }
                if entry.description.trim().is_empty() {
                    entry.description = old.description.clone();
                }
            }
        }
        self.set_index(index);
        if let Some(position) = selected.and_then(|id| {
            self.filtered
                .iter()
                .position(|&i| self.all.get(i).is_some_and(|entry| entry.id == id))
        }) {
            self.cursor = position;
            self.scroll = scroll;
        }
    }

    /// The result list in ascending alphabetical order of entry id, case-insensitively
    /// with a byte-wise tiebreak (FR-050).
    ///
    /// The browser stores its result set sorted so the displayed order is independent
    /// of the fetch, marketplace-merge, and filter order; this derives the order from
    /// the shared comparator in `codemason_plugins` (one implementation across the crate
    /// boundary).
    fn sort_entries(&mut self) {
        codemason_plugins::sort_store_entries(&mut self.all);
    }

    /// Replace the query and re-apply the filter (FR-008).
    ///
    /// The caret goes to the end of the new text, as it does after a field is
    /// set programmatically: a launch's `--query <text>` prefill is typed into a
    /// field that then waits for the user to keep typing.
    pub fn set_query(&mut self, query: String) {
        self.query = query;
        self.query_caret = TextCaret::at_end(&self.query);
        self.apply_filter();
    }

    /// Apply one editing key to the query and re-apply the filter when the text
    /// changed (FR-008, FR-009).
    ///
    /// This is the one entry point for the search field's editing keys, so a
    /// caret move (`Left`, `Home`, ...) leaves the filter alone and a `Delete`
    /// in the middle of the query removes the character under the caret rather
    /// than the last one.
    ///
    /// # Arguments
    ///
    /// * `edit` - what the key press asks for.
    ///
    /// # Returns
    ///
    /// `true` when the text changed (so the filter was re-applied), `false` when
    /// the edit only moved the caret.
    pub fn edit_query(&mut self, edit: CaretEdit) -> bool {
        if self.query_caret.apply(&mut self.query, edit) {
            self.apply_filter();
            return true;
        }
        false
    }

    /// Place the query caret at `index` characters from the start, clamped to
    /// the query's length: where a mouse press on the search field landed.
    ///
    /// # Arguments
    ///
    /// * `index` - the character the press landed on.
    pub fn set_query_caret(&mut self, index: usize) {
        self.query_caret.set(index, &self.query);
    }

    /// The query caret's position, in characters from the start.
    #[must_use]
    pub fn query_caret(&self) -> TextCaret {
        self.query_caret
    }

    /// Append one character to the query and re-apply the filter (FR-008).
    pub fn push_char(&mut self, c: char) {
        self.edit_query(CaretEdit::Insert(c));
    }

    /// Remove the query character before the caret and re-apply the filter
    /// (FR-009).
    ///
    /// Returns `true` when a character was removed, `false` when the caret was
    /// already at the start.
    pub fn backspace(&mut self) -> bool {
        self.edit_query(CaretEdit::Backspace)
    }

    /// Remove the query's last character, wherever the caret sits, and re-apply
    /// the filter (FR-009).
    ///
    /// This is the dismiss path, not the editing one: `Esc` is what closes the
    /// panel, so it has to drain the query from its end however the reader left
    /// the caret, or a caret parked at the start would keep the panel open for
    /// ever. `Backspace` stays where the caret is ([`Self::backspace`]).
    ///
    /// Returns `true` when a character was removed, `false` when the query was
    /// already empty.
    pub fn remove_last_char(&mut self) -> bool {
        if self.query.pop().is_none() {
            return false;
        }
        self.query_caret = TextCaret::at_end(&self.query);
        self.apply_filter();
        true
    }

    /// Re-derive [`Self::filtered`] from [`Self::all`] and reset the cursor to
    /// the first survivor (FR-008).
    ///
    /// The match is a case-insensitive substring over the entry id, name,
    /// description, and tags; an empty query matches every entry. The category
    /// predicate keeps an entry under the active category when its declared
    /// `category` matches (spec `catnav` FR-003); `ALL` keeps every entry, and an
    /// entry's `tags` never select a category. The marketplace predicate composes
    /// with it the same way (spec `pluginstores` FR-052): an entry is shown only
    /// when it matches the search query, the active category, *and* the active
    /// marketplace.
    fn apply_filter(&mut self) {
        self.filtered = self.matching_indices();
        self.cursor = 0;
        self.scroll = 0;
    }

    /// The indices into [`Self::all`] that match the search query, the active
    /// category, and the active marketplace, in order (FR-008, FR-052).
    ///
    /// One predicate shared by [`Self::apply_filter`] and
    /// [`Self::reapply_filter_preserving_cursor`], so a user re-filter and a
    /// background re-filter can never disagree about what is visible.
    fn matching_indices(&self) -> Vec<usize> {
        let needle = self.query.to_lowercase();
        let category = self.categories.filter().clone();
        let marketplace = self.marketplaces.filter().clone();
        // The `Installed` pseudo-category is matched against the store scan
        // rather than a declared category field, so an installed plugin shows up
        // under it whatever category it declares - or none at all (FR-054).
        let installed_only = is_installed_row_label(category.label());
        self.all
            .iter()
            .enumerate()
            .filter(|(_, entry)| entry_matches(entry, &needle))
            .filter(|(_, entry)| {
                if installed_only {
                    self.installed.contains(&entry.id)
                } else {
                    category.matches_category(entry.category.as_deref())
                }
            })
            .filter(|(_, entry)| marketplace.matches_category(marketplace_of(entry)))
            .map(|(index, _)| index)
            .collect()
    }

    /// Move the block cursor up one result within the filtered set (FR-010).
    pub fn move_up(&mut self) {
        if self.cursor > 0 {
            self.cursor -= 1;
        }
    }

    /// Move the block cursor down one result within the filtered set (FR-010).
    pub fn move_down(&mut self) {
        if self.cursor + 1 < self.filtered.len() {
            self.cursor += 1;
        }
    }

    /// Adjust [`Self::scroll`] so the block cursor stays inside a list viewport
    /// of `viewport` rows (FR-010).
    ///
    /// Pure integer bookkeeping: it reads and writes only [`Self::cursor`],
    /// [`Self::filtered`], and [`Self::scroll`], so it is unit-testable with no
    /// renderer and no I/O. A `0` viewport, or an empty filtered set, parks the
    /// scroll at `0`. When the cursor rises above the window the scroll follows
    /// it up; when it falls below, the scroll follows it down, so the cursor row
    /// always lies in `scroll..scroll + viewport`. The scroll never exceeds
    /// `filtered.len() - viewport`, so the window cannot over-scroll past the
    /// last row.
    pub fn ensure_visible(&mut self, viewport: usize) {
        if viewport == 0 || self.filtered.is_empty() {
            self.scroll = 0;
            return;
        }
        let cursor = self.cursor.min(self.filtered.len() - 1);
        if cursor < self.scroll {
            self.scroll = cursor;
        } else if cursor >= self.scroll + viewport {
            self.scroll = cursor + 1 - viewport;
        }
        self.scroll = self
            .scroll
            .min(self.filtered.len().saturating_sub(viewport));
    }

    /// Whether the panel currently has a result row to show (FR-017).
    ///
    /// `false` covers every empty-result case the panel must call out with an
    /// explicit empty/error line rather than a blank list: a still-loading
    /// index, an empty index, and a query that matches nothing. A failed fetch
    /// is reported separately through [`Self::status`].
    #[must_use]
    pub fn has_results(&self) -> bool {
        !self.filtered.is_empty()
    }

    /// The entry under the block cursor, when the filtered set is non-empty.
    #[must_use]
    pub fn selected(&self) -> Option<&StoreEntry> {
        self.filtered
            .get(self.cursor)
            .and_then(|index| self.all.get(*index))
    }

    /// Install a parsed store index and derive the resulting status (T-008,
    /// T-010).
    ///
    /// Carries both the accepted entries and the count of entries the parser
    /// skipped as malformed ([`StoreIndex::skipped`]), so the panel can report a
    /// short list as a partial result rather than a silent one (FR-013, FR-025).
    /// The status becomes [`PluginStoreStatus::Ready`] when at least one entry
    /// loaded and [`PluginStoreStatus::Empty`] otherwise (FR-017); the filter is
    /// re-applied so any prefilled query still constrains the result set.
    ///
    /// The entries are sorted alphabetically by id (FR-050) before the filter is
    /// derived, so the result pane renders an alphabetical list and the order is
    /// independent of the fetch and marketplace-merge order.
    ///
    /// The navigator's category set is derived *before* the sort, from the index's
    /// own order, so a category's first-seen spelling (the label a case-insensitive
    /// collision keeps) does not depend on the result ordering - the sort is a display
    /// concern and must not relabel a category (spec `catnav` FR-001).
    ///
    /// Manifest-metadata enrichment (FR-048) is *not* tracked here: [`Self::set_index`]
    /// is also the path a hand-built test entry list takes, so the caller that
    /// reads the store cache ([`App::poll_store_cache`]) marks the panel
    /// [`Self::enriching`] while the cached index is still being enriched.
    pub fn set_index(&mut self, index: StoreIndex) {
        self.refresh_error = None;
        self.all = index.entries;
        self.skipped = index.skipped;
        self.status = if self.all.is_empty() {
            PluginStoreStatus::Empty
        } else {
            PluginStoreStatus::Ready
        };
        self.rebuild_categories();
        self.rebuild_marketplaces();
        self.sort_entries();
        self.apply_filter();
    }

    /// Apply one enrichment update (`ManifestUpdate`) to the entry it names, then
    /// re-apply the filter so a newly filled description becomes searchable (spec
    /// `pluginstores` FR-048).
    ///
    /// Fills only fields the index left blank, so an index that already declared a
    /// version keeps it. A no-op when no entry carries `id`.
    ///
    /// Unlike a user edit, a background enrichment must not disturb the browsing
    /// position: the filter result set is unchanged by the update (matching uses
    /// entry id/name/description/tags, none of which an enrichment can remove from
    /// the index), so the cursor and scroll are preserved across the re-filter.
    /// Without this, the per-entry enrichment stream would bounce the cursor back
    /// to row 0 on every resolved manifest, making scrolling impossible while the
    /// enrichment runs.
    pub fn apply_manifest_update(&mut self, update: codemason_plugins::ManifestUpdate) {
        let Some(position) = self.all.iter().position(|entry| entry.id == update.id) else {
            return;
        };
        let entry = &mut self.all[position];
        let mut changed = false;
        if entry.version.trim().is_empty()
            && let Some(version) = update.meta.version
        {
            entry.version = version;
            changed = true;
        }
        if entry.description.trim().is_empty()
            && let Some(description) = update.meta.description
        {
            entry.description = description;
            changed = true;
        }
        if changed {
            self.reapply_filter_preserving_cursor();
        }
    }

    /// Re-derive [`Self::filtered`] like [`Self::apply_filter`], but keep the
    /// user's browsing position: the result cursor is placed on the same
    /// underlying entry as before the re-filter (when that entry still matches),
    /// and the scroll offset is left where the user put it.
    ///
    /// Used by background updates (enrichment) that may refine a row's display
    /// fields but never remove the entry from the result set. If the previously
    /// selected entry is gone (shouldn't happen for enrichment, but safe
    /// fallback), the cursor stays at its filtered-index position clamped to the
    /// new set, so the panel never leaps to the top mid-scroll.
    fn reapply_filter_preserving_cursor(&mut self) {
        let selected_all_index = self.filtered.get(self.cursor).copied();
        self.filtered = self.matching_indices();
        self.cursor = selected_all_index
            .and_then(|index| self.filtered.iter().position(|&i| i == index))
            .unwrap_or_else(|| self.cursor.min(self.filtered.len().saturating_sub(1)));
        if self.filtered.is_empty() {
            self.scroll = 0;
        }
    }

    /// Mark the off-loop manifest enrichment finished (spec `pluginstores` FR-048).
    ///
    /// Clears the title's `loading details...` hint; the accumulated updates have
    /// already been applied through [`Self::apply_manifest_update`].
    pub fn finish_enrichment(&mut self) {
        self.enriching = false;
    }

    /// Re-derive the distinct category set from [`Self::all`], keeping the active
    /// category only while the new index still declares it (spec `catnav` FR-001,
    /// FR-018, FR-027; `pluginstores` FR-054).
    ///
    /// The set is the sorted, case-insensitive distinct non-blank categories
    /// present in the loaded entries ([`CategoryFilterState::from_categories`]),
    /// with `ALL` implicit and always first and the `Installed` pseudo-category
    /// pinned second. An index that declares no category therefore still renders the
    /// `ALL` and `Installed` rows (FR-018). A category no entry declares is dropped
    /// and the selection falls back to `ALL`, so the navigator never shows a row that
    /// selects nothing, and the cursor is placed on the surviving selection's row.
    /// The reserved [`INSTALLED_CATEGORY`] name never forms a derived row, and an
    /// index re-fetch keeps the pseudo-category selected when it was selected before.
    ///
    /// Only the declared `category` field forms a row: an entry's `tags` are search
    /// terms, never navigator rows, so a single plugin with a long `keywords` list
    /// cannot flood the navigator (spec `catnav` FR-021 withdrawn).
    fn rebuild_categories(&mut self) {
        let previous = self.categories.filter().label().to_string();
        let previous_was_installed = is_installed_row_label(&previous);
        let categories = CategoryFilterState::from_categories(self.all.iter().filter_map(|e| {
            e.category
                .as_deref()
                .filter(|category| !is_installed_row_label(category))
        }));
        self.categories = categories;
        // The boolean is informational; the side effect (falling back to `ALL`
        // when the category is no longer declared) is what matters here, and the
        // cursor is re-derived from the resulting filter below (spec `catnav`
        // FR-027).
        // INTENTIONAL: the boolean is informational; the drop is deliberate.
        let _ = self.categories.select_when_known(&previous);
        // The `Installed` pseudo-category is never a derived row, so a re-fetch
        // must re-select it explicitly rather than falling back to `ALL`
        // (FR-054).
        if previous_was_installed {
            self.categories.select_by_name(INSTALLED_CATEGORY);
        }
        self.category_cursor = self.category_row_of(self.categories.filter().label());
        self.category_scroll = 0;
    }

    /// Re-derive the distinct marketplace set from [`Self::all`], keeping the
    /// active marketplace only while the new index still declares it (spec
    /// `pluginstores` FR-052).
    ///
    /// The set is the sorted, case-insensitive distinct non-blank marketplace
    /// labels present in the loaded entries, with `ALL` implicit and always first,
    /// mirroring [`Self::rebuild_categories`]. A marketplace no entry declares is
    /// dropped and the selection falls back to `ALL`, so the navigator never shows
    /// a row that selects nothing.
    fn rebuild_marketplaces(&mut self) {
        let previous = self.marketplaces.filter().label().to_string();
        let marketplaces = CategoryFilterState::from_categories(
            self.all
                .iter()
                .map(|e| e.marketplace.as_str())
                .filter(|label| !label.trim().is_empty()),
        );
        self.marketplaces = marketplaces;
        // INTENTIONAL: the boolean is informational; the side effect (falling back
        // to `ALL` when the marketplace is no longer declared) is what matters.
        // INTENTIONAL: a marketplace that no longer resolves falls back to `ALL`; the miss is benign.
        let _ = self.marketplaces.select_when_known(&previous);
        self.marketplace_cursor = self.marketplace_row_of(self.marketplaces.filter().label());
        self.marketplace_scroll = 0;
    }

    /// Record a category filter requested by a `--category <name>` launch, held
    /// until the fetched index is known (spec `catnav` FR-022).
    ///
    /// The filter is *held*, not applied: applying an unvalidated name before the
    /// fetch lands would hide every entry and could not distinguish an unknown
    /// category from an empty one. [`CategoryFilter::All`] clears nothing and drops
    /// any filter already held.
    pub fn set_pending_category(&mut self, category: CategoryFilter) {
        self.pending_category = match category {
            CategoryFilter::All => None,
            named => Some(named),
        };
    }

    /// Apply a category filter recorded by [`Self::set_pending_category`] against
    /// the categories now known, reporting an unknown name (spec `catnav` FR-022).
    ///
    /// Called once the fetched entries have landed ([`Self::set_index`]), so the
    /// name is validated against the derived rows exactly like an in-panel
    /// selection; an unknown name is reported in the footer (through
    /// [`Self::last_install`]) instead of rendering an indistinguishable empty
    /// list. A no-op when no launch filter is held.
    pub fn apply_pending_category(&mut self) {
        let Some(category) = self.pending_category.take() else {
            return;
        };
        let row = self.category_row_of(category.label());
        let known = row > 0 || category.is_all();
        if known && self.category_select_row(row) {
            return;
        }
        self.last_install = Some(format!("unknown category `{}`", category.label()));
    }

    /// The active category label (`ALL` when unfiltered) (spec `catnav` FR-002,
    /// FR-005).
    #[must_use]
    pub fn active_category(&self) -> &str {
        self.categories.filter().label()
    }

    /// The number of navigator rows: the `ALL` sentinel, the `Installed`
    /// pseudo-category, then each derived category (spec `catnav` FR-001;
    /// `pluginstores` FR-054).
    #[must_use]
    pub fn category_row_count(&self) -> usize {
        2 + self.categories.categories().len()
    }

    /// The label of navigator row `row`: `ALL` for row `0`, `Installed` for row
    /// `1`, else the sorted category at that row; an out-of-range row reads as
    /// `ALL` so a renderer or a mouse hit test can never index past the set
    /// (spec `catnav` FR-001, FR-027; `pluginstores` FR-054).
    #[must_use]
    pub fn category_row_label(&self, row: usize) -> &str {
        match row
            .checked_sub(2)
            .and_then(|index| self.categories.categories().get(index))
        {
            Some(label) => label.as_str(),
            None if row == 1 => INSTALLED_CATEGORY,
            None => ALL_CATEGORY,
        }
    }

    /// How many loaded entries the category named `label` holds (spec `pluginstores`
    /// FR-053, FR-054).
    ///
    /// The `ALL` sentinel counts every entry; the `Installed` pseudo-category
    /// counts the loaded entries whose id is in the store scan, independent of the
    /// category they declare; a category with no entry (or an unknown label) counts
    /// `0`. The count composes the same predicates
    /// `Self::matching_indices` applies, so it always agrees with the result set
    /// selecting that row would show.
    #[must_use]
    pub fn category_entry_count(&self, label: &str) -> usize {
        if is_installed_row_label(label) {
            return self
                .all
                .iter()
                .filter(|entry| self.installed.contains(&entry.id))
                .count();
        }
        let filter = CategoryFilter::of(label);
        self.all
            .iter()
            .filter(|entry| filter.matches_category(entry.category.as_deref()))
            .count()
    }

    /// The navigator row currently under the category cursor, clamped to the row
    /// count (spec `catnav` FR-002).
    #[must_use]
    pub fn category_cursor_row(&self) -> usize {
        self.category_cursor
            .min(self.category_row_count().saturating_sub(1))
    }

    /// Move the category cursor up one row and apply the newly highlighted
    /// category on the same keypress (spec `catnav` FR-008, A4). Returns whether the
    /// cursor moved.
    pub fn category_move_up(&mut self) -> bool {
        if self.category_cursor == 0 {
            return false;
        }
        self.category_cursor -= 1;
        self.apply_category_cursor();
        self.ensure_category_visible(self.category_viewport);
        true
    }

    /// Move the category cursor down one row and apply the newly highlighted
    /// category on the same keypress (spec `catnav` FR-007, A4). Returns whether the
    /// cursor moved.
    pub fn category_move_down(&mut self) -> bool {
        if self.category_cursor + 1 >= self.category_row_count() {
            return false;
        }
        self.category_cursor += 1;
        self.apply_category_cursor();
        self.ensure_category_visible(self.category_viewport);
        true
    }

    /// Select navigator row `row` and apply it (spec `catnav` FR-007, FR-010,
    /// FR-011). Returns `false` when `row` is out of range, leaving the selection
    /// unchanged, so a stale mouse hit test cannot select a row that does not
    /// exist (FR-027).
    pub fn category_select_row(&mut self, row: usize) -> bool {
        if row >= self.category_row_count() {
            return false;
        }
        self.category_cursor = row;
        self.apply_category_cursor();
        self.ensure_category_visible(self.category_viewport);
        true
    }

    /// Clear the category filter to `ALL` and re-derive the results (spec `catnav`
    /// FR-015).
    pub fn category_clear(&mut self) {
        self.category_cursor = 0;
        self.apply_category_cursor();
        self.ensure_category_visible(self.category_viewport);
    }

    /// Apply the category under the cursor and hand focus back to the result list
    /// (spec `catnav` FR-010).
    ///
    /// This is the navigator's `ENTER`: it re-applies the highlighted category
    /// (idempotent when the cursor did not move) and moves focus back to the result
    /// list, so the next `Up`/`Down` routes to the result list. It installs nothing,
    /// so `ENTER` over the navigator can never write to the store (FR-024).
    pub fn category_confirm(&mut self) {
        self.apply_category_cursor();
        self.focus = StorePane::Results;
    }

    /// Apply the category at the current cursor row to the result set (spec
    /// `catnav` FR-007, FR-008, FR-014).
    ///
    /// Selecting a category re-derives the visible results from [`Self::all`] in
    /// memory and resets the result cursor; it issues no network request and
    /// touches no store or plugin JavaScript (FR-014, FR-025, FR-028).
    fn apply_category_cursor(&mut self) {
        let row = self.category_cursor_row();
        self.category_cursor = row;
        let label = self.category_row_label(row).to_string();
        self.categories.select_by_name(&label);
        self.apply_filter();
    }

    /// Adjust [`Self::category_scroll`] so the category cursor stays inside a
    /// navigator viewport of `viewport` rows (spec `catnav` FR-007, FR-008,
    /// FR-012).
    ///
    /// The same pure integer bookkeeping as [`Self::ensure_visible`], over the
    /// navigator rows rather than the result rows.
    pub fn ensure_category_visible(&mut self, viewport: usize) {
        let rows = self.category_row_count();
        if viewport == 0 || rows == 0 {
            self.category_scroll = 0;
            return;
        }
        let cursor = self.category_cursor.min(rows - 1);
        if cursor < self.category_scroll {
            self.category_scroll = cursor;
        } else if cursor >= self.category_scroll + viewport {
            self.category_scroll = cursor + 1 - viewport;
        }
        self.category_scroll = self.category_scroll.min(rows.saturating_sub(viewport));
    }

    /// The navigator row carrying `label`: row `0` for the `ALL` sentinel, row `1`
    /// for the `Installed` pseudo-category, else the sorted position plus two; an
    /// unknown label reads as `ALL` (spec `catnav` FR-001, FR-027; `pluginstores`
    /// FR-054).
    fn category_row_of(&self, label: &str) -> usize {
        if label.eq_ignore_ascii_case(ALL_CATEGORY) {
            return 0;
        }
        if is_installed_row_label(label) {
            return 1;
        }
        self.categories
            .categories()
            .iter()
            .position(|category| category.eq_ignore_ascii_case(label))
            .map_or(0, |index| index + 2)
    }

    // -- Marketplace navigator (spec `pluginstores` FR-052) --------------------

    /// The active marketplace label (`ALL` when unfiltered) (FR-052).
    #[must_use]
    pub fn active_marketplace(&self) -> &str {
        self.marketplaces.filter().label()
    }

    /// The number of marketplace navigator rows: the `ALL` sentinel plus each
    /// derived marketplace (FR-052).
    #[must_use]
    pub fn marketplace_row_count(&self) -> usize {
        1 + self.marketplaces.categories().len()
    }

    /// The label of marketplace row `row`: `ALL` for row `0`, else the sorted
    /// marketplace at that row; an out-of-range row reads as `ALL` (FR-052).
    #[must_use]
    pub fn marketplace_row_label(&self, row: usize) -> &str {
        match row
            .checked_sub(1)
            .and_then(|index| self.marketplaces.categories().get(index))
        {
            Some(label) => label.as_str(),
            None => ALL_CATEGORY,
        }
    }

    /// How many loaded entries the marketplace named `label` holds (spec
    /// `pluginstores` FR-053).
    ///
    /// The `ALL` sentinel counts every entry. A blank label degrades to the `ALL`
    /// sentinel through [`CategoryFilter::of`] (and no blank marketplace is ever a
    /// row), so passing a row label always counts the entries that row would show.
    #[must_use]
    pub fn marketplace_entry_count(&self, label: &str) -> usize {
        let filter = CategoryFilter::of(label);
        self.all
            .iter()
            .filter(|entry| filter.matches_category(marketplace_of(entry)))
            .count()
    }

    /// The marketplace row currently under the marketplace cursor, clamped to the
    /// row count (FR-052).
    #[must_use]
    pub fn marketplace_cursor_row(&self) -> usize {
        self.marketplace_cursor
            .min(self.marketplace_row_count().saturating_sub(1))
    }

    /// Move the marketplace cursor up one row and apply the newly highlighted
    /// marketplace on the same keypress (FR-052). Returns whether the cursor moved.
    pub fn marketplace_move_up(&mut self) -> bool {
        if self.marketplace_cursor == 0 {
            return false;
        }
        self.marketplace_cursor -= 1;
        self.apply_marketplace_cursor();
        self.ensure_marketplace_visible(self.marketplace_viewport);
        true
    }

    /// Move the marketplace cursor down one row and apply the newly highlighted
    /// marketplace on the same keypress (FR-052). Returns whether the cursor moved.
    pub fn marketplace_move_down(&mut self) -> bool {
        if self.marketplace_cursor + 1 >= self.marketplace_row_count() {
            return false;
        }
        self.marketplace_cursor += 1;
        self.apply_marketplace_cursor();
        self.ensure_marketplace_visible(self.marketplace_viewport);
        true
    }

    /// Select marketplace row `row` and apply it (FR-052). Returns `false` when
    /// `row` is out of range, leaving the selection unchanged.
    pub fn marketplace_select_row(&mut self, row: usize) -> bool {
        if row >= self.marketplace_row_count() {
            return false;
        }
        self.marketplace_cursor = row;
        self.apply_marketplace_cursor();
        self.ensure_marketplace_visible(self.marketplace_viewport);
        true
    }

    /// Clear the marketplace filter to `ALL` and re-derive the results (FR-052).
    pub fn marketplace_clear(&mut self) {
        self.marketplace_cursor = 0;
        self.apply_marketplace_cursor();
        self.ensure_marketplace_visible(self.marketplace_viewport);
    }

    /// Apply the marketplace under the cursor and hand focus back to the result
    /// list (FR-052).
    ///
    /// The marketplace navigator's `ENTER`: it re-applies the highlighted
    /// marketplace and moves focus to the result list, installing nothing.
    pub fn marketplace_confirm(&mut self) {
        self.apply_marketplace_cursor();
        self.focus = StorePane::Results;
    }

    /// Apply the marketplace at the current cursor row to the result set (FR-052).
    fn apply_marketplace_cursor(&mut self) {
        let row = self.marketplace_cursor_row();
        self.marketplace_cursor = row;
        let label = self.marketplace_row_label(row).to_string();
        self.marketplaces.select_by_name(&label);
        self.apply_filter();
    }

    /// Adjust [`Self::marketplace_scroll`] so the marketplace cursor stays inside a
    /// viewport of `viewport` rows (FR-052).
    pub fn ensure_marketplace_visible(&mut self, viewport: usize) {
        let rows = self.marketplace_row_count();
        if viewport == 0 || rows == 0 {
            self.marketplace_scroll = 0;
            return;
        }
        let cursor = self.marketplace_cursor.min(rows - 1);
        if cursor < self.marketplace_scroll {
            self.marketplace_scroll = cursor;
        } else if cursor >= self.marketplace_scroll + viewport {
            self.marketplace_scroll = cursor + 1 - viewport;
        }
        self.marketplace_scroll = self.marketplace_scroll.min(rows.saturating_sub(viewport));
    }

    /// The marketplace row carrying `label`: row `0` for the `ALL` sentinel, else
    /// the sorted position plus one; an unknown label reads as `ALL` (FR-052).
    fn marketplace_row_of(&self, label: &str) -> usize {
        if label.eq_ignore_ascii_case(ALL_CATEGORY) {
            return 0;
        }
        self.marketplaces
            .categories()
            .iter()
            .position(|known| known.eq_ignore_ascii_case(label))
            .map_or(0, |index| index + 1)
    }

    /// Install a bare entry list with no malformed-entry count (T-008).
    ///
    /// Equivalent to [`Self::set_index`] with `skipped == 0`; used where the
    /// caller already holds the accepted entries only.
    pub fn set_entries(&mut self, entries: Vec<StoreEntry>) {
        self.set_index(StoreIndex {
            store: None,
            entries,
            skipped: 0,
        });
    }

    /// Record a failed fetch for inline rendering (T-008, FR-013).
    pub fn set_failed(&mut self, detail: String) {
        self.status = PluginStoreStatus::Failed(detail);
        // A failed index has nothing to enrich, so a stale in-flight marker must
        // not keep the title's `loading details...` hint up (FR-013).
        self.enriching = false;
    }

    /// Replace the derived installed-plugin-id set (T-007, FR-005).
    ///
    /// The caller derives the set from the store scan ([`codemason_plugins::store`])
    /// so the browser keeps no second install registry (A5). When the `Installed`
    /// pseudo-category is the active filter, the result list is re-derived from the
    /// new scan so a just-installed plugin appears (or a removed one disappears)
    /// without the user re-selecting the row (FR-054).
    pub fn set_installed(&mut self, installed: BTreeSet<String>) {
        self.installed = installed;
        if is_installed_row_label(self.categories.filter().label()) {
            self.apply_filter();
        }
    }

    /// Whether `id` is present in the store scan (FR-005).
    ///
    /// The renderer uses this to choose the installed colour and the
    /// `[installed]` marker for a row; `ENTER` uses it to refuse a re-install
    /// (FR-014).
    #[must_use]
    pub fn is_installed(&self, id: &str) -> bool {
        self.installed.contains(id)
    }
}

/// Whether `entry` matches a lower-cased query needle over its id, name,
/// description, and tags (FR-008). An empty needle matches every entry.
fn entry_matches(entry: &StoreEntry, needle_lower: &str) -> bool {
    if needle_lower.is_empty() {
        return true;
    }
    entry.id.to_lowercase().contains(needle_lower)
        || entry.name.to_lowercase().contains(needle_lower)
        || entry.description.to_lowercase().contains(needle_lower)
        || entry
            .tags
            .iter()
            .any(|tag| tag.to_lowercase().contains(needle_lower))
}

/// Whether `label` names the `Installed` pseudo-category row rather than a store
/// category (spec `pluginstores` FR-054).
///
/// The comparison is case-insensitive so a `--category installed` launch and a
/// declared `installed` category both resolve to the one pinned row.
fn is_installed_row_label(label: &str) -> bool {
    label.trim().eq_ignore_ascii_case(INSTALLED_CATEGORY)
}

/// The marketplace label an entry is attributed to for filtering (FR-052).
///
/// The `marketplace` field is set at fetch time to the display name of the
/// marketplace the row came from; a `None` is returned for a blank label, so the
/// shared [`CategoryFilter::matches_category`] predicate treats it as visible only
/// under `ALL`, exactly as an uncategorised entry behaves for the category filter.
fn marketplace_of(entry: &StoreEntry) -> Option<&str> {
    let label = entry.marketplace.trim();
    if label.is_empty() { None } else { Some(label) }
}

/// Where this process shows a workflow run.
#[derive(Debug, Clone)]
pub struct WorkflowRunLink {
    /// The session that last started or continued the run here.
    pub viewer: String,
    /// The session that started the run, which shows it when `viewer` is not
    /// open. The run's own session when no session started it.
    pub starter: String,
    /// Set when the runner this link was made for has lost the run, so a late
    /// report of that loss cannot remove the link of a newer runner.
    pub(crate) lost: Arc<AtomicBool>,
}

impl WorkflowRunLink {
    /// A link of a run that is shown in `viewer` and was started in `starter`.
    #[must_use]
    pub fn new(viewer: &str, starter: &str) -> Self {
        Self {
            viewer: viewer.to_string(),
            starter: starter.to_string(),
            lost: Arc::default(),
        }
    }
}

/// Core TUI application state.
///
/// Holds the message list, input buffer, scroll offset, permission dialogs,
/// token usage counters, and a reference to the shared [`EventBus`].
pub struct App {
    /// State of the focused session: transcript, scroll position and the
    /// per-message render cache (spec MULTISESSION, M2 group S1).
    pub session: super::SessionView,
    /// Open sessions that are not focused, most recently focused first
    /// (spec MULTISESSION, M3). Their runs keep going while parked here.
    pub background: super::SessionRegistry,
    /// Left-hand session sidebar (spec MULTISESSION, M5).
    pub sidebar: crate::sessions_sidebar_state::SidebarState,
    /// What the session map keeps between two snapshots.
    pub session_map: crate::session_map::SessionMapState,
    /// Pull/merge request counts per session branch (spec `projects`).
    pub request_counts: Arc<codemason_agent::project::requests::PullRequestCounts>,
    /// Sessions whose worktrees were created on a background task and are
    /// waiting to be focused (spec `projects`).
    pub(super) pending_project_sessions:
        Arc<std::sync::Mutex<Vec<crate::app::projects::PendingProjectSession>>>,
    /// The finished branch check of the last **Wrap it** press, waiting for
    /// [`App::poll_wrap_it_result`] to apply it (see [`crate::app::wrap_it`]).
    /// The check spawns git, so it runs on the blocking pool and lands here
    /// rather than blocking the press.
    pub wrap_it_check: Arc<std::sync::Mutex<Option<crate::app::wrap_it::WrapCheck>>>,
    /// The finished readiness check of the last **Merge it** press, waiting for
    /// [`App::poll_merge_it_result`] to apply it (see [`crate::app::merge_it`]).
    /// Reading the request is a round trip to its forge, so it runs on the
    /// runtime and lands here rather than blocking the press.
    pub merge_it_check: Arc<std::sync::Mutex<Option<crate::app::merge_it::MergeCheck>>>,
    /// The finished forge check of the last **Check it** press, waiting for
    /// [`App::poll_check_it_result`] to apply it (see [`crate::app::check_it`]).
    /// Reading the request is a round trip to its forge, so it runs on the
    /// runtime and lands here rather than blocking the press.
    pub check_it_check: Arc<std::sync::Mutex<Option<crate::app::check_it::CheckItCheck>>>,
    /// The request an Agent-ribbon **Merge it** press is asking about, while the
    /// `Merge`/`Cancel` confirmation is on screen. `None` when nothing is asked;
    /// nothing is sent to the forge until the question is answered `Merge`.
    pub merge_it_confirm: Option<PendingMergeIt>,
    /// When the poll loop last looked for projects with due request counts.
    pub last_request_sweep: Option<std::time::Instant>,
    /// Wakes the running Auto-fix watcher; `None` until
    /// [`App::start_autofix_watcher`] runs (spec SESSIONMENU D5).
    pub autofix_wake: Option<Arc<tokio::sync::Notify>>,
    /// Set while the running Auto-fix watcher is polling; `None` until
    /// [`App::start_autofix_watcher`] runs. "Check now" does not wake a
    /// watcher that is already scanning.
    pub autofix_polling: Option<Arc<std::sync::atomic::AtomicBool>>,
    /// Latest Auto-fix status line per bound session, e.g.
    /// `PR #67 auto-fix: CI failed (attempt 2/3)` (FR-22).
    pub autofix_status: HashMap<String, String>,
    /// Whether the running Auto-fix watcher was handed a reviewer, so it can
    /// start automatic reviews (spec `prreview` FR-012, FR-033). `false` until
    /// [`App::start_autofix_watcher`] finds the review engine available; a
    /// watcher started before the agent manager is running reviews nothing, so
    /// the **Merge it** press must not hold a verdict for one.
    pub autofix_reviewer_wired: bool,
    /// The one pull-request review engine `/review` and the Auto-fix watcher
    /// share (spec prreview NFR-002), created on first use once the agent
    /// manager is running. Sharing it is what makes at most one review run at a
    /// time in this process.
    pub pr_reviewer: std::sync::OnceLock<Arc<codemason_agent::pr_review::PrReviewer>>,
    /// Where session worktrees are created; `None` uses the codemason data
    /// directory. Tests point this at `target/temp/`.
    pub worktree_root: Option<std::path::PathBuf>,
    /// Parked code indexes of open projects other than the focused one
    /// (spec MULTISESSION M8).
    pub project_services: std::collections::HashMap<std::path::PathBuf, super::ProjectServices>,
    /// Session that started the running `/bench run`; its output goes there.
    pub bench_origin_session: Option<String>,
    /// Session that started the running `/new` scaffold.
    pub newproj_origin_session: Option<String>,
    /// Session that started the running `/spec govcreate`.
    pub govcreate_origin_session: Option<String>,
    /// Session that started the running `/codeindex` graph build or reindex.
    /// The two never run at the same time, so one place is enough.
    pub code_index_origin_session: Option<String>,
    /// Session that was selected when the background services started; the
    /// code index and MCP startup reports go there.
    pub startup_session: Option<String>,
    /// The `/github login` in progress; a second one reopens its dialog.
    pub github_login: Option<GithubLogin>,
    /// Whether the event loop should keep running.
    pub is_running: bool,
    /// Shared event bus for agent communication.
    pub event_bus: Arc<EventBus>,
    /// Persistent storage for provider auth and sessions.
    pub storage: Arc<Storage>,
    /// Human-readable status string shown in the status bar.
    pub status: String,
    /// When a slash command last set the status, and the value it set.
    ///
    /// After a short delay (see [`STATUS_EXPIRY_MS`]), if the status hasn't
    /// changed, it auto-transitions to `"ready"` so the indicator reflects
    /// that the system has finished the command and is ready for input.
    pub status_set_at: Option<std::time::Instant>,
    /// The last change alert a scheduled research update raised, until the
    /// user dismisses it or opens its change summary.
    pub research_alert: Option<crate::app::research_schedule::ResearchAlert>,
    /// The approvals that wait in workflow runs of jobs. Boxed for the same reason
    /// as `research_ask`.
    pub(super) job_notices: Box<crate::app::job_notice::JobNotices>,
    /// The Ask thread of the research item open in the viewer. Boxed so the
    /// thread does not grow every `App` future past clippy's large-future
    /// limit.
    pub research_ask: Box<crate::app::research_ask::ResearchAskState>,
    /// The research viewer's Table tab state (gap G7), boxed for the same
    /// reason as `research_ask`.
    pub research_extract: Box<crate::app::research_extract::ResearchExtractState>,
    /// What the research viewer's Comparison and Updates tabs show. Boxed for the
    /// same reason as `research_ask`.
    pub research_documents: Box<crate::app::research_documents::ResearchDocuments>,
    /// Whether the file that was last asked to open in the research viewer is still
    /// to come or has come: `false` once it could not be opened. Each request has a
    /// flag of its own, so that what was asked for with one is dropped with it.
    pub research_opening: std::sync::Arc<std::sync::atomic::AtomicBool>,
    /// The plan a `--review-plan` run is waiting on that is on screen, as the plan dialog
    /// edits it (gap G5). Boxed to keep `App` futures under clippy's
    /// large-future limit.
    pub research_plan: Option<Box<crate::app::research_plan::PendingPlan>>,
    /// The plans that wait behind [`Self::research_plan`], oldest first.
    pub(crate) research_plans_waiting:
        std::collections::VecDeque<crate::app::research_plan::PendingPlan>,
    /// The decision channels of the runs waiting for plan review.
    pub research_plan_gates: crate::app::research_plan::PlanGates,
    /// The comparisons and trackers waiting for the user to check their list,
    /// oldest first, those of every open session.
    pub research_reviews: Vec<crate::app::research_review::PendingReview>,
    /// Where the waiting runs of [`Self::research_reviews`] take their answer.
    pub(crate) research_review_desk: std::sync::Arc<crate::app::research_review::ReviewDesk>,
    /// Snapshot of the status value recorded in [`App::status_set_at`].
    ///
    /// The expiry only fires when the current status still matches this
    /// snapshot - if anything else changed the status in the meantime the
    /// timer is silently cleared without overwriting the new status.
    pub status_snapshot: String,
    /// True while a parked session without a window is swapped into `session`
    /// for its events or polls (see `App::swap_in`). Work that would act on
    /// the focused view, such as a queued slash command, waits for focus.
    pub in_background_swap: bool,
    /// The sessions with a window of their own. Boxed to keep `App` small.
    pub(super) session_windows: Box<super::session_windows::SessionWindows>,
    /// What the windows of sessions have asked the main window to do
    /// ([`App::take_main_requests`]).
    pub(super) main_requests: Vec<super::command_place::MainRequest>,
    /// What the one of them that is being carried out has done so far.
    pub(super) main_outcome: Option<super::command_place::MainOutcome>,
    /// Latest quota usage percentage from provider rate-limit headers (0.0-100.0).
    /// `None` if the provider has not returned rate-limit information yet.
    pub quota_percent: Option<f32>,
    /// Active provider model-list loading state, if any (spinner popup).
    pub model_loading_state: Option<ModelLoadingState>,
    /// Active model download state, if any (progress bar popup).
    pub model_download_state: Option<ModelDownloadState>,
    /// Current working directory displayed on the home screen.
    ///
    /// This value may be `~`-collapsed for display (e.g. `~/Projects/codemason`).
    /// Code that needs the real filesystem path for lookups should use
    /// `cwd_path` instead.
    pub cwd: String,
    /// Real, non-collapsed current working directory used for project-scoped
    /// lookups such as the Memory panel.
    pub cwd_path: std::path::PathBuf,
    /// Project root codemason was launched in, captured at startup before any
    /// session focus moves [`App::cwd_path`].
    pub launch_root: String,
    /// Git branch name if the cwd is inside a git repository.
    pub git_branch: Option<String>,
    /// Provider setup dialog state, if the dialog is open.
    pub provider_setup: Option<ProviderSetupStep>,
    /// Cancellation handle for a running OpenAI account device-authorization
    /// flow (spec `codexauth` FR-003, FR-011).
    pub openai_account_device_flow:
        Option<codemason_agent::provider::openai_account::DeviceFlowCancel>,
    /// Identifier of the running OpenAI account device-authorization flow; a
    /// completion event from an earlier flow is ignored so it cannot clear or
    /// overwrite the current flow.
    pub openai_account_device_flow_id: Option<u64>,
    /// Whether the open provider setup flow is choosing the model reviews run
    /// on for the `Agent > Setup > Reviews` dialog rather than switching the
    /// session's model. While set, a chosen provider/model is left in
    /// [`Self::review_model_pick_result`] and the session model is untouched.
    pub review_model_pick: bool,
    /// Provider/model chosen for the Reviews dialog's model field, waiting for
    /// the dialog to take it (`App::take_review_model_pick_result`).
    pub review_model_pick_result: Option<codemason_config::ReviewModelRef>,
    /// Currently configured provider, if any.
    pub configured_provider: Option<ConfiguredProvider>,
    /// Provider registry for querying available models.
    pub provider_registry: Arc<ProviderRegistry>,
    /// Session processor for sending messages to the LLM.
    pub session_processor: Arc<SessionProcessor>,
    /// Non-hidden agents available for cycling via Shift+Tab.
    pub cycleable_agents: Vec<AgentInfo>,
    /// Slash-command autocomplete menu, shown when the input starts with `/`.
    pub slash_menu: Option<SlashMenuState>,
    /// C-007: lazily-loaded skill registry for slash-menu autocomplete. Loaded
    /// on first `/`-menu open (not per keystroke) so typing a prefix does not
    /// re-run `current_dir()` + `Config::load_for(&self.cwd_path)` + `SkillRegistry::load()`
    /// for every character. The working directory and skill directories do
    /// not change at runtime.
    pub cached_skill_registry: Option<codemason_agent::skill::SkillRegistry>,
    /// Slash commands contributed by enabled plugins (FR-031). Prompt commands
    /// carry their body; inline commands (`prompt: None`) run in the project's
    /// plugin host.
    pub plugin_commands: Vec<codemason_agent::plugin::PluginCommand>,
    /// The running plugins' commands `plugin_commands` was resolved with.
    pub(crate) running_plugin_commands: Vec<RunningPluginCommand>,
    /// Slash commands defined by `commands/*.md` files in the user-global
    /// config directory and the project's `.codemason/` directory.
    pub user_commands: Vec<codemason_agent::user_command::UserCommand>,
    /// File reference autocomplete menu, shown when `@` is typed.
    pub file_menu: Option<FileMenuState>,
    /// What the open `@` browser shows, read once when its folder was entered.
    pub(super) file_listing: Option<FileListing>,
    /// Optional spec manager for reading and updating specifications.
    /// Set when the user activates a spec via /spec activate.
    pub spec_manager: Option<Arc<codemason_specs::SpecManager>>,
    /// Startup timing measurements collected during main() and run_tui().
    pub startup_timings: Option<codemason_agent::StartupTimings>,
    /// Whether to show hidden files in the file menu.
    pub file_menu_show_hidden: bool,
    /// Cached project files for `@` autocomplete (lazily populated).
    pub project_files_cache: Option<Vec<std::path::PathBuf>>,
    /// Working directory used to build `project_files_cache`.
    pub project_files_cache_cwd: Option<std::path::PathBuf>,
    /// Number of indexed entries from the last cache refresh.
    pub project_files_cache_count: usize,
    /// Previously submitted input lines (oldest first).
    pub input_history: Vec<String>,
    /// Maximum number of entries the input queue may hold, resolved from the
    /// `input_queue_capacity` config field at startup and clamped to `1..=99`
    /// (spec `inputqueue` FR-015). Falls back to [`MAX_INPUT_QUEUE`].
    pub input_queue_capacity: usize,
    /// Whether the queue-control menu overlay (ALT-Q) is open (spec `inputqueue`
    /// FR-021). While open it renders the `Next` / `Stop` / `Clear` / `Show` menu
    /// and navigates with Up/Down/Enter; the input buffer, staged attachments,
    /// and running turn are left untouched (FR-022).
    pub queue_menu_open: bool,
    /// Selected row index within the queue-control menu: `0` = `Next`,
    /// `1` = `Stop`/`Resume`, `2` = `Clear`, `3` = `Show` (spec `inputqueue`
    /// FR-021; see [`QUEUE_MENU_ROW_NEXT`] and friends).
    pub queue_menu_selected: usize,
    /// Whether the scrollable queue-entry panel (opened by the queue-control
    /// menu's `Show` row) is displayed. While open it lists every queued entry
    /// oldest-first so the user can reorder or delete entries without leaving
    /// the chat screen; only `Esc` dismisses it.
    pub queue_show_open: bool,
    /// Highlighted entry index within the queue-entry panel. Clamped to the
    /// current queue length when displayed; reset to `0` every time the panel
    /// opens and when entries are removed.
    pub queue_show_selected: usize,
    /// Whether the `Clear the input queue?` confirmation dialog (opened by the
    /// queue-control menu's `Clear` row) is displayed (spec `inputqueue` FR-033).
    /// The queue is left untouched while it is open; it is emptied only after the
    /// user confirms with `Yes` (FR-037).
    pub queue_clear_confirm_open: bool,
    /// Selected option index within the `Clear the input queue?` confirmation
    /// dialog: [`QUEUE_CLEAR_CONFIRM_YES`] (`Yes`) or [`QUEUE_CLEAR_CONFIRM_NO`]
    /// (`No`) (spec `inputqueue` FR-033). Initialised to `No` and reset to it
    /// every time the dialog opens so a stray `Enter` cannot empty the queue
    /// (FR-034).
    pub queue_clear_confirm_selected: usize,
    /// Whether the single-button notice dialog is displayed.
    ///
    /// The dialog reports something that has no decision to make and offers one
    /// `OK` button, so nothing happens while it is open: it only names what went
    /// wrong. The session context menu's `Terminal` entry raises it when the
    /// session's worktree is gone.
    pub notice_open: bool,
    /// Title of the notice dialog, with its surrounding spaces.
    pub notice_title: String,
    /// The line stating what happened.
    pub notice_message: String,
    /// A secondary line, usually the value involved (a path, a branch).
    pub notice_detail: Option<String>,
    /// Whether the `Clear this project's memory?` confirmation dialog (opened by
    /// `/memory clear`) is displayed. No memory is removed while it is open; the
    /// store is emptied only after the user confirms with `Yes`.
    pub memory_clear_confirm_open: bool,
    /// Selected option index within the `Clear this project's memory?`
    /// confirmation dialog: [`MEMORY_CLEAR_CONFIRM_YES`] (`Yes`) or
    /// [`MEMORY_CLEAR_CONFIRM_NO`] (`No`). Initialised to `No` and reset to it
    /// every time the dialog opens so a stray `Enter` cannot clear memory.
    pub memory_clear_confirm_selected: usize,
    /// Whether the `Prune messages older than N days?` confirmation dialog
    /// (opened by `/db prune` without `--dry-run`) is displayed. Nothing is
    /// deleted while it is open; the prune runs only after the user confirms
    /// with `Yes`.
    pub db_prune_confirm_open: bool,
    /// Selected option index within the `Prune messages older than N days?`
    /// confirmation dialog: [`DB_PRUNE_CONFIRM_YES`] (`Yes`) or
    /// [`DB_PRUNE_CONFIRM_NO`] (`No`). Initialised to `No` and reset to it every
    /// time the dialog opens so a stray `Enter` cannot delete messages.
    pub db_prune_confirm_selected: usize,
    /// Retention window, in days, the armed `/db prune` dialog will apply.
    /// `None` while the dialog is closed; captured when it opens so the
    /// title and the confirmed action cannot disagree.
    pub db_prune_confirm_days: Option<u32>,
    /// Whether the `Delete every compaction summary?` confirmation dialog
    /// (opened by `/compact prune --all`) is displayed. Nothing is deleted
    /// while it is open; the delete runs only after the user confirms with
    /// `Yes`.
    pub compact_prune_confirm_open: bool,
    /// Selected option index within the `Delete every compaction summary?`
    /// confirmation dialog: [`COMPACT_PRUNE_CONFIRM_YES`] (`Yes`) or
    /// [`COMPACT_PRUNE_CONFIRM_NO`] (`No`). Initialised to `No` and reset to it
    /// every time the dialog opens so a stray `Enter` cannot delete summaries.
    pub compact_prune_confirm_selected: usize,
    /// Default retention window, in days, for `/db prune` when `--days` is
    /// omitted. Resolved once at startup from
    /// [`codemason_config::retention::RetentionConfig::message_days`] (the same
    /// value the startup prune in the CLI uses), so the slash command and the
    /// opt-in automatic prune agree on what "the configured window" means.
    pub db_retention_days: u32,
    /// Active plugin-store browser, present while the browse panel is open
    /// (spec `pluginstores` FR-007). `None` when no panel is showing (FR-012).
    /// While it is `Some`, the panel swallows every keystroke and locks the
    /// input field and the queue (FR-015).
    pub plugin_store: Option<PluginStoreBrowser>,
    /// How far the open plugin-store browser has consumed its store-cache slot
    /// ([`App::poll_store_cache`]). Reset to `None` on every open and close.
    pub plugin_store_view: Option<crate::app::CacheView>,
    /// Pending results from off-loop `ENTER` installs (spec `pluginstores`
    /// T-009; FR-006, FR-011, FR-025, FR-026).
    ///
    /// The spawned install worker (`App::spawn_plugin_store_install`) deposits
    /// the finished report here; the UI thread drains it in
    /// [`App::poll_plugin_store_install_result`], appends the report to the
    /// message window, records the footer notice, and (on success) re-derives
    /// the installed set so the newly installed row re-colours. The slot carries
    /// the store kind so a result that arrives after the panel was closed or
    /// switched stores is ignored rather than applied to the wrong browser.
    pub plugin_store_install_result: Arc<std::sync::Mutex<Vec<PluginStoreInstallResult>>>,
    /// Pending results from off-loop `/plugins stores --check` availability
    /// probes (spec `pluginstores` FR-031 `--check`).
    ///
    /// The spawned probe ([`App::begin_plugin_store_probe`]) contacts each store
    /// endpoint through the same injectable seam the browser uses and deposits
    /// the fully rendered report here; the UI thread drains it in
    /// [`App::poll_plugin_store_probe_result`] and appends it to the message
    /// window, so the multi-second network probe never blocks the event loop.
    pub plugin_store_probe_result: Arc<std::sync::Mutex<Vec<StoreProbeReport>>>,
    /// The injectable store-index fetch seam the browser drives (spec
    /// `pluginstores` T-019; FR-037).
    ///
    /// Defaults to the production HTTPS fetcher ([`codemason_plugins::default_fetcher`]),
    /// so the live launch path is unchanged. Tests replace it with an offline
    /// fixture fetcher ([`codemason_plugins::FixtureStoreFetcher`]) via
    /// [`App::set_plugin_store_fetcher`], so the default-endpoint browser
    /// behaviour can be exercised for both stores with no network access
    /// (FR-032, FR-037, NFR-003, NFR-004).
    pub plugin_store_fetcher: Arc<dyn StoreIndexFetcher>,
    /// In-memory cache of marketplace indexes (Codex and Claude plugin stores, the
    /// connector catalogue), filled by the background fetch and enrichment jobs
    /// ([`App::start_store_fetch`], [`App::prefetch_store_indexes`]).
    pub store_cache: crate::app::SharedStoreCache,
    /// The injectable manifest-metadata source the enrichment path drives (spec
    /// `pluginstores` FR-048).
    ///
    /// Defaults to the production HTTPS source
    /// ([`codemason_plugins::NetworkManifestSource`]), so the live launch path fetches
    /// each entry's own manifest to fill the version/description the store index
    /// omitted. Tests replace it with an offline implementation via
    /// [`App::set_manifest_source`], so the enrichment path can be exercised with no
    /// network access (NFR-003).
    pub store_manifest_source: Arc<dyn codemason_plugins::ManifestSource>,
    /// Active connector-catalogue browser, present while the `/connectors claude`
    /// browse panel is open. `None` when no panel is showing.
    ///
    /// Mirrors [`Self::plugin_store`]: while it is `Some`, the panel swallows
    /// every keystroke and locks the input field and the queue.
    pub connector_store: Option<CatalogueBrowser>,
    /// How far the open connector-catalogue browser has consumed the catalogue's
    /// store-cache slot ([`App::poll_store_cache`]). Reset to `None` on every
    /// open and close.
    pub connector_store_view: Option<crate::app::CacheView>,
    /// Pending results from off-loop `ENTER` installs.
    ///
    /// The spawned install worker
    /// deposits the finished report here; the UI thread drains it in
    /// [`App::poll_connector_catalogue_install_result`], appends the report to the
    /// message window, records the footer notice, and (on success) re-derives the
    /// installed set so the newly installed row re-colours.
    pub connector_catalogue_install_result:
        Arc<std::sync::Mutex<Vec<ConnectorCatalogueInstallResult>>>,
    /// The injectable manifest-metadata source the catalogue enrichment drives
    /// (spec `connectors` FR-044).
    ///
    /// Defaults to the production HTTPS source, so the live launch path fetches
    /// each entry's own manifest to fill the description the catalogue omitted.
    /// Tests replace it with an offline implementation via
    /// [`App::set_catalogue_manifest_source`], so the enrichment path can be
    /// exercised with no network access (NFR-003).
    pub catalogue_manifest_source: Arc<dyn codemason_connectors::catalogue_enrich::ManifestSource>,
    /// The `/backend` switcher panel state, present while it is open
    /// (spec `openhands` FR-008). `None` when no panel is showing; while it is
    /// `Some` the panel swallows every keystroke and locks the input field.
    pub backend_panel: Option<BackendPanelState>,
    /// The Sandboxes panel (`/sandboxes`), present while it is open. Boxed to
    /// keep `App` small.
    pub sandbox_panel: Option<Box<super::SandboxPanel>>,
    /// The dialog of the `DESK` switch.
    pub(super) desk_dialog: Box<super::desk::DeskDialog>,
    /// The background work of that panel and of `/sandboxes`. Boxed as well.
    pub sandbox_jobs: Box<super::SandboxJobs>,
    /// Whether the log panel is visible.
    pub show_log: bool,
    /// Whether the TASKS side panel is visible.
    pub show_tasks_panel: bool,
    /// Whether the Memory panel is visible (toggled via Alt+M).
    pub show_memory: bool,
    /// Whether the Context panel is visible (toggled via Alt+C).
    pub show_context_panel: bool,
    /// Whether the Auto-fix panel is visible (toggled via Alt+X).
    pub show_autofix_panel: bool,
    /// The panels in windows of their own; see `App::note_panels_in_windows`.
    pub(crate) panels_in_windows: crate::app::PanelsInWindows,
    /// The Auto-fix panel's last read: the watched requests and the
    /// watcher's state, refreshed by `App::refresh_autofix_panel` while the
    /// panel is shown so a frame only draws.
    pub autofix_panel: crate::autofix_panel::AutofixPanelView,
    /// The Auto-fix panel's next read, while a worker thread is making it and
    /// after it has finished but before the pass has applied it.
    ///
    /// The worker holds a clone of this `Arc` for as long as it reads, so
    /// `Arc::strong_count > 1` is exactly "a read is in flight" and
    /// [`App::has_pending_work`] counts it: the pass is what moves a finished
    /// read into `autofix_panel`, so the window must not sleep while one is
    /// outstanding.
    pub autofix_panel_read: Arc<std::sync::Mutex<Option<crate::autofix_panel::PanelRead>>>,
    /// When the Auto-fix panel was last refreshed, which paces the refresh.
    pub autofix_panel_read_at: Option<std::time::Instant>,
    /// The workflow pane, kept current by [`App::refresh_workflow_pane`].
    /// Boxed, because futures that hold an `App` by value are large already.
    pub workflow_pane: Box<crate::workflow_pane::WorkflowPane>,
    /// The workflow editor, kept current by the housekeeping pass. Boxed for
    /// the same reason.
    pub workflow_editor: Box<super::workflow_editor::WorkflowEditor>,
    /// The workflows that a new scheduled job could run. Boxed for the same reason.
    pub(super) workflow_choices: Box<super::scheduled_workflow::WorkflowChoices>,
    /// Which of the two the Workflow tab shows.
    pub workflow_side: crate::workflow_pane::WorkflowSide,
    /// The workflows that are not in the three fields above, and which one is.
    pub(super) workflow_windows: super::workflow_windows::WorkflowWindows,
    /// The drafts of agents that wait, and the requests of their tools.
    pub(super) workflow_drafting: super::workflow_drafting::WorkflowDrafting,
    /// How far a quit is that concerns more than the workflow of the main tab.
    pub(super) quitting: super::quit_workflows::Quitting,
    /// The approvals that runs followed here wait for: the session of the run
    /// and the id of the step.
    pub(crate) workflow_approvals: std::collections::BTreeSet<(String, String)>,
    /// What is typed in forms of workflow runs that are not sent yet. It is here and not
    /// in a pane, so that it outlives a change of step, run and window.
    pub workflow_forms: crate::workflow_pane::FormDrafts,
    /// Set when a person has opened or selected a session since the last
    /// [`App::take_transcript_request`].
    pub(crate) transcript_request: Option<super::workflow_tab::TranscriptRequest>,
    /// Log entries displayed in the log panel.
    pub log_entries: Vec<LogEntry>,
    /// Per-entry line cache for the log panel, mirroring
    /// `message_line_cache`.  Each entry holds the rendered `Line` values
    /// for one log entry so the render path avoids rebuilding all lines
    /// from scratch every frame.
    pub log_line_cache: Vec<LogLineGroup>,
    /// Monotonically increasing counter incremented whenever a log entry is
    /// pushed. Each entry's `LogLineGroup.version` records the counter value
    /// when it was last rendered, so a new entry only invalidates the newly
    /// added group rather than the entire cache (C-008).
    pub log_seq: u64,
    /// How many of the first [`Self::log_entries`] the spool file has already.
    pub(crate) log_spooled: usize,
    /// Optional file path used to spool log-panel contents when it is visible.
    pub log_window_path: Option<std::path::PathBuf>,
    /// Scroll offset for the log panel (lines from bottom).
    pub log_scroll_offset: u16,
    /// Scroll offset for the TODO Tasks panel (lines from top: the panel lists
    /// the active task first).
    pub tasks_scroll_offset: u16,
    /// Scroll offset for the Memory panel (lines from top).
    pub memory_scroll_offset: u16,
    /// Scroll offset for the Context panel (lines from top).
    pub context_scroll_offset: u16,
    /// Scroll offset for the Auto-fix panel (lines from top).
    ///
    /// It is the pane's one scroll position: the GUI reports back where its
    /// scroll area settled after a wheel, a scroll-bar drag or a keyboard step,
    /// so the two are never two positions.
    pub autofix_scroll_offset: u16,
    /// How far the Auto-fix pane can actually scroll, in the same rows as
    /// `autofix_scroll_offset`, as the last frame that drew it measured it.
    ///
    /// The pane's geometry belongs to the GUI, so this is the only exact
    /// bound there is; `None` means no frame has drawn the pane (a headless
    /// run, or one that has not shown it yet), and the scroll keys fall back
    /// to counting the view's text lines.
    pub autofix_scroll_max: Option<u16>,
    /// Active scrollbar drag, if any.
    pub scrollbar_drag: Option<ScrollbarDragPane>,
    /// Active text selection, if any.
    pub text_selection: Option<TextSelection>,
    /// Cached memory rows for the Memory side panel so the render path
    /// does not issue N+1 SQLite queries every frame.  Refreshed only when
    /// `memory_cache_dirty` is `true`.
    pub memory_cache_entries: Vec<codemason_storage::storage::MemoryRow>,
    /// Tags of each cached memory row, keyed by memory id, read in one batch
    /// with `memory_cache_entries` (`App::refresh_memory_cache`).
    pub memory_cache_tags: std::collections::HashMap<i64, Vec<String>>,
    /// Cached memory count (avoiding a separate `count_memories_for_project`
    /// SQLite call every frame).
    pub memory_cache_count: u64,
    /// `true` when `memory_cache_*` is stale and needs a SQLite refresh on
    /// the next `refresh_memory_cache` call.
    pub memory_cache_dirty: bool,
    /// Index of the currently selected memory row in the Alt+M panel (cursor).
    pub memory_cursor: usize,
    /// Number of selectable memory rows last rendered in the panel.
    pub memory_row_count: usize,
    /// Open overlay showing the full content of a selected memory.
    pub memory_view: Option<MemoryViewState>,
    /// Pending confirmation for deleting a memory from the panel.
    pub pending_memory_delete: Option<PendingMemoryDelete>,
    /// Plain-text lines from the last Context pane render (for copy).
    pub context_content_lines: Vec<String>,
    /// MCP server display list for `/mcp` and `/plugins list`: the configured
    /// `mcp` section plus every server an enabled plugin bridges (ids
    /// `<plugin-id>.<server>`), with the live status and tool list adopted from
    /// the shared `McpClient`. `/mcp` lists each server with its tool COUNT (the
    /// names are the model-facing surface, reachable via `/tools`);
    /// `/plugins list --mcp` prints the full per-server tool names.
    pub mcp_servers: Vec<McpServer>,
    /// Live MCP connection status per server id, fed by
    /// `Event::McpStatusChanged` from the background connect loop. The
    /// `mcp_servers` display list only tracks a status for a server it has
    /// seen before, so without this the `/mcp` list shows a freshly connected
    /// startup server as `disabled` (BUG-001).
    pub mcp_status_map: std::collections::HashMap<String, codemason_agent::mcp::McpStatus>,
    /// True once the shared `McpClient` has been read into `mcp_servers`.
    ///
    /// The startup MCP connect loop in `src/main.rs` publishes its
    /// `McpStatusChanged` events from a task spawned before the TUI subscribes
    /// to the event bus, so those events can be lost. The client itself is the
    /// authoritative record; this latch stops the housekeeping pass re-reading
    /// it on every wake once it has been adopted.
    pub mcp_client_adopted: bool,
    /// True once the per-server `[mcp] Starting/Connected/Failed` report has been
    /// printed to the message window.
    ///
    /// Startup no longer blocks on the connect loop, so the report is emitted
    /// from the `initialized` sentinel once the loop settles every server. This
    /// latch keeps it a one-shot: the sentinel can arrive again on a later live
    /// restart, and the report must not be re-appended.
    pub mcp_startup_reported: bool,
    /// Persisted global enable state per MCP server id (the
    /// `mcp_state.json` ledger): `true` enabled, `false` disabled. An id absent
    /// from the map is enabled, so a newly added server shows as enabled.
    pub mcp_enabled_map: std::collections::HashMap<String, bool>,
    /// The MCP management dialog (spec `mcpmanage` FR-001): its tab, rows,
    /// discovered-server list and add form. `None` while it is closed.
    ///
    /// Boxed on purpose: the state is a few hundred bytes of lists and form
    /// fields, and holding it inline grew `App` enough to push every future that
    /// owns an `App` past clippy's 16 KiB `large_futures` threshold (the GUI
    /// launcher and several tests). One indirection here is cheaper than a
    /// `Box::pin` at every such call site, and the dialog is closed most of the
    /// time anyway.
    pub mcp_manager: Option<Box<super::mcp_servers::McpServersState>>,
    /// Optional code index for codebase search and symbol lookup.
    pub code_index: Option<Arc<codemason_codeindex::CodeIndex>>,
    /// Whether code indexing is enabled in configuration.
    pub code_index_enabled: bool,
    /// When the cached stats were last refreshed.
    pub code_index_stats_last_refresh: std::time::Instant,
    /// True when the background indexer holds the store/FTS locks.
    pub code_index_busy: bool,
    /// True while the codeindex semantic graph is being (re)built. Latched
    /// from the lock-free `CodeIndex::graph_busy` atomic by
    /// `refresh_code_index_stats` and rendered as a status-bar indicator.
    pub code_index_graph_busy: bool,
    /// True while a TUI-spawned codeindex graph build is running; guards
    /// against a second `/codeindex graph build` overlapping the first.
    pub code_index_graph_spawned: bool,
    /// True while a TUI-spawned codeindex full reindex is running; guards
    /// against overlapping `/codeindex reindex` commands.
    pub code_index_reindex_spawned: bool,
    /// The research manager for the current project, kept across `/research`
    /// commands so its item cache stays warm (R-18). Rebuilt when the
    /// project's research root changes.
    pub research_manager: Option<codemason_research::ResearchManager>,
    /// Completion result from an off-thread codeindex graph build or full
    /// reindex: `(message, status)` on success - the rendered assistant text
    /// plus the status-bar line - or the error text. Drained by
    /// `poll_codeindex_bg_result` on the UI thread. The tuple replaces an
    /// earlier `"\n\nSTATUS:"` string marker, which any message text
    /// containing that marker could corrupt.
    pub code_index_bg_result: Arc<std::sync::Mutex<Option<Result<(String, String), String>>>>,
    /// Active file watcher + background worker session for the code index.
    pub code_index_watch_session: Option<codemason_codeindex::WatchSession>,
    /// Receives the background code-index startup result
    /// ([`App::start_background_services`]); `None` once applied.
    pub(super) code_index_startup_rx:
        Option<tokio::sync::mpsc::UnboundedReceiver<super::startup::CodeIndexStartupResult>>,
    /// Fallback one-shot reindex thread, when the code-index watcher could
    /// not start; detached on quit.
    pub(crate) code_index_fallback_thread: Option<std::thread::JoinHandle<()>>,
    /// The receiving end of the processor's MCP notification queue, taken at
    /// startup and drained on the housekeeping tick (piegap FR-003).
    pub mcp_notification_rx:
        Option<tokio::sync::mpsc::Receiver<codemason_agent::trigger::McpNotification>>,
    /// The latest background run each server's notification started, by
    /// server id; another `inject_and_run` waits until it ends.
    pub mcp_notification_runs: std::collections::HashMap<String, String>,
    /// Dedup and cycle suppression shared by every MCP notification.
    pub mcp_notification_runtime: codemason_agent::trigger::TriggerRuntime,
    /// The dynamic trigger rule poller started at launch; stopped on quit.
    pub trigger_poller: Option<super::trigger_poller::TriggerPollerHandle>,
    /// The one scheduled job engine of this process, also used by `/webapi`.
    pub job_engine: Arc<codemason_agent::scheduled::JobEngine>,
    /// Keeps the engine's loop going from launch on; stopped on quit.
    pub job_engine_handle: Option<codemason_agent::scheduled::EngineHandle>,
    /// Cleans up hosted sandboxes from launch on; ended on quit.
    pub sandbox_janitor: Option<codemason_agent::backend::hosted::janitor::SandboxJanitor>,
    /// The turns that `/cost` can know before they are stored, of every session.
    pub(super) unstored_costs: super::unstored_costs::UnstoredCosts,
    /// The figures of the Ollama Cloud account, which `/cost` asks for.
    pub(super) ollama_account: super::ollama_account::AccountCheck,
    /// Where the list prices are downloaded from; `None`: they are not.
    pub(super) price_source: Option<codemason_agent::cost::RefreshSource>,
    /// Downloads the list prices once a day from launch on; aborted on quit.
    pub price_refresh: Option<tokio::task::JoinHandle<()>>,
    /// Active MCP discovery dialog, if any.
    pub mcp_discover: Option<McpDiscoverState>,
    /// Active `/plugins list` dialog, if any (spec `plugins` FR-009).
    pub plugins_list: Option<PluginsListState>,
    /// Active `/loop` setup dialog, if any (spec `agentloop` T-014).
    pub loop_setup: Option<super::loop_dialog::LoopSetupState>,
    /// Draft values of a cancelled `/loop` setup dialog, restored on
    /// re-open (FR-004: Esc cancels without starting and keeps values).
    pub loop_setup_draft: Option<super::loop_dialog::LoopSetupState>,
    /// Path to the SQLite storage database.
    pub db_path: std::path::PathBuf,
    /// Maps tool call IDs to their `(short_session_id, step_number, sub_step)` for log/message correlation.    /// Step number comes from EventBus; sub_step is per-tool-call within a step.
    pub tool_step_map: HashMap<String, (String, u32, u32)>,
    /// Pending tool call args received before the ToolCallStart event. Some providers
    /// may emit args/result events before the start event; store them here and apply
    /// when the ToolCallStart arrives.
    pub pending_tool_args: HashMap<String, String>,
    /// Tracks the last seen step number for each session (to detect step changes).
    pub last_step_per_session: HashMap<String, u32>,
    /// Tracks the current sub-step counter for each session (resets when step changes).
    pub substep_counter_per_session: HashMap<String, u32>,
    /// Maps short session IDs (`short_sid`) to display agent names.
    /// Display names are "ag\[nnn\]" (auto-allocated) or the actual agent name if available.
    pub sid_to_display_name: HashMap<String, String>,
    /// Active background sub-agent tasks (F14).
    pub active_tasks: Vec<codemason_agent::task::TaskEntry>,
    /// Parent session of every sub-agent child session spawned while any
    /// sub-agent is running, so the Sessions tree can hang a running
    /// grandchild under its nearest listed ancestor after its own parent
    /// task has finished. Once no sub-agent runs, only what is above those in
    /// [`Self::agents_history`] stays.
    pub subagent_parents: HashMap<String, String>,
    /// Which session shows each workflow run this process advances or has
    /// parked, by the run's own session.
    pub workflow_runs: HashMap<String, WorkflowRunLink>,
    /// The sessions of running workflow steps: the run's session, and the
    /// label `workflow / step (run id)` that names the step in a permission
    /// prompt.
    pub workflow_steps: HashMap<String, (String, String)>,
    /// Child sessions of sub-agents that finished since the last cleanup;
    /// their parked views are closed by `close_finished_subagent_views`,
    /// outside any background view swap.
    pub(crate) finished_subagent_views: Vec<String>,
    /// Team-leader sessions with a detached resume turn still starting; a
    /// second prompt to one is held until its outcome is drained, so one
    /// session never runs two turns at once.
    pub(crate) leader_resumes: HashSet<String>,
    /// Outcomes of finished resume launches, drained by `poll_timers`.
    pub(super) leader_resume_outcomes:
        Arc<std::sync::Mutex<Vec<crate::app::sessions::LeaderResumeOutcome>>>,
    /// Bounded history of recently finished sub-agent tasks, newest first
    /// (spec `agentssetup` FR-021, FR-028, FR-036).
    ///
    /// A finished task's live row is dropped from [`App::active_tasks`], so
    /// the panel would otherwise lose every trace of it. Each terminal event
    /// records the row here *before* the live row is removed (FR-028), which
    /// is what keeps "an already-painted task is never lost from both
    /// sections" true. The deque is capped by [`App::agents_history_cap`] so
    /// the panel's memory cost stays constant in the number of tasks ever
    /// spawned (NFR-004).
    pub agents_history: std::collections::VecDeque<CompletedTaskRow>,
    /// Maximum number of rows [`App::agents_history`] retains, resolved from
    /// `agents.completed_history` at startup (spec `agentssetup` FR-036,
    /// NFR-004).
    pub agents_history_cap: usize,
    /// Child sessions of sub-agents deleted from the Sessions pane while
    /// their task was still stopping; each is deleted once its task has
    /// left [`App::active_tasks`] ([`crate::agent_rows::poll_pending_deletes`]).
    pub pending_agent_deletes: Vec<String>,
    /// Failures of Sessions pane agent actions that ran on the runtime
    /// (a teammate suspend the manager refused, a team directory that could
    /// not be removed), shown on the status line by
    /// [`crate::agent_rows::poll_row_action_errors`].
    pub row_action_errors: crate::agent_rows::RowActionErrors,
    /// Shared lag counter incremented by the TUI's event-bus bridge task
    /// whenever the broadcast channel reports `Lagged` (events dropped).
    /// `poll_active_tasks_reconcile` watches this for changes to trigger a
    /// registry-backed repair of `active_tasks`.
    pub tui_event_lag: Arc<std::sync::atomic::AtomicU64>,
    /// Last value of `tui_event_lag` seen by the reconcile poll.
    pub seen_event_lag: u64,
    /// Deposit slot for the task-registry snapshot fetched off-thread after
    /// a lag burst; adopted by `poll_active_tasks_reconcile`.
    pub active_tasks_reconcile_result:
        Arc<std::sync::Mutex<Option<Vec<codemason_agent::task::TaskEntry>>>>,
    /// Last wall-clock time the reconcile poll started a snapshot fetch.
    /// Drives the periodic (lag-independent) trigger so the panel self-heals
    /// even when no `Lagged` was observed.
    pub active_tasks_reconcile_last: std::time::Instant,
    /// Whether a reconcile snapshot fetch is currently in flight.
    pub active_tasks_reconcile_inflight: bool,
    /// Active background shell tasks spawned via the `bg` tool (M3).
    pub bg_tasks: Vec<BgTaskView>,
    /// Whether the keybindings help panel is currently visible.
    pub show_shortcuts: bool,
    /// Whether a prompt is out in an external editor (`/editor`): that of
    /// `external_editor_owner`, which is locked meanwhile.
    pub external_editor_open: bool,
    /// Whether an Esc that reaches the input handler may stop a running
    /// turn. Always `true` in the TUI, where the prompt owns the keyboard.
    /// The GUI sets it for each key it forwards: `true` only for an Esc
    /// typed into the focused prompt or chosen as the Stop command, so an
    /// Esc pressed elsewhere or sent by a dialog to close itself never
    /// cancels the turn.
    pub esc_stops_turn: bool,
    /// The session whose prompt is out in the external editor, so the result
    /// goes back to that session even when another one is focused by then.
    pub(crate) external_editor_owner: Option<super::SessionOrigin>,
    /// Whether this frontend draws the keybindings help panel. When `false`,
    /// `?` on an empty prompt is typed like any other character instead of
    /// opening an invisible, input-locking panel. Defaults to `true`.
    pub shortcuts_panel_enabled: bool,
    /// Whether Ctrl+C has armed a guarded keyboard exit sequence.
    pub quit_armed: bool,
    /// Whether the quit confirmation is displayed, armed by `/quit`, `/exit`,
    /// the File tab's `Quit` or a window close while a turn runs
    /// ([`App::request_quit`]). Nothing stops while it is open; the app quits
    /// only on an explicit `Quit` ([`App::quit_confirm_accept`]).
    pub quit_confirm_open: bool,
    /// Selected option index within the quit confirmation:
    /// [`QUIT_CONFIRM_QUIT`] (`Quit`) or [`QUIT_CONFIRM_CANCEL`] (`Cancel`).
    /// Initialised to `Cancel` and reset to it every time the dialog opens so
    /// a stray `Enter` cannot quit.
    pub quit_confirm_selected: usize,
    /// How many times the quit confirmation was opened
    /// ([`App::quit_confirm_number`]).
    pub(crate) quit_confirm_openings: u64,
    /// How many times quitting has asked about all workflows
    /// ([`QuitWorkflows::number`](super::QuitWorkflows::number)).
    pub(crate) quit_questions: u64,
    /// The clock the permission answer guard reads, when a test froze it
    /// (`App::advance_permission_clock_for_tests`); `None` reads the real clock.
    pub(crate) permission_clock: Option<std::time::Instant>,
    /// Active right-click context menu, if any.
    pub context_menu: Option<ContextMenuState>,
    /// The text of the message a transcript context menu was opened on,
    /// for its Copy as Markdown and Quote in reply items.
    pub context_menu_message: Option<String>,
    /// Path to the persistent input history file.
    pub history_file_path: Option<std::path::PathBuf>,
    /// Active history picker dialog, if any.
    pub history_picker: Option<HistoryPickerState>,
    /// The `/theme` picker overlay, while it is open.
    pub theme_picker: Option<ThemePickerState>,
    /// The theme editor overlay, while it is open.
    pub theme_editor: Option<ThemeEditorState>,
    /// The command palette, while it is open.
    pub palette: Option<crate::palette::PaletteState>,
    /// The actions that the frontend has been asked to run, and by which
    /// session, oldest first ([`App::take_frontend_action`]).
    pub(crate) frontend_actions: std::collections::VecDeque<(String, super::SessionOrigin)>,
    /// Active config-save picker dialog (`/config list`), if any.
    pub config_save_picker: Option<ConfigSavePickerState>,
    /// Custom agent definitions loaded from disk at startup.
    pub custom_agent_defs: Vec<CustomAgentDef>,
    /// Diagnostics from custom agent loading (parse errors, validation failures, collisions).
    pub custom_agent_diagnostics: Vec<String>,
    /// Whether the Teams panel is visible in the sidebar.
    pub show_teams: bool,
    /// In-flight sub-agent launches on the shared launch set
    /// (spec `agentssetup` D3).
    ///
    /// Every TUI launch path registers here through
    /// `App::begin_subagent_launch`, which refuses (naming the busy ids) once
    /// [`App::subagent_launch_cap`] launches are in flight. The entry is removed
    /// when its outcome is drained by [`App::poll_subagent_launch_results`], so
    /// this is the single "already launching" guard the `/spawn` command used to
    /// hand-roll with its own result slot.
    pub subagent_launches: Vec<SubagentLaunch>,
    /// Completed launch outcomes awaiting the next poll pass (D3).
    ///
    /// The worker that runs one launch deposits its outcome here under the
    /// [`SubagentLaunch`] id, so the shared queue is behind a mutex rather than
    /// owned by the event loop; [`App::poll_subagent_launch_results`] drains it.
    pub subagent_launch_results: Arc<std::sync::Mutex<Vec<SubagentLaunchOutcome>>>,
    /// Startup notices produced off the event loop (a new session's
    /// instruction-file discovery), each with the id of the session it is
    /// about, waiting for [`App::poll_startup_notices`] to write them to the
    /// log.
    pub startup_notices: Arc<std::sync::Mutex<Vec<(String, String)>>>,
    /// Cap on concurrently in-flight launches, from
    /// `Config::effective_agents_max_launching` (D3).
    pub subagent_launch_cap: usize,
    /// Monotonic id source for [`App::subagent_launches`] (D3).
    pub next_subagent_launch_id: u64,
    /// Pending result from a background `/bench run`.
    pub bench_result:
        Arc<std::sync::Mutex<Option<Result<codemason_bench::BenchRunOutcome, String>>>>,
    /// Active output overlay state.
    pub output_view: Option<OutputViewState>,
    /// Active `/research open` markdown viewer overlay state.
    pub research_view: Option<ResearchViewState>,
    /// The Research menu's List dialog: the rows its last scan read and the
    /// `research/` folder they are from, `None` while a scan is running and while
    /// the dialog is closed.
    ///
    /// [`App::open_research_list`] clears this and reads the project's items on
    /// the blocking pool, so the frame that opens the dialog does not wait for
    /// the whole collection to be opened; [`App::poll_research_list`] puts the
    /// rows back, and the dialog draws them.
    pub research_list_rows: Option<crate::app::research_menu::ResearchListScan>,
    /// Where [`App::open_research_list`]'s scan deposits the rows it read, for
    /// [`App::poll_research_list`] to apply.
    pub research_list_scan:
        Arc<std::sync::Mutex<Option<crate::app::research_menu::ResearchListScan>>>,
    /// The items of this project's runs that were live at the last housekeeping
    /// pass, those without a card included: when one is gone, a run has finished
    /// and the List's rows are read again so its row shows the status it wrote to
    /// disk.
    pub research_list_live: std::collections::BTreeSet<String>,
    /// This project's items that something in the process held at the last
    /// housekeeping pass, for [`App::research_claimed`].
    pub research_list_claimed: Vec<String>,
    /// Active benchmark task ID.
    pub active_bench_task_id: Option<String>,
    /// Human-readable summary for the active benchmark task.
    pub active_bench_summary: Option<String>,
    /// UTC timestamp when the active benchmark task started.
    pub active_bench_started_at: Option<chrono::DateTime<chrono::Utc>>,
    /// Cancellation flag for the active benchmark run.
    pub active_bench_cancel: Option<Arc<AtomicBool>>,
    /// Shared progress snapshot for the active benchmark run.
    pub active_bench_progress: Option<codemason_bench::BenchProgressHandle>,
    /// Last benchmark status summary.
    pub bench_last_summary: Option<String>,
    /// Last workbook paths produced by `/bench run`.
    pub bench_last_workbooks: Vec<std::path::PathBuf>,
    /// UTC timestamp for the most recent completed benchmark run.
    pub bench_last_finished_at: Option<chrono::DateTime<chrono::Utc>>,
    /// Mock benchmark outputs used by tests to avoid live provider calls.
    pub bench_mock_outputs: Option<Vec<String>>,
    /// Shared progress lines from the foreground `/new` scaffold worker
    /// (T-013/FR-014). The worker appends one line per scaffold step while
    /// the UI thread drains them into the in-place-updated progress message;
    /// the shared buffer is what keeps streamed steps visible without
    /// blocking the event loop on the file-emission / git / remote work.
    pub newproj_progress: Arc<std::sync::Mutex<Vec<String>>>,
    /// Rendered progress-panel text for the active scaffold run (T-013).
    /// Updated on the UI thread; the message identified by
    /// [`App::newproj_progress_slug`](Self::newproj_progress_slug) is
    /// replaced in place so steps stream instead of stacking messages.
    pub newproj_progress_text: Option<String>,
    /// First-line tag (`Scaffolding `slug`...`) of the active scaffold
    /// progress message (T-013). Used for the in-place message lookup.
    pub newproj_progress_slug: Option<String>,
    /// Pending `/new` scaffold outcome (T-013/FR-014): `Ok((FR-011 summary
    /// text, stack warning note))` on completion, `Err(message)` on an
    /// emission failure. Deposited by the worker thread, drained by
    /// `poll_newproj_result` on the UI thread.
    pub newproj_result: Arc<std::sync::Mutex<Option<Result<(String, String), String>>>>,
    /// True while the `/new` scaffold worker thread is running (T-013).
    pub newproj_running: bool,
    /// Shared progress lines from the `/spec govcreate` worker (T-013,
    /// FR-015). The worker appends one rendered [`GovCreateProgress`] line
    /// per stage boundary; the UI thread drains them into the
    /// in-place-updated progress message.
    ///
    /// [`GovCreateProgress`]: codemason_tools_extended::archdoc::govcreate_run::GovCreateProgress
    pub govcreate_progress: Arc<std::sync::Mutex<Vec<String>>>,
    /// Rendered progress-panel text for the active govcreate run (T-013).
    pub govcreate_progress_text: Option<String>,
    /// First-line tag of the active govcreate progress message (T-013),
    /// used for the in-place message lookup.
    pub govcreate_progress_slug: Option<String>,
    /// Pending `/spec govcreate` outcome deposited by the worker thread and
    /// drained by `poll_govcreate_result` (T-013).
    pub govcreate_result:
        Arc<std::sync::Mutex<Option<codemason_tools_extended::archdoc::GovCreateRunReport>>>,
    /// True while the `/spec govcreate` worker thread is running (T-013).
    pub govcreate_running: bool,
    /// Cancellation handle for the active `/spec govcreate` run (T-014,
    /// FR-019). Stored per-run so the Escape path (`poll_govcreate_cancel`,
    /// reached by `InputAction::CancelAgent`) can signal the worker at the
    /// next stage boundary; the runner then reports a `Cancelled` outcome and
    /// stops before writing spec files.
    pub govcreate_cancel: std::sync::Arc<
        std::sync::Mutex<Option<codemason_tools_extended::archdoc::CancellationToken>>,
    >,
    /// Finished `/websearch test` and `/websearch search` reports, in the
    /// order they completed. Each spawned task pushes one entry and
    /// `poll_websearch_test_result` drains them all on the UI thread, so the
    /// acknowledgement renders immediately, two runs that finish between
    /// polls are both shown, and each report lands in the session that
    /// asked for it (UI-03).
    pub websearch_test_result: Arc<std::sync::Mutex<Vec<WebsearchReport>>>,
    /// Whether input history has been modified since last save.
    pub history_dirty: bool,
    /// Skip the next [`App::add_to_history`] call. Set while a queued entry is
    /// dispatched: it was recorded when it was queued (inputqueue FR-003), so
    /// recording it again would duplicate it behind later queued entries.
    pub(crate) suppress_next_history_entry: bool,
    /// What this window last read from or wrote to the history file, and the
    /// entries it added since then (UI-02). A save that finds the file
    /// changed by another window appends only those entries to it instead of
    /// overwriting it. Shared with the background flush, which updates it.
    pub(crate) history_sync: Arc<std::sync::Mutex<HistorySync>>,
    /// Deadline after which a dirty history should be flushed to disk.
    /// Set on the first modification; cleared after each flush.
    pub history_save_deadline: Option<std::time::Instant>,
    /// Cache for rendered markdown output, keyed by FNV-style hash of input text.
    /// Cleared when messages change.
    pub md_render_cache: LruCache<u64, String>,
    /// Long-lived markdown-rendering worker thread (FR-010).
    ///
    /// The worker receives `(html, response_sender)` pairs via an mpsc channel
    /// and runs `html2text::from_read` on each, returning the result.  This
    /// eliminates the per-cache-miss `std::thread::spawn` overhead that the
    /// previous implementation incurred on every streaming text delta.
    pub md_worker: crate::app::MdWorker,

    // -- Message timeline line cache (FR-003, FR-006) ------------------------
    /// PERF-045: instant of the last housekeeping-poll pass.  The cheap,
    /// periodic `poll_*`/`refresh_*` jobs are gated behind
    /// [`HOUSEKEEPING_INTERVAL`] so a wake that only drained a keystroke does
    /// not run them all.
    pub jobs_last_poll: std::time::Instant,
    /// PERF-045: number of housekeeping passes executed.  Exposed so tests
    /// (and future metrics) can confirm that rapid wakes are skipped.
    pub housekeeping_runs: u64,

    // -- Autopilot (M2 Task 2.1) ---------------------------------------------

    // -- /spec impl sequential driver ----------------------------------------

    // -- Processing timing (for log breakdown) -------------------------------

    // -- Plan approval (M2 Task 2.2) ----------------------------------------    /// When Some, the plan approval overlay is shown. Holds the plan text and

    // -- Agent role mode (M2 Task 2.3) ---------------------------------------
    /// Running HTTP API server handle. `None` when the server is disabled (default).
    pub webapi_server: Option<tokio::task::JoinHandle<()>>,
    /// Address the HTTP API server is bound to.
    pub webapi_addr: String,
    /// Bearer token for the HTTP API. Randomly generated on `/webapi enable`.
    pub webapi_token: Option<String>,

    // -- Memory status (M7-T3) -------------------------------------------------
    /// The theme the user picked; `/theme` changes it and the frontend
    /// restyles from it on its next frame.
    pub theme: crate::theme_tokens::ThemeSelection,
    /// Transcript verbosity and thinking display; `/verbosity` and
    /// `/thinking-display` change them.
    pub transcript_prefs: crate::transcript_prefs::TranscriptPrefs,
    /// The Diff pane: the files a transcript diff opened, and where the
    /// reader is in them.
    pub diff_pane: crate::diff_view::DiffPaneState,
    /// The themes that can be picked: built-in, user and project themes.
    pub themes: crate::theme_tokens::ThemeCatalog,
    /// Whether mouse input is enabled (default: true). Set to false for
    /// keyboard-only accessibility mode.
    pub mouse_enabled: bool,
    /// Status message history for tracking recent status messages
    pub status_history: StatusHistory,
    /// Paths of configuration files that were loaded at startup (displayed in message window).
    pub config_paths: Vec<std::path::PathBuf>,

    // -- Router status (FR-044-FR-049) ----------------------------------------
    /// Whether the router provider is the active provider and routing is enabled.
    pub router_enabled: bool,
    /// Stashed router draft configuration used to preserve cluster edits while
    /// a sub-dialog (e.g. the model picker) is open.
    pub router_draft_config: Option<codemason_llm::providers::router_config::RouterConfig>,
    /// Stashed provider list used to repopulate the router setup left pane after
    /// returning from the model picker sub-dialog.
    pub router_draft_providers: Vec<ConfiguredProvider>,
    /// Stashed selected provider IDs used to preserve the router setup palette
    /// after returning from the model picker sub-dialog.
    pub router_draft_selected_ids: Vec<String>,
    /// Pending confirmation for saving the current router draft configuration.
    pub pending_router_save: Option<codemason_llm::providers::router_config::RouterConfig>,
    /// Pending destructive row-action confirmation (spec `agentui` T-009,
    /// FR-036, FR-037, FR-040): `Some` while the `Yes`/`No` dialog naming the
    /// target and the action is displayed over the Agents/Teams windows.
    ///
    /// The dialog only arms the request - the suspension, termination or
    /// shutdown runs in [`App::row_action_confirm_accept`] on an explicit
    /// `Yes`; `No` / `Esc` (or clicking `No`) dismiss and leave the row
    /// untouched (FR-069).
    pub row_action_confirm: Option<PendingRowAction>,

    // -- Research progress (`/research create`) -------------------------------
    /// Live progress trackers for all running/completed `/research create`
    /// runs. Each `/research create` invocation pushes a new tracker here so
    /// the results of older research runs remain visible in the message
    /// window instead of being overwritten by the latest run.
    pub research_progress: Vec<crate::research_progress::ResearchProgress>,
    /// Names of `/research` runs (create, update, continue, cluster, deck)
    /// whose background task is still running. A second run for a live name
    /// is refused, because progress events are keyed by item name and two
    /// overlapping runs would write into one tracker. Each run's task holds a
    /// guard that removes its name when the task ends, so the set never
    /// depends on a final progress event arriving.
    pub research_live_runs: std::sync::Arc<std::sync::Mutex<std::collections::HashSet<String>>>,
    /// The cancel handle of each live `/research` run, by name (R-20). An
    /// entry lives exactly as long as the run's name in
    /// [`Self::research_live_runs`].
    pub research_cancels: std::sync::Arc<
        std::sync::Mutex<std::collections::HashMap<String, codemason_research::RunCancel>>,
    >,
    /// How many `/research` runs this app has ever launched.
    ///
    /// Monotonic: only a launch bumps it, and a run finishing never decrements
    /// it. [`App::execute_slash_command`] compares it before and after a command
    /// to tell whether *that* command handed its completion to a background run.
    /// The live-run set cannot answer that: another run finishing during the
    /// await shrinks the set, so an unrelated command would look like a launcher
    /// and lose its `Finished` log entry and status-expiry setup; a run that
    /// starts and ends within the await leaves the set as it was, so its own
    /// entry would be logged while the run is still going.
    pub research_runs_launched: std::sync::atomic::AtomicU64,
    // -- Skill-registry cache (slash autocomplete hot path) ------------------

    // -- Run-cost summary banner (FR-012) ------------------------------------
}

/// State for the `/research open` markdown viewer overlay.
#[derive(Clone)]
pub struct ResearchViewState {
    /// Research item name displayed in the title.
    pub name: String,
    /// Absolute path to the RESEARCH.md file (for resolving relative images).
    pub path: std::path::PathBuf,
    /// Base directory for resolving relative image/link paths.
    pub base_dir: std::path::PathBuf,
    /// Full markdown text (frontmatter stripped).
    pub markdown: String,
    /// Vertical scroll offset from bottom (0 = newest content at bottom).
    pub scroll_offset: u16,
    /// Maximum scroll value computed during render.
    pub max_scroll: u16,
    /// Cached pre-wrapped markdown lines.
    pub line_cache: crate::app::OutputViewLineCache,
    /// The viewer's find bar (R-40), driven by the keys app-core owns while
    /// the viewer is open.
    pub find: ResearchViewFind,
}

/// The research viewer's find bar (R-40).
///
/// app-core owns every key while the viewer is open, so Ctrl+F and Enter
/// land here as requests the frontend carries out on its next frame.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct ResearchViewFind {
    /// Whether the find bar is shown.
    pub open: bool,
    /// A request to put the keyboard in the find field (Ctrl+F).
    pub focus: bool,
    /// A request to move to the next match (Enter while the bar is open).
    pub next: bool,
}

impl ResearchViewState {
    /// The `research` folder that has the open item, which can be the one of
    /// another project than the window's.
    ///
    /// # Returns
    ///
    /// `None` when the open document is not in the folder of its item.
    #[must_use]
    pub fn research_root(&self) -> Option<&std::path::Path> {
        let named = self.base_dir.file_name()? == self.name.as_str();
        self.base_dir.parent().filter(|_| named)
    }

    /// Scroll the view by `delta` lines. Positive deltas move toward older
    /// content (increase offset), negative deltas move toward newer content.
    pub fn scroll_by(&mut self, delta: i16) {
        if delta >= 0 {
            self.scroll_offset = (self.scroll_offset + delta as u16).min(self.max_scroll);
        } else {
            self.scroll_offset = self.scroll_offset.saturating_sub((-delta) as u16);
        }
    }

    /// Jump to the oldest (top) content.
    pub fn jump_start(&mut self) {
        self.scroll_offset = self.max_scroll;
    }

    /// Jump to the newest (bottom) content.
    pub fn jump_end(&mut self) {
        self.scroll_offset = 0;
    }
}

/// State for the full-memory overlay opened from the Alt+M panel.
#[derive(Clone)]
pub struct MemoryViewState {
    /// Selected memory row.
    pub row: codemason_storage::storage::MemoryRow,
    /// Vertical scroll offset from bottom (0 = newest content at bottom).
    pub scroll_offset: u16,
    /// Maximum scroll value computed during render.
    pub max_scroll: u16,
    /// Cached pre-wrapped lines for the memory content + metadata.
    pub line_cache: crate::app::OutputViewLineCache,
}

impl MemoryViewState {
    /// Scroll the view by `delta` lines. Positive deltas move toward older
    /// content (increase offset), negative deltas move toward newer content.
    pub fn scroll_by(&mut self, delta: i16) {
        if delta >= 0 {
            self.scroll_offset = (self.scroll_offset + delta as u16).min(self.max_scroll);
        } else {
            self.scroll_offset = self.scroll_offset.saturating_sub((-delta) as u16);
        }
    }

    /// Jump to the oldest (top) content.
    pub fn jump_start(&mut self) {
        self.scroll_offset = self.max_scroll;
    }

    /// Jump to the newest (bottom) content.
    pub fn jump_end(&mut self) {
        self.scroll_offset = 0;
    }
}

/// Pending confirmation state for deleting a memory from the Alt+M panel.
#[derive(Debug, Clone)]
pub struct PendingMemoryDelete {
    /// Memory id being deleted.
    pub id: i64,
    /// Short preview of the memory content for the confirmation dialog.
    pub preview: String,
}

/// State held while a plan awaits the reader's decision.
///
/// Replaces the former window modal: the plan is drawn as a widget in the
/// transcript of the session that produced it, so this state carries what the
/// widget needs and nothing about a cursor or a dialog.
#[derive(Debug, Clone)]
pub struct PlanApprovalState {
    /// The plan text produced by the plan agent.
    pub plan_text: String,
    /// The transcript message the plan was written at, so the widget is drawn
    /// there rather than after everything the transcript ends with.
    pub anchor: Option<String>,
}

/// State for a `/spec impl` run that drives tasks one at a time.
///
/// After each agent turn ends, the TUI checks the just-run task's status via
/// `SpecManager` and, if it is `Completed`, dispatches the next task's prompt.
/// If the task is not completed, the run stops and the user can re-run
/// `/spec impl` to resume.
#[derive(Debug, Clone)]
pub struct SpecImplState {
    /// The spec ID being implemented.
    pub spec_id: String,
    /// Root directory of the specs folder (`<cwd>/specs`).
    pub specs_root: std::path::PathBuf,
    /// Task IDs in execution order (after resume filtering).
    pub task_ids: Vec<String>,
    /// 1-based rank of the task currently being worked on.
    pub current_rank: usize,
    /// Total number of tasks to execute (`task_ids.len()`).
    pub total: usize,
    /// Snapshot of the runner used to build per-task prompts. Kept so the
    /// sequential driver can advance through the original execution order
    /// without rebuilding the runner after every task.
    pub runner: codemason_specs::SpecImplRunner,
}

impl SpecImplState {
    /// The run's tasks, in execution order, with where each one stands.
    ///
    /// The runner holds every task's title; the rank says which have run, so
    /// the rows are derived rather than stored and can never disagree with the
    /// driver's own progress.
    ///
    /// # Returns
    ///
    /// One [`SpecTaskRow`](crate::message_blocks::SpecTaskRow) per task of
    /// `task_ids`, in the same order.
    #[must_use]
    pub fn task_rows(&self) -> Vec<crate::message_blocks::SpecTaskRow> {
        use crate::message_blocks::SpecTaskState;
        self.task_ids
            .iter()
            .enumerate()
            .map(|(index, id)| {
                let title = self
                    .runner
                    .tasks()
                    .iter()
                    .find(|task| &task.id == id)
                    .map(|task| task.title.clone())
                    .unwrap_or_default();
                let rank = index + 1;
                // A `--parallel` group runs several ranks at once.
                let last = self.current_rank + self.runner.group_len(self.current_rank).max(1) - 1;
                let state = if rank < self.current_rank {
                    SpecTaskState::Done
                } else if rank <= last {
                    SpecTaskState::Current
                } else {
                    SpecTaskState::Pending
                };
                crate::message_blocks::SpecTaskRow {
                    id: id.clone(),
                    title,
                    state,
                }
            })
            .collect()
    }
}

/// How a `/spec impl` run ended.
#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub enum SpecOutcome {
    /// Every task completed and the spec moved to `implemented`.
    Implemented,
    /// Every task completed, but the spec's own status was left alone: only an
    /// `in_progress` spec moves to `implemented`, and the note says what it was.
    LeftAs(String),
    /// The run stopped before its last task; the note says what stopped it.
    Stopped(String),
}

impl SpecOutcome {
    /// A one-line description of the outcome, for the settled card and for
    /// assistive technology.
    ///
    /// # Returns
    ///
    /// `"every task completed"` for [`Self::Implemented`], otherwise the
    /// note the outcome carries.
    #[must_use]
    pub fn label(&self) -> &str {
        match self {
            Self::Implemented => "every task completed",
            Self::LeftAs(note) | Self::Stopped(note) => note,
        }
    }
}

/// The record a `/spec impl` run leaves behind, drawn where its progress card
/// stood.
///
/// The run's live state is cleared when it ends, so the outcome is copied here:
/// one slot per session, because a session drives one run at a time and a new
/// run replaces the record of the last one.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SettledSpec {
    /// The spec the run implemented.
    pub spec_id: String,
    /// How many tasks completed.
    pub done: usize,
    /// How many tasks the run meant to execute.
    pub total: usize,
    /// How the run ended.
    pub outcome: SpecOutcome,
    /// The transcript message the progress card was drawn after.
    pub anchor: Option<String>,
}

/// Specialised agent behaviour modes (M2 Task 2.3).
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum RoleMode {
    /// Focus on architecture, design, and high-level planning. Read-only posture.
    Architect,
    /// Focus on implementation with full tool access.
    Coder,
    /// Focus on code review and suggestions. Read-only posture.
    Reviewer,
    /// Focus on root-cause analysis and targeted fixes.
    Debugger,
    /// Focus on writing and running tests.
    Tester,
}

impl RoleMode {
    /// The display name shown in the status bar.
    #[must_use]
    pub fn label(&self) -> &str {
        match self {
            Self::Architect => "architect",
            Self::Coder => "coder",
            Self::Reviewer => "reviewer",
            Self::Debugger => "debugger",
            Self::Tester => "tester",
        }
    }

    /// An emoji indicator for the status bar.
    #[must_use]
    pub fn icon(&self) -> &str {
        match self {
            Self::Architect => "[court]",
            Self::Coder => "[laptop]",
            Self::Reviewer => "[search]",
            Self::Debugger => "[bug]",
            Self::Tester => "[test]",
        }
    }

    /// Additional system-prompt text injected when this mode is active.
    #[must_use]
    pub fn system_prompt_addition(&self) -> &str {
        match self {
            Self::Architect => {
                "You are in ARCHITECT mode. Focus exclusively on design, architecture, \
                 and high-level planning. Produce written plans and diagrams. \
                 Do NOT modify any files - use only read-only tools (read, list, glob, grep, bash \
                 for read-only commands). When you have produced a plan, summarise it clearly."
            }
            Self::Coder => {
                "You are in CODER mode. Focus on implementation. Write clean, tested, idiomatic \
                 code. Use all available tools. Follow existing conventions in the codebase."
            }
            Self::Reviewer => {
                "You are in REVIEWER mode. Review the code for correctness, security, performance, \
                 and style. Do NOT modify files - read and report only. Provide specific, actionable \
                 feedback with file and line references."
            }
            Self::Debugger => {
                "You are in DEBUGGER mode. Systematically investigate the reported issue. \
                 Identify root causes with evidence. Make targeted, minimal fixes. \
                 Add regression tests where appropriate."
            }
            Self::Tester => {
                "You are in TESTER mode. Write comprehensive tests covering edge cases, \
                 error paths, and happy paths. Follow the existing test style and conventions. \
                 Run tests and report results."
            }
        }
    }

    /// Parse a role mode from a string (case-insensitive).
    #[must_use]
    pub fn from_str(s: &str) -> Option<Self> {
        match s.to_lowercase().as_str() {
            "architect" => Some(Self::Architect),
            "coder" => Some(Self::Coder),
            "reviewer" => Some(Self::Reviewer),
            "debugger" => Some(Self::Debugger),
            "tester" => Some(Self::Tester),
            _ => None,
        }
    }
}
impl App {
    /// Set the path for persisting input history.
    pub fn set_history_file(&mut self, path: std::path::PathBuf) {
        self.history_file_path = Some(path);
    }

    /// Load input history from the configured file (if it exists).
    ///
    /// # Errors
    ///
    /// Returns an error if the history file cannot be read.
    pub fn load_history(&mut self) -> Result<(), std::io::Error> {
        // Clone the path out of `self` so the immutable borrow ends before the
        // mutable `trim_input_history` call below.
        let Some(path) = self.history_file_path.clone() else {
            return Ok(());
        };
        if path.exists() {
            let content = std::fs::read_to_string(&path)?;
            self.input_history = parse_history(&content);
            *self
                .history_sync
                .lock()
                .unwrap_or_else(std::sync::PoisonError::into_inner) = HistorySync {
                on_disk: self.input_history.clone(),
                added: Vec::new(),
                merged: false,
            };
            // Trim to the shared cap via the single helper.
            self.trim_input_history();
            tracing::debug!(
                "Loaded {} history entries from {:?}",
                self.input_history.len(),
                path
            );
        }
        Ok(())
    }

    /// PERF-045: run the cheap housekeeping polls at most once per
    /// [`HOUSEKEEPING_INTERVAL`].
    ///
    /// The main loop previously invoked ~18 `poll_*`/`refresh_*` jobs on every
    /// wake, including wakes as short as a single keystroke.  Each job has its
    /// own coarse interval internally, but the call overhead and lock probes
    /// still ran.  This gate collapses them into one pass every
    /// [`HOUSEKEEPING_INTERVAL`]; a wake that is only draining a keystroke or a
    /// single streamed token skips the pass entirely.
    ///
    /// Returns `true` when the pass ran, `false` when it was skipped as not
    /// yet due.
    pub fn run_housekeeping_if_due(&mut self) -> bool {
        if self.jobs_last_poll.elapsed() < HOUSEKEEPING_INTERVAL {
            return false;
        }
        self.jobs_last_poll = std::time::Instant::now();
        self.housekeeping_runs = self.housekeeping_runs.saturating_add(1);
        true
    }

    /// Adopt the shared `McpClient`'s server list into the `/mcp` display list.
    ///
    /// The startup MCP connect loop (`src/main.rs`) is spawned before the TUI
    /// subscribes to the event bus, so its per-server `McpStatusChanged` events
    /// can be published before any subscriber exists and are then dropped (the
    /// broadcast bus has no replay buffer). The client held by
    /// `SessionProcessor::mcp_client` is the authoritative record of every
    /// server's real status and tool list; this reads it so `/mcp` reports the
    /// truth regardless of event delivery.
    ///
    /// A no-op once [`Self::mcp_client_adopted`] is set, and a non-blocking
    /// no-op while the connect loop holds the client lock (the next housekeeping
    /// pass retries, and the per-server events cover that window).
    pub async fn adopt_mcp_client_state(
        &mut self,
        session_processor: &codemason_agent::session::processor::SessionProcessor,
    ) {
        if self.mcp_client_adopted {
            return;
        }
        let Some(client) = session_processor.mcp_client.get() else {
            return;
        };
        // A `try_read` miss means the background connect loop is holding the
        // guard (it write-locks across a whole server connect). This is called
        // from the event loop and from the one-shot startup path; neither may
        // block on a lock that a multi-second connect holds. Skipping here is
        // safe: the housekeeping pass re-runs this on the next wake, and the
        // connect loop's `McpStatusChanged` events cover the interim.
        let Ok(guard) = client.try_read() else {
            return;
        };
        let servers = guard.servers().to_vec();
        drop(guard);
        self.mcp_status_map.clear();
        for server in servers {
            self.mcp_status_map
                .insert(server.id.clone(), server.status.clone());
            match self.mcp_servers.iter_mut().find(|s| s.id == server.id) {
                Some(tracked) => {
                    tracked.status = server.status;
                    tracked.tools = server.tools;
                }
                None => self.mcp_servers.push(server),
            }
        }
        // Re-sort so the display order (server id) is stable regardless of the
        // order the connect loop populated the client.
        self.mcp_servers.sort_by(|a, b| a.id.cmp(&b.id));
        self.refresh_mcp_enabled_map();
        self.mcp_client_adopted = true;
    }

    /// Append the per-server MCP connection report, once, to the session that
    /// was selected when the services started.
    ///
    /// Emitted after the background connect loop settles every server (the
    /// empty-id `McpStatusChanged { status: "initialized" }` sentinel), so the
    /// user sees one row per server codemason attempted to start: its
    /// transport, the outcome, and the detail that explains the outcome (the
    /// failure reason, the tool count, or the command that fixes it). The table
    /// is Markdown, so the GUI draws it as a table rather than as a wall of
    /// `|`-separated source. A server switched off in the enable-state ledger
    /// is reported as `disabled` rather than as started.
    ///
    /// Idempotent: [`Self::mcp_startup_reported`] latches the one-shot. The
    /// sentinel can arrive more than once (a live `/mcp enable` restarts a server
    /// through the connect loop), and the report must never be re-appended after
    /// the first successful emission.
    ///
    /// No-op when no server is configured, when the shared client has not been
    /// published yet, or when a `try_read` miss defers it; in every deferral case
    /// the latch stays clear and the report is retried on the next call.
    pub async fn report_mcp_startup(&mut self) {
        use std::fmt::Write as _;
        if self.mcp_startup_reported {
            return;
        }
        let Some(client) = self.session_processor.mcp_client.get() else {
            return;
        };
        let Ok(guard) = client.try_read() else {
            return;
        };
        // One Markdown table row per server, so the GUI lays the report out as
        // a table instead of as a run of `|`-separated source. The leading
        // blank line keeps a preceding reply from being glued onto the header
        // (Markdown only starts a table after a blank line).
        let mut rows = String::new();
        for server in guard.servers() {
            // The transport names the wire protocol (stdio / sse / http); the
            // detail column carries whatever explains the result, so a failure
            // reason or an actionable next step is never lost.
            let transport = &server.config.type_;
            let (result, detail) = match &server.status {
                codemason_agent::mcp::McpStatus::Connected => (
                    "connected",
                    crate::text_utils::pluralize(server.tools.len(), "tool", "tools"),
                ),
                codemason_agent::mcp::McpStatus::Disabled => (
                    "disabled",
                    format!("`/mcp connect {}` to enable", server.id),
                ),
                codemason_agent::mcp::McpStatus::Failed { error } => ("failed", error.clone()),
                codemason_agent::mcp::McpStatus::NeedsAuth => {
                    ("needs auth", "`/mcp` to authenticate".to_string())
                }
            };
            let _ = writeln!(
                // INTENTIONAL: write to a String buffer is infallible
                rows,
                "| {} | {} | {} | {} |",
                Self::markdown_cell(&server.id),
                Self::markdown_cell(&transport.to_string()),
                result,
                Self::markdown_cell(&detail)
            );
        }
        // Drop the read guard before mutating `self` (the guard borrows the
        // shared client, which the append below would otherwise conflict with).
        drop(guard);
        if !rows.is_empty() {
            // The header goes in last so an empty report stays empty: the
            // latch turns on a non-empty report, not on a table of headings
            // with nothing under it. The leading blank line keeps a preceding
            // reply from being glued onto the header (Markdown starts a table
            // only after a blank line), and the trailing pair separates the
            // report from whatever the stream prints next: `str::lines()`
            // drops a single trailing terminator, so only `\n\n` leaves the
            // empty final row that renders as the blank line.
            let lines = format!(
                "\n\nMCP servers\n\n| Server | Transport | Result | Detail |\n\
                 | --- | --- | --- | --- |\n{rows}\n"
            );
            self.report_startup(&lines);
            // Latch only a non-empty report: a run with no configured server
            // leaves the latch clear so a server added mid-session is still
            // reported by the next sentinel.
            self.mcp_startup_reported = true;
        }
    }

    /// Escape one Markdown table cell, so a `|` in a server id or a failure
    /// reason cannot break the row into extra columns.
    ///
    /// A newline is folded to a space for the same reason: a table row is one
    /// line, and a reason that arrived with a line break in it would otherwise
    /// end the row early.
    fn markdown_cell(value: &str) -> String {
        value
            .replace('|', "\\|")
            .replace(['\n', '\r'], " ")
            .replace('\t', " ")
    }

    /// Whether every MCP server the shared client knows about is terminal.
    ///
    /// A server is terminal once it has settled: connected (its tools may still
    /// be arriving, but the client has published its manifest), failed, or
    /// needs-auth. A `disabled` server - one the connect loop has registered but
    /// not yet attempted - is still in flight. Used only by tests now that the
    /// startup path no longer blocks on the connect loop.
    ///
    /// Non-blocking: a `try_read` miss (the connect loop holds the write lock
    /// across a connect) reports `false` - "not yet settled" - rather than
    /// stalling the caller.
    #[must_use]
    pub fn mcp_servers_settled(
        &self,
        session_processor: &codemason_agent::session::processor::SessionProcessor,
    ) -> bool {
        let Some(client) = session_processor.mcp_client.get() else {
            return true;
        };
        let Ok(guard) = client.try_read() else {
            return false;
        };
        guard.servers().iter().all(|server| match server.status {
            codemason_agent::mcp::McpStatus::Connected => {
                // Connected, but the tool registry is populated by the startup
                // tool-registration step; a server whose tools are not there yet
                // is still in flight. Deriving the registration name directly
                // (instead of constructing a throwaway wrapper per tool per
                // poll) keeps each pass to a hash lookup.
                server.tools.is_empty()
                    || server.tools.iter().all(|tool| {
                        session_processor
                            .tool_registry
                            .get(&codemason_agent::tool::McpToolWrapper::codemason_name_for(
                                &server.id, &tool.name,
                            ))
                            .is_some()
                    })
            }
            codemason_agent::mcp::McpStatus::Failed { .. }
            | codemason_agent::mcp::McpStatus::NeedsAuth => true,
            codemason_agent::mcp::McpStatus::Disabled => false,
        })
    }

    /// Reload the persisted global MCP enable state into
    /// [`Self::mcp_enabled_map`].
    ///
    /// This is a plain file read of the `mcp_state.json` ledger; the TUI keeps
    /// the map so `/mcp` and `/plugins` can report enabled/disabled without a
    /// disk read per row.
    pub fn refresh_mcp_enabled_map(&mut self) {
        self.mcp_enabled_map = codemason_agent::mcp::McpEnableLedger::load().to_map();
    }

    /// `/mcp remove <id>`: disconnect a configured server and delete its entry
    /// from the user-global `codemason.json`.
    ///
    /// A definition that lives in a plugin manifest (or the external `mcp.json`
    /// it names) belongs to that plugin, and a connector's belongs to the
    /// connector: pruning either would leave the owner installed declaring a
    /// server list it no longer has, which the next bridge scan reports as drift.
    /// Those ids are refused with the owner's own removal command named, while
    /// `/mcp disconnect` still stops them.
    ///
    /// The session-side removal runs first so a failed config write leaves the
    /// running state consistent with the file; a server that was not connected
    /// simply has nothing to remove.
    pub async fn remove_mcp_server(&mut self, server_id: &str) -> String {
        let configured = codemason_agent::Config::load_for(&self.cwd_path)
            .map(|cfg| cfg.mcp)
            .unwrap_or_default();

        if let Some(bridged) =
            crate::app::mcp_bridge::find_bridged(&self.cwd_path, &configured, server_id)
        {
            return crate::app::mcp_bridge::bridged_removal_refusal(server_id, &bridged);
        }

        if !configured.contains_key(server_id) {
            return unknown_mcp_server_msg(server_id);
        }

        if let Some(client) = self.session_processor.mcp_client.get() {
            let outcome = {
                let mut guard = client.write().await;
                guard.disconnect(server_id).await
            };
            if let Err(error) = outcome {
                tracing::warn!(
                    server = server_id,
                    error = %error,
                    "mcp: disconnect before removal failed; removing the definition anyway"
                );
            }
        }

        let id = server_id.to_string();
        match codemason_agent::Config::edit_global_config(|object| {
            let Some(mcp) = object
                .get_mut("mcp")
                .and_then(|value| value.as_object_mut())
            else {
                return Ok(false);
            };
            let removed = mcp.remove(&id).is_some();
            if mcp.is_empty() {
                object.remove("mcp");
            }
            Ok(removed)
        }) {
            Ok(path) => {
                self.mcp_servers.retain(|server| server.id != server_id);
                self.mcp_status_map.remove(server_id);
                // Drop the ledger row too: a server re-added later must start
                // enabled again rather than inherit a stale disable.
                let mut ledger = codemason_agent::mcp::McpEnableLedger::load();
                ledger.clear(server_id);
                if let Err(error) = ledger.save() {
                    tracing::warn!(
                        server = server_id,
                        error = %error,
                        "mcp: could not clear the enable-ledger row of a removed server"
                    );
                }
                self.refresh_mcp_enabled_map();
                format!(
                    "From: /mcp remove\n\n[ok] removed `{server_id}` from {}",
                    path.display()
                )
            }
            Err(error) => {
                format!("From: /mcp remove\n\n[err] could not remove `{server_id}`: {error}")
            }
        }
    }

    /// Persist a new enabled state for one MCP server and apply it live.
    ///
    /// The switch is written to the global ledger first, so the choice survives
    /// a restart and reaches `src/main.rs`'s startup filter. Then the live
    /// [`codemason_agent::mcp::McpClient`] is updated: enabling connects the
    /// server immediately (its tools are registered into the session tool
    /// registry), disabling disconnects it and drops its tools. Returns the
    /// report to print.
    pub async fn set_mcp_server_enabled(&mut self, server_id: &str, enabled: bool) -> String {
        // One config load serves both the direct lookup and the bridged fallback;
        // a second load would read and parse the same files again.
        let configured = codemason_agent::Config::load_for(&self.cwd_path)
            .map(|cfg| cfg.mcp)
            .unwrap_or_default();
        // The bridged lookup covers both owners: a plugin-contributed server and
        // a connector-contributed one resolve to the config their manifest
        // declares, so `/mcp connect` accepts the id rather than rejecting it as
        // unknown.
        let config = crate::app::mcp_bridge::resolve_config(&self.cwd_path, &configured, server_id);

        // Validate before touching the persisted ledger: enabling an unknown
        // server must not silently erase a previously persisted disable entry
        // and then only afterwards report the id as invalid.
        if enabled && config.is_none() {
            return unknown_mcp_server_msg(server_id);
        }
        self.apply_mcp_enabled_state(server_id, enabled, config)
            .await
    }

    /// Enable or disable an MCP server whose definition an owner (a plugin or a
    /// connector) supplies, so no `codemason.json` entry has to exist first.
    ///
    /// `/mcp discover` needs this for a bridged row: the definition already lives
    /// in the owner's manifest, so writing a `codemason.json` copy would shadow it.
    /// The id is resolved again here because the caller's check predates the
    /// toggle and the owner's manifest may have changed in between.
    pub(crate) async fn set_bridged_mcp_server_enabled(
        &mut self,
        server_id: &str,
        enabled: bool,
    ) -> String {
        let configured = codemason_agent::Config::load_for(&self.cwd_path)
            .map(|cfg| cfg.mcp)
            .unwrap_or_default();
        let config = crate::app::mcp_bridge::resolve_config(&self.cwd_path, &configured, server_id);
        self.apply_mcp_enabled_state(server_id, enabled, config)
            .await
    }

    /// Write `enabled` to the global ledger and apply it to the live client.
    ///
    /// The shared tail of the two entry points above: the ledger is persisted
    /// first so a failure leaves the running state untouched, then the live
    /// client is connected or disconnected. `config` is the definition to connect
    /// with; a disable needs none.
    async fn apply_mcp_enabled_state(
        &mut self,
        server_id: &str,
        enabled: bool,
        config: Option<codemason_agent::McpServerConfig>,
    ) -> String {
        // Persist to the global ledger first: a failure must leave the running
        // state untouched rather than diverging from what will happen at the
        // next startup.
        let mut ledger = codemason_agent::mcp::McpEnableLedger::load();
        if enabled {
            // An enabled server is the default, so drop the explicit entry
            // instead of recording `true`: a later change to codemason.json is
            // then not shadowed by a stale ledger row.
            ledger.clear(server_id);
        } else {
            ledger.set_enabled(server_id, false);
        }
        if let Err(e) = ledger.save() {
            return format!(
                "From: /mcp\n\n[err] could not persist the enable state for `{server_id}`: {e}"
            );
        }
        self.refresh_mcp_enabled_map();

        let Some(client) = self.session_processor.mcp_client.get() else {
            // The connect loop has not published the client yet; the persisted
            // choice takes effect at the next startup.
            return format!(
                "From: /mcp\n\n[ok] `{server_id}` is now {}. \
                 The MCP client is not live yet; the change applies at the next start.",
                if enabled { "enabled" } else { "disabled" }
            );
        };

        if enabled {
            let Some(config) = config else {
                // Unreachable in practice: the guard above rejects enabling an
                // unknown server before the ledger is touched. Return an error
                // string instead of panicking so a future invariant change
                // degrades to a message rather than a crash on the event loop.
                return unknown_mcp_server_msg(server_id);
            };
            let outcome = {
                let mut guard = client.write().await;
                guard.connect(server_id, config).await
            };
            match outcome {
                Ok(()) => {
                    self.session_processor.try_register_mcp_tools();
                    format!("From: /mcp\n\n[ok] `{server_id}` is connected.")
                }
                Err(e) => format!("From: /mcp\n\n[err] `{server_id}` could not connect: {e}"),
            }
        } else {
            let outcome = {
                let mut guard = client.write().await;
                guard.disconnect(server_id).await
            };
            self.session_processor.try_register_mcp_tools();
            match outcome {
                Ok(()) => format!(
                    "From: /mcp\n\n[ok] `{server_id}` is disabled and disconnected. \
                     The choice is persisted globally."
                ),
                Err(e) => format!(
                    "From: /mcp\n\n[err] `{server_id}` was persisted as disabled but \
                     disconnecting failed: {e}"
                ),
            }
        }
    }

    /// The live connector lifecycle session session-start published, when one
    /// exists (spec `connectors` T-008; FR-008, FR-009).
    ///
    /// `codemason-agent` stores the session type-erased (it cannot name the
    /// connector crate), so this names the concrete type and downcasts: `None`
    /// means no session was published (a headless run or a unit-test `App`), and
    /// `/connectors` then falls back to a fresh, empty per-invocation session.
    pub(crate) async fn live_connector_session(
        &self,
    ) -> Option<Arc<tokio::sync::Mutex<codemason_connectors::ConnectorSession>>> {
        self.session_processor
            .connector_session::<tokio::sync::Mutex<codemason_connectors::ConnectorSession>>()
            .await
    }

    /// Refresh the published connector status snapshot from the live session
    /// (spec `connectors` T-008; FR-009).
    ///
    /// Called after a `/connectors enable|disable|connect|disconnect` so the
    /// next `list` overlays the state the transition just produced rather than
    /// the state startup loaded, and from the housekeeping pass so a connector
    /// the startup bridge connected on the shared client reaches the snapshot.
    /// A no-op when no session was published.
    ///
    /// The tracked snapshot is preferred; when it is empty (the startup bridge
    /// connects on the shared client rather than driving this session) the
    /// statuses are derived from the client's per-server state instead.
    #[doc(hidden)]
    pub async fn refresh_connector_statuses(&self) {
        let Some(session) = self.live_connector_session().await else {
            return;
        };
        // Derive the client's per-server state while holding no other lock; a
        // `try_read` miss (the startup connect loop write-locks across a connect)
        // leaves the snapshot for the next wake rather than stalling the
        // housekeeping pass. The connector session stays empty until a snapshot is
        // set, so a skipped pass loses nothing.
        let client_state = self.session_processor.mcp_client.get().and_then(|client| {
            let guard = client.try_read().ok()?;
            Some(
                guard
                    .servers()
                    .iter()
                    .map(|server| {
                        (
                            server.id.clone(),
                            (
                                server.status == codemason_agent::mcp::McpStatus::Connected,
                                server.tools.len(),
                            ),
                        )
                    })
                    .collect::<std::collections::BTreeMap<String, (bool, usize)>>(),
            )
        });
        let session = session.lock().await;
        let mut statuses = session.statuses();
        if statuses.is_empty()
            && let Some(connected) = client_state
        {
            statuses = session.statuses_from_client_state(&connected);
        }
        self.session_processor
            .set_connector_statuses(Some(Arc::new(statuses)))
            .await;
    }

    /// PERF-045: the instant the next housekeeping pass is due.
    pub fn housekeeping_due_at(&self) -> std::time::Instant {
        self.jobs_last_poll + HOUSEKEEPING_INTERVAL
    }

    /// PERF-044: whether a periodic safety redraw must actually paint.
    ///
    /// Painting an unchanged frame is pure waste, so a periodic stale-frame
    /// redraw should be a no-op unless one of the self-advancing displays below
    /// is live: a permission countdown, a web-phase countdown, or an active
    /// spinner/progress latch. (The Sessions pane's agent rows show elapsed
    /// time only in hover tooltips and animate their own activity
    /// indicators, so the GUI schedules those frames itself.) Each of these advances with wall-clock time
    /// rather than an event.
    ///
    /// No front-end main loop calls this today; only tests do.
    pub fn needs_periodic_redraw(&self) -> bool {
        !self.session.permission_queue.is_empty()
            || self
                .research_progress
                .iter()
                .any(|p| !p.done && p.web_phase_deadline.is_some())
            || self.periodic_animation_active()
    }

    /// PERF-044: the wall-clock-driven animation latches shared by the redraw
    /// decision and the main loop's deadline computation.
    ///
    /// A wedged run can leave a latch set past its self-healing staleness cap;
    /// such a latch no longer counts as active so the loop returns to its idle
    /// cadence (see `poll_stale_spinners`).
    pub fn periodic_animation_active(&self) -> bool {
        self.model_loading_state.as_ref().is_some_and(|s| {
            s.started_at.elapsed() < std::time::Duration::from_secs(crate::MODEL_LOADING_STALE_SECS)
        }) || self.model_download_state.as_ref().is_some_and(|s| {
            s.started_at.elapsed()
                < std::time::Duration::from_secs(crate::MODEL_DOWNLOAD_STALE_SECS)
        }) || (self.active_bench_task_id.is_some() && !self.bench_stale())
            || self.code_index_busy
            || self.code_index_graph_busy
            || (self.session.autopilot_enabled
                && self.session.autopilot_pending_continue.is_some()
                && !self.session.returned_prompt_waits())
    }

    /// Save input history to the configured file.
    ///
    /// # Errors
    ///
    /// Returns an error if:
    /// - Parent directories cannot be created
    /// - The history file cannot be written
    pub fn save_history(&self) -> Result<(), std::io::Error> {
        if let Some(ref path) = self.history_file_path {
            // Create parent directories if needed
            if let Some(parent) = path.parent() {
                std::fs::create_dir_all(parent)?;
            }
            let written = save_history_merged(path, &self.input_history, &self.history_sync)?;
            tracing::debug!("Saved {written} history entries to {path:?}");
        }
        Ok(())
    }

    /// Flush history to disk in a background thread if the debounce deadline
    /// has elapsed.  Called from `App::housekeeping`, which the GUI runs every
    /// frame.
    ///
    /// This avoids blocking the UI thread on every keystroke while still
    /// persisting history within a few seconds of a change.
    pub fn flush_history_if_due(&mut self) {
        if !self.history_dirty {
            return;
        }
        if let Some(deadline) = self.history_save_deadline {
            if std::time::Instant::now() < deadline {
                return;
            }
        }
        // No history file configured: the flush can never proceed, so clear
        // the latch to a terminal state. Leaving it set with a past deadline
        // would make compute_next_deadline return an already-past instant
        // every iteration and busy-spin the main loop.
        let Some(ref path) = self.history_file_path else {
            self.history_dirty = false;
            self.history_save_deadline = None;
            return;
        };
        let path = path.clone();
        let entries = self.input_history.clone();
        let sync = Arc::clone(&self.history_sync);

        tokio::task::spawn_blocking(move || {
            if let Some(parent) = path.parent() {
                if let Err(e) = std::fs::create_dir_all(parent) {
                    tracing::warn!("Failed to create history directory: {e}");
                    return;
                }
            }
            match save_history_merged(&path, &entries, &sync) {
                Ok(written) => tracing::debug!("Saved {written} history entries to {path:?}"),
                Err(e) => tracing::warn!("Failed to save history (async): {e}"),
            }
        });

        self.history_dirty = false;
        self.history_save_deadline = None;
    }

    /// Arm the status auto-expiry timer for the current status value.
    ///
    /// Called after a slash command completes (synchronously or when an
    /// async slash-command poll produces its final status). Records the
    /// current status and the instant it was set so [`App::poll_status_expiry`]
    /// can transition it to `"ready"` once the grace period elapses - but only
    /// if nothing else changed the status in the meantime.
    ///      /// No-op for statuses that should persist: async-in-progress (`[wait]`)
    /// and error/warning (`[warn]`) states are left untouched.
    pub fn arm_status_expiry(&mut self) {
        // Never auto-clear async-in-progress or error states - those need to
        // stay visible until their own completion handler updates them.
        if self.status.starts_with("[wait]") || self.status.starts_with("[warn]") {
            return;
        }
        // "ready" is already the idle state - nothing to transition to.
        if self.status.eq_ignore_ascii_case(crate::status_text::READY) {
            return;
        }
        self.status_snapshot = self.status.clone();
        self.status_set_at = Some(std::time::Instant::now());
    }

    /// Clear the status line when it still shows the message `owned` begins
    /// with, leaving any other text in place.
    ///
    /// A `[warn]` line names something the user still has to act on, so
    /// [`Self::arm_status_expiry`] never ages it out. That leaves the path
    /// which *resolves* the failure to clear the warning its failure set:
    /// retrying a failed backend, theme or theme-editor save and succeeding
    /// must not leave `[warn] ... not saved` on screen next to a transcript
    /// that says it worked. Only a line that is still that warning is
    /// cleared - a later message that replaced it belongs to some other
    /// action, so it is left alone - and the line goes to `ready`, never to
    /// an announcement of the success (which is reported in the transcript).
    ///
    /// # Arguments
    ///
    /// * `owned` - the prefix of the message whose failure this call resolves.
    pub fn clear_resolved_status(&mut self, owned: &str) {
        if !self.status.starts_with(owned) {
            return;
        }
        self.status = crate::status_text::READY.to_string();
        self.status_set_at = None;
        self.status_snapshot.clear();
    }

    /// Poll the status auto-expiry timer and transition to `"ready"` if the
    /// grace period has elapsed and the status is unchanged.
    ///
    /// Called from `App::poll_timers` every frame. If the recorded status
    /// snapshot still matches the current status and the delay has passed, the
    /// status is set to `"ready"`. If the status changed since the timer was
    /// armed, the timer is silently cleared without overwriting the new status.
    pub fn poll_status_expiry(&mut self) {
        let Some(set_at) = self.status_set_at else {
            return;
        };
        // Clear the timer first - either we transition below, or the status
        // changed and we no longer own it.
        self.status_set_at = None;
        let snapshot = std::mem::take(&mut self.status_snapshot);

        if std::time::Instant::now().duration_since(set_at)
            < std::time::Duration::from_millis(STATUS_EXPIRY_MS)
        {
            // Not enough time has passed - re-arm for the next poll.
            self.status_set_at = Some(set_at);
            self.status_snapshot = snapshot;
            return;
        }

        // Only transition to "ready" if the status hasn't been changed by
        // something else (e.g. agent processing started and set "busy").
        if self.status == snapshot && !self.status.is_empty() {
            self.status = crate::status_text::READY.to_string();
        }
    }

    /// Auto-dismiss the transient run-cost banner after
    /// `RUN_COST_BANNER_EXPIRY_SECS` seconds so it does not obstruct the
    /// status bar during long unattended runs (e.g. `/spec impl`).
    ///
    /// Called from `App::poll_timers` every frame, and per background session
    /// from `App::poll_background_sessions`.
    pub fn poll_run_cost_banner_expiry(&mut self) {
        if let Some(shown_at) = self.session.run_cost_banner_at {
            if shown_at.elapsed() >= std::time::Duration::from_secs(RUN_COST_BANNER_EXPIRY_SECS) {
                self.session.run_cost_banner = None;
                self.session.run_cost_banner_at = None;
            }
        }
    }

    /// Run the App's wall-clock timers: the status auto-expiry, the run-cost
    /// banner auto-dismiss and the timed question's auto-answer.
    ///
    /// The GUI calls it every frame, whatever is on screen, so a
    /// timed question hidden behind another modal still answers its default
    /// and the agent waiting on it is never blocked. The timers of the session
    /// windows run too, each in its window.
    pub fn poll_timers(&mut self) {
        self.poll_status_expiry();
        for id in self.session_windows() {
            self.with_entered_session(&id, |app| {
                app.poll_status_expiry();
                app.poll_run_cost_banner_expiry();
                app.poll_question_expiry();
            });
        }
        self.poll_run_cost_banner_expiry();
        self.poll_question_expiry();
        self.poll_leader_resumes();
        crate::agent_rows::poll_pending_deletes(self);
        crate::agent_rows::poll_row_action_errors(self);
    }

    /// How long until the next timer [`Self::poll_timers`] runs is due, so
    /// an idle frontend can wake for it. Background sessions' timed
    /// questions and run-cost banners count too (the housekeeping pass
    /// handles them).
    ///
    /// A pending question in the focused session, or in one with a window, arms
    /// [`QUESTION_COUNTDOWN_TICK`]: its widget paints a countdown that must
    /// refresh at least once a second (FR-019), and sleeping until the deadline
    /// would leave it frozen at whatever it read when the window last woke. Only
    /// a session on screen arms the tick, so a background session's question
    /// costs no render work while it is off-screen (NFR-001) and is still woken
    /// for its own deadline, when the sweep settles it.
    ///
    /// # Returns
    ///
    /// The time left to the earliest armed timer (zero when one is already
    /// due), or `None` when none is armed.
    #[must_use]
    pub fn next_timer_due(&self) -> Option<std::time::Duration> {
        let now = std::time::Instant::now();
        let status = self
            .other_status_timers()
            .chain(self.status_set_at)
            .min()
            .map(|set_at| {
                (set_at + std::time::Duration::from_millis(STATUS_EXPIRY_MS))
                    .saturating_duration_since(now)
            });
        let banner = std::iter::once(&self.session)
            .chain(self.background.iter())
            .filter_map(|view| view.run_cost_banner_at)
            .min()
            .map(|shown_at| {
                (shown_at + std::time::Duration::from_secs(RUN_COST_BANNER_EXPIRY_SECS))
                    .saturating_duration_since(now)
            });
        // The focused session's timed questions, and every background
        // session's: `poll_background_sessions` answers those too. Each
        // question carries its own deadline, so the earliest across all of
        // them is the next due (FR-031).
        let now_ms = self.timer_now_ms();
        let deadline_due = std::iter::once(&self.session)
            .chain(self.background.iter())
            .flat_map(|view| view.questions.iter())
            .filter_map(|q| q.request.expire_at_ms)
            .min()
            .map(|deadline| std::time::Duration::from_millis(deadline.saturating_sub(now_ms)));
        // A countdown is on screen, so wake for its next refresh even when the
        // deadline itself is far away (FR-019). The deadline stays the outer
        // bound: a wake never happens after the question has already settled.
        let question = if self.shows_a_question() {
            Some(deadline_due.map_or(QUESTION_COUNTDOWN_TICK, |due| {
                due.min(QUESTION_COUNTDOWN_TICK)
            }))
        } else {
            deadline_due
        };
        [status, banner, question].into_iter().flatten().min()
    }

    /// The wall clock (Unix milliseconds) the question timeout reads: the
    /// real clock, moved forward by as much as the answer guards' test clock
    /// (`App::advance_permission_clock_for_tests`) is ahead of now, so tests
    /// can expire a question without sleeping.
    fn timer_now_ms(&self) -> u64 {
        let real = crate::text_utils::now_unix_ms();
        let ahead = self.permission_clock.map_or(0, |frozen| {
            u64::try_from(
                frozen
                    .saturating_duration_since(std::time::Instant::now())
                    .as_millis(),
            )
            .unwrap_or(u64::MAX)
        });
        real.saturating_add(ahead)
    }

    /// Settle every pending question whose own deadline has passed.
    ///
    /// When the user leaves a question untouched for
    /// `crate::app::event_handler::QUESTION_TIMEOUT_SECS` it settles itself so
    /// the waiting agent is never blocked indefinitely. Each pending question
    /// carries its own deadline, so the sweep settles **every** due question in
    /// one pass rather than only the earliest (FR-031).
    ///
    /// What a due question settles to depends on what it can be answered with:
    /// a question carrying options publishes its resolved default option and is
    /// recorded as timed out (FR-014), while a question with no options has no
    /// default to answer with and publishes the dismissal marker instead, so
    /// its waiting `AskUserQuestion` call returns rather than blocking forever
    /// (FR-028).
    ///
    /// The settlement is published through the one answer path,
    /// [`App::answer_question`](super::App::answer_question)'s shared
    /// `settle_pending_question`, so an expired question is settled exactly as a
    /// chosen answer is and no second answer can be sent for it.
    ///
    /// Called from `App::poll_timers` every frame, and per background session
    /// from `App::poll_background_sessions`, so a parked session's questions are
    /// swept too.
    pub fn poll_question_expiry(&mut self) {
        if self.session.questions.is_empty() {
            return;
        }
        let now = self.timer_now_ms();
        // The due questions, each with the reply it settles to and the log line
        // naming that reply. Every due question gets an entry: one with options
        // answers its default, one without publishes the dismissal (FR-028), so
        // none can be dropped silently.
        let due: Vec<(String, String, QuestionOutcome, String)> = self
            .session
            .questions
            .iter()
            .filter(|q| {
                q.request
                    .expire_at_ms
                    .is_some_and(|deadline| now >= deadline)
            })
            .map(|q| {
                let default = q
                    .clamped_selection()
                    .and_then(|index| q.request.options.get(index).cloned());
                match default {
                    Some(response) => {
                        let log = format!("question timed out; defaulting to: {response}");
                        (q.id().to_string(), response, QuestionOutcome::TimedOut, log)
                    }
                    None => (
                        q.id().to_string(),
                        QUESTION_DISMISSED_MARKER.to_string(),
                        QuestionOutcome::Dismissed,
                        "question timed out; dismissed (it has no options to default to)"
                            .to_string(),
                    ),
                }
            })
            .collect();
        for (request_id, response, outcome, log) in due {
            // The sweep publishes through the one answer path (FR-004), so an
            // expired question is settled exactly as a chosen answer is.
            if self.settle_pending_question(&request_id, response, outcome) {
                self.push_log_no_agent(LogLevel::Warn, log);
            }
        }
    }

    /// Clear spinner latches that have outlived their self-healing staleness
    /// caps (see `MODEL_LOADING_STALE_SECS` / `MODEL_DOWNLOAD_STALE_SECS` in
    /// `lib.rs`).
    ///
    /// The spinners are set by a single event and cleared by a single
    /// `*Finished` event; a broadcast `Lagged` burst can drop the clearing
    /// event, leaving a stuck popup and a permanently shortened (250 ms)
    /// main-loop deadline. This poll reaps such latches so the loop returns
    /// to its normal idle cadence.
    ///
    /// Called from `App::housekeeping`, which the GUI runs every frame.
    pub fn poll_stale_spinners(&mut self) {
        let mut reaped = false;
        if let Some(state) = &self.model_loading_state
            && state.started_at.elapsed()
                >= std::time::Duration::from_secs(crate::MODEL_LOADING_STALE_SECS)
        {
            tracing::warn!(
                "model-list loading for {} exceeded the staleness cap; clearing spinner",
                state.provider_id
            );
            self.model_loading_state = None;
            reaped = true;
        }
        if let Some(state) = &self.model_download_state
            && state.started_at.elapsed()
                >= std::time::Duration::from_secs(crate::MODEL_DOWNLOAD_STALE_SECS)
        {
            tracing::warn!(
                "model download {}/{} exceeded the staleness cap; clearing progress popup",
                state.provider_id,
                state.model_id
            );
            self.model_download_state = None;
            reaped = true;
        }
        if reaped {
            self.status = crate::status_text::READY.to_string();
        }
    }

    /// Register the shared event-lag counter used by the TUI bridge task.
    ///
    /// The bridge task holds a clone of the same `Arc` and increments it with
    /// the number of dropped broadcast events on every `Lagged` observation.
    /// The GUI clones `App::tui_event_lag` directly, so only tests call this.
    pub fn set_tui_event_lag_counter(&mut self, counter: Arc<std::sync::atomic::AtomicU64>) {
        self.tui_event_lag = counter;
    }

    /// Reconcile `active_tasks` against the agent task registry after the
    /// TUI's broadcast bridge drops events.
    ///
    /// With many parallel sub-agents the per-`TextDelta` streaming events can
    /// overflow the event-bus broadcast buffer; the bridge task then reports
    /// `Lagged` and the dropped window can silently swallow a `SubagentStart`
    /// or `SubagentComplete`, leaving the Agents button count stale (e.g. the
    /// intermittent "Agents" button shows no count with 18 concurrent agents).
    /// When the shared lag counter changes, this poll fetches a snapshot of
    /// the registry's task map off-thread and adopts it on a later frame -
    /// the map is authoritative, so the merge repairs the event-driven
    /// divergence in both directions (missing entries re-added, ghosts of
    /// dropped completions removed). The snapshot is
    /// [`codemason_agent::task::AgentManager::reconcile_snapshot`], which also
    /// carries the records of recently reaped tasks: a task is reaped the
    /// moment it is reported, so without them a ghost whose completion event
    /// was dropped could never be retired and its row would spin for the life
    /// of the process.
    ///
    /// Called from `App::housekeeping`, which the GUI runs every frame.
    ///
    /// Triggers:
    /// - **Lag-triggered (immediate)**: the shared lag counter changed - a
    ///   burst was observed, reconcile immediately.
    /// - **Periodic (safety net)**: at least
    ///   [`AGENTS_RECONCILE_INTERVAL`] has elapsed since the last fetch.
    ///   The bridge forwards into an unbounded mpsc and rarely reports
    ///   `Lagged` itself, and events for nested sub-agents can be filtered
    ///   by the session-lineage guard, so lag detection alone cannot be
    ///   relied on: the periodic poll repairs any divergence (including the
    ///   "18 agents but no count" screenshot) within ~1.5 s regardless of
    ///   cause. The merge is idempotent and only logs on change, so the
    ///   periodic path is cheap and silent when already in sync.
    pub fn poll_active_tasks_reconcile(&mut self) {
        // Adopt a landed snapshot first (two-phase: fetch runs off-thread).
        let deposited = {
            let mut guard = recover_poisoned(
                self.active_tasks_reconcile_result.lock(),
                "active_tasks_reconcile_result",
            );
            guard.take()
        };
        if let Some(snapshot) = deposited {
            self.active_tasks_reconcile_inflight = false;
            self.apply_registry_reconciliation(snapshot);
        }

        let latest = self
            .tui_event_lag
            .load(std::sync::atomic::Ordering::Relaxed);
        let lag_changed = latest != self.seen_event_lag;
        let interval_elapsed =
            self.active_tasks_reconcile_last.elapsed() >= AGENTS_RECONCILE_INTERVAL;
        if (!lag_changed && !interval_elapsed) || self.active_tasks_reconcile_inflight {
            return;
        }
        self.seen_event_lag = latest;
        self.active_tasks_reconcile_last = std::time::Instant::now();
        let Some(tm) = self.session_processor.agent_manager.get().cloned() else {
            return;
        };
        self.active_tasks_reconcile_inflight = true;
        let slot = Arc::clone(&self.active_tasks_reconcile_result);
        if let Ok(handle) = tokio::runtime::Handle::try_current() {
            handle.spawn(async move {
                // `reconcile_snapshot`, not `tasks_snapshot`: a finished task
                // is reaped from the live map the moment it is reported, so a
                // dropped `SubagentComplete` would otherwise be beyond repair -
                // the registry would hold no trace of the task the painted row
                // is still spinning for. The snapshot carries the reaped
                // records for exactly that comparison.
                let snapshot = tm.reconcile_snapshot().await;
                if let Ok(mut guard) = slot.lock() {
                    *guard = Some(snapshot);
                } else {
                    tracing::warn!(
                        "active_tasks_reconcile_result mutex poisoned, snapshot dropped"
                    );
                }
            });
        } else {
            self.active_tasks_reconcile_inflight = false;
        }
    }

    /// Merge a task-registry snapshot into `active_tasks` (idempotent).
    ///
    /// Merge semantics (FR-054):
    /// - entries tracked by the registry but finished (completed, failed,
    ///   cancelled, timed out) are moved from `active_tasks` into the completed
    ///   history - the ghost a dropped completion event would otherwise leave
    ///   behind; a `terminating` run is still live and keeps its row;
    /// - registry `Running` entries missing from `active_tasks` are added
    ///   (repairing a dropped `SubagentStart` event);
    /// - registry `Suspended` entries keep their painted row (FR-049: a
    ///   suspended run is paused, not finished - it can be resumed and killed,
    ///   and the status refresh below keeps the painted status converged with
    ///   the registry);
    /// - entries NOT tracked by the registry (bench tasks, shell views) are
    ///   left untouched.
    ///
    /// The snapshot is a [`codemason_agent::task::AgentManager::reconcile_snapshot`],
    /// so it also carries the records of tasks the registry has already
    /// reaped. Those are finished, so they never paint a row; they are what
    /// retires a ghost whose entry was reaped before the completion event
    /// could repair it.
    ///
    /// NFR-008: every log line the merge emits is attributed to the affected
    /// child session (one line per removed ghost, one per re-added row) so the
    /// log panel and the output view agree on ownership.
    pub fn apply_registry_reconciliation(
        &mut self,
        snapshot: Vec<codemason_agent::task::TaskEntry>,
    ) {
        use codemason_agent::task::TaskStatus;
        let registry: HashMap<String, codemason_agent::task::TaskEntry> =
            snapshot.into_iter().map(|e| (e.id.clone(), e)).collect();

        // Ghosts the merge is about to drop need their identity captured first
        // so the removal log line can be attributed to the child session.
        // A row is a ghost only when the registry reports a TERMINAL status
        // (including `timed_out`); `suspended` and `terminating` runs are
        // still live and keep their painted row until they settle.
        let removed_ghosts: Vec<codemason_agent::task::TaskEntry> = registry
            .values()
            .filter(|entry| {
                entry.status.is_terminal() && self.active_tasks.iter().any(|t| t.id == entry.id)
            })
            .cloned()
            .collect();

        // Retire each ghost through history (FR-028) so a run whose
        // completion event was dropped still shows up in the finished list
        // with its real status.
        for ghost in &removed_ghosts {
            self.retire_reconciled_task(ghost);
        }

        // Add missing running entries; refresh status for tracked ones.
        let mut added: Vec<&codemason_agent::task::TaskEntry> = Vec::new();
        for (id, entry) in &registry {
            if let Some(existing) = self.active_tasks.iter_mut().find(|t| &t.id == id) {
                existing.status = entry.status.clone();
                if existing.model.is_none() {
                    existing.model = entry.model.clone();
                }
                // FR-012: the registry is authoritative for the waiter tally
                // too - an in-flight `wait_agents` caller increments it, so a
                // refresh that only copied the status would leave the Agents
                // panel showing a stale count.
                existing.waiter_count = entry.waiter_count;
            } else if entry.status == TaskStatus::Running
                // The snapshot can be older than the completion: a finished
                // task never runs again under its id, so it is not added.
                && self.agents_history.iter().all(|done| &done.id != id)
            {
                self.active_tasks.push(entry.clone());
                added.push(entry);
            }
        }

        // One attributed log line per affected task (NFR-008) instead of a
        // single unattributed summary, so the log panel's output filter and
        // the per-agent output view agree on which session the repair is for.
        for ghost in &removed_ghosts {
            self.push_log_for(
                LogLevel::Info,
                format!(
                    "[reconcile] removed stale row ({}) - registry reports it finished",
                    short_id(&ghost.id)
                ),
                None,
                Some(ghost.child_session_id.clone()),
            );
        }
        for entry in &added {
            self.push_log_for(
                LogLevel::Info,
                format!(
                    "[reconcile] re-added running task ({}) after dropped events",
                    short_id(&entry.id)
                ),
                None,
                Some(entry.child_session_id.clone()),
            );
        }
    }
}

/// Interval between periodic (lag-independent) Agents-panel reconciles.
///
/// The registry snapshot is authoritative and the merge idempotent, so this
/// poll is both cheap and silent when the panel is already in sync.
pub const AGENTS_RECONCILE_INTERVAL: std::time::Duration = std::time::Duration::from_millis(1500);

/// PERF-045: interval between housekeeping-poll passes in the main loop.
///
/// The cheap, periodic `poll_*`/`refresh_*` jobs (compaction/bench/newproj
/// result drains, stat refreshes, status/banner expiry, swarm and spinner
/// reconciliation) are collapsed into one pass per this interval.  Each job
/// keeps its own internal cadence; this gate only avoids invoking them on
/// wakes that are merely draining a keystroke or a single streamed token.
pub const HOUSEKEEPING_INTERVAL: std::time::Duration = std::time::Duration::from_millis(200);

/// Auto-dismiss timeout (in seconds) for the transient run-cost banner.
pub const RUN_COST_BANNER_EXPIRY_SECS: u64 = 15;

/// Grace period (in milliseconds) before a slash-command status auto-clears to
/// `"ready"`. Long enough to read the status, short enough to feel responsive.
pub const STATUS_EXPIRY_MS: u64 = 2000;

/// How often a pending question's countdown must repaint (spec `userquestion`
/// FR-019).
///
/// The widget shows the whole seconds left before the question settles, so a
/// wake once a second is exactly what keeps that number from freezing on an
/// idle window; [`App::next_timer_due`] arms it while the focused session has a
/// question pending. It is deliberately never longer than a second: a slower
/// tick would let the displayed second skip.
pub const QUESTION_COUNTDOWN_TICK: std::time::Duration = std::time::Duration::from_secs(1);

/// Default maximum number of entries the message input queue may hold
/// (FR-004, FR-015).
///
/// Submissions beyond this limit are rejected with a status message rather
/// than silently dropped. The cap can be overridden by the
/// `input_queue_capacity` config field (clamped to `1..=99`); this constant
/// supplies the fallback default and aliases the canonical
/// [`codemason_config::DEFAULT_INPUT_QUEUE_CAPACITY`]. The counter is zero-padded
/// to two digits, so the default of 32 keeps the rendered prefix comfortably
/// within `99`.
pub const MAX_INPUT_QUEUE: usize = codemason_config::DEFAULT_INPUT_QUEUE_CAPACITY;

/// Index of the `Yes` option in the `Clear the input queue?` confirmation dialog
/// (spec `inputqueue` FR-033).
pub const QUEUE_CLEAR_CONFIRM_YES: usize = 0;

/// Index of the `No` option in the `Clear the input queue?` confirmation dialog.
/// `No` is the default selection so pressing `Enter` without changing the
/// selection does not empty the queue (spec `inputqueue` FR-034).
pub const QUEUE_CLEAR_CONFIRM_NO: usize = 1;

/// Index of the `Yes` option in the `Clear this project's memory?` confirmation
/// dialog (opened by `/memory clear`).
pub const MEMORY_CLEAR_CONFIRM_YES: usize = 0;

/// Index of the `No` option in the `Clear this project's memory?` confirmation
/// dialog. `No` is the default selection so pressing `Enter` without changing
/// the selection does not clear memory.
pub const MEMORY_CLEAR_CONFIRM_NO: usize = 1;

/// Index of the `Yes` option in the `Prune messages older than N days?`
/// confirmation dialog (opened by `/db prune` without `--dry-run`).
pub const DB_PRUNE_CONFIRM_YES: usize = 0;

/// Index of the `No` option in the `Prune messages older than N days?`
/// confirmation dialog. `No` is the default selection so pressing `Enter`
/// without changing the selection does not delete messages.
pub const DB_PRUNE_CONFIRM_NO: usize = 1;

/// Index of the `Yes` option in the `Delete every compaction summary?`
/// confirmation dialog (opened by `/compact prune --all`).
pub const COMPACT_PRUNE_CONFIRM_YES: usize = 0;

/// Index of the `No` option in the `Delete every compaction summary?`
/// confirmation dialog. `No` is the default selection so pressing `Enter`
/// without changing the selection does not delete summaries.
pub const COMPACT_PRUNE_CONFIRM_NO: usize = 1;

/// Index of the `Quit` option in the quit confirmation dialog.
pub const QUIT_CONFIRM_QUIT: usize = 0;

/// Index of the `Cancel` option in the quit confirmation dialog. `Cancel` is
/// the default selection so pressing `Enter` without changing the selection
/// does not quit.
pub const QUIT_CONFIRM_CANCEL: usize = 1;

/// Index of the `Yes` option in the destructive row-action confirmation dialog
/// (spec `agentui` T-009, FR-036, FR-037, FR-040).
pub const ROW_ACTION_CONFIRM_YES: usize = 0;

/// Index of the `No` option in the destructive row-action confirmation dialog.
/// `No` is the default selection so a stray `Enter` cannot terminate a task or
/// teammate (FR-069).
pub const ROW_ACTION_CONFIRM_NO: usize = 1;

/// Index of the `Merge` option in the **Merge it** confirmation dialog.
pub const MERGE_IT_CONFIRM_YES: usize = 0;

/// Index of the `Cancel` option in the **Merge it** confirmation dialog.
/// `Cancel` is the default selection so a stray `Enter` merges nothing.
pub const MERGE_IT_CONFIRM_NO: usize = 1;

/// Row index of the `Next` option in the queue-control menu (spec `inputqueue`
/// FR-021).
pub const QUEUE_MENU_ROW_NEXT: usize = 0;

/// Row index of the `Stop`/`Resume` option in the queue-control menu.
pub const QUEUE_MENU_ROW_HALT: usize = 1;

/// Row index of the `Clear` option in the queue-control menu.
pub const QUEUE_MENU_ROW_CLEAR: usize = 2;

/// Row index of the `Show` option in the queue-control menu. Selecting it opens
/// the scrollable queue-entry panel.
pub const QUEUE_MENU_ROW_SHOW: usize = 3;

/// Number of rows the queue-control menu presents.
pub const QUEUE_MENU_ROWS: usize = 4;

/// Maximum number of entries retained in the input history.
///
/// Both the load path (`App::load_input_history`) and the append path
/// (`App::add_to_history`) trim through the single `App::trim_input_history`
/// helper so the two call sites cannot diverge (MEDIUM-4).
pub const INPUT_HISTORY_MAX: usize = 100;

/// Serialise history entries to a newline-separated string.
///
/// Each entry has its backslashes escaped (`\` -> `\\`) and embedded newlines
/// escaped (`\n` -> `\n` literal two-char sequence) so that multiline entries
/// survive a round-trip through the file format without being split.
fn history_entries_to_string(entries: &[String]) -> String {
    entries
        .iter()
        .map(|e| e.replace('\\', "\\\\").replace('\n', "\\n"))
        .collect::<Vec<_>>()
        .join("\n")
}

/// The history file as one window last saw it, and the entries that window
/// added since (UI-02). See `App::history_sync`.
// reason: crate-internal by design; `pub` here trips the CI dead-code gate
// (-D unreachable_pub), so keep pub(crate) and silence the opposing lint.
#[allow(clippy::redundant_pub_crate)]
#[derive(Debug, Default)]
pub(crate) struct HistorySync {
    /// The entries the file held when this window last read or wrote it.
    pub(crate) on_disk: Vec<String>,
    /// Entries this window added since then, oldest first.
    pub(crate) added: Vec<String>,
    /// Whether a save has merged with another window's writes. From then on
    /// the window's in-memory history no longer matches the file, so every
    /// later save appends to the file rather than replacing it.
    pub(crate) merged: bool,
}

/// Parse the history file's content into entries, skipping blank lines.
fn parse_history(content: &str) -> Vec<String> {
    content
        .lines()
        .filter(|line| !line.is_empty())
        .map(unescape_history_line)
        .collect()
}

/// Write `entries` to the history file, merging with another window's writes
/// (UI-02).
///
/// When the file still holds what this window last saw, it is replaced by
/// `entries` as before. When another window has changed it since (or an
/// earlier save already merged), this window's added entries are appended to
/// the file's current entries instead (a repeat of the last entry is
/// skipped), trimmed to [`INPUT_HISTORY_MAX`]. Either way `sync` records the written entries and
/// forgets the added ones. The lock is held across the read and the write, so
/// the window's own two save paths cannot interleave.
///
/// # Returns
/// The number of entries written.
///
/// # Errors
/// Returns an error when the file cannot be read or written.
fn save_history_merged(
    path: &std::path::Path,
    entries: &[String],
    sync: &std::sync::Mutex<HistorySync>,
) -> std::io::Result<usize> {
    let mut sync = sync
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner);
    let disk = match std::fs::read_to_string(path) {
        Ok(content) => Some(parse_history(&content)),
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => None,
        Err(e) => return Err(e),
    };
    let changed_elsewhere = disk.as_ref().is_some_and(|disk| *disk != sync.on_disk);
    let to_write = if changed_elsewhere || sync.merged {
        sync.merged = true;
        let mut merged = disk.unwrap_or_default();
        for entry in &sync.added {
            if merged.last() != Some(entry) {
                merged.push(entry.clone());
            }
        }
        let overflow = merged.len().saturating_sub(INPUT_HISTORY_MAX);
        merged.drain(..overflow);
        merged
    } else {
        entries.to_vec()
    };
    write_history_atomic(path, &history_entries_to_string(&to_write))?;
    let written = to_write.len();
    sync.on_disk = to_write;
    sync.added.clear();
    Ok(written)
}

/// Decode a single history line back to its original content.
///
/// Reverses the encoding applied by [`history_entries_to_string`]:
/// `\\` -> `\` and `\n` (literal two-char) -> newline.
///
/// Uses a single-pass character scan instead of chained `replace` calls to
/// avoid the order-dependent corruption that occurs when an entry contains a
/// literal backslash followed by `n` (e.g. `\n` -> `\\n` on encode, then
/// `replace("\\n", "\n")` wrongly matches the second backslash on decode).
fn unescape_history_line(line: &str) -> String {
    let mut result = String::with_capacity(line.len());
    let mut chars = line.chars();
    while let Some(c) = chars.next() {
        if c == '\\' {
            match chars.next() {
                Some('n') => result.push('\n'),
                Some('\\') => result.push('\\'),
                Some(other) => {
                    result.push('\\');
                    result.push(other);
                }
                None => result.push('\\'),
            }
        } else {
            result.push(c);
        }
    }
    result
}

/// Write the history file through a temp file in the same directory and a
/// rename (UI-02), so a crash or a full disk mid-write leaves the previous
/// history in place instead of a truncated file.
fn write_history_atomic(path: &std::path::Path, content: &str) -> std::io::Result<()> {
    let parent = path.parent().unwrap_or_else(|| std::path::Path::new("."));
    let temp = tempfile::NamedTempFile::new_in(parent)?;
    std::fs::write(temp.path(), content)?;
    temp.persist(path).map_err(|e| e.error)?;
    Ok(())
}

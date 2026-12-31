//! Configuration loading, merging, and types for codemason.
//!
//! [`Config`] is loaded via [`Config::load`] with a layered precedence:
//! compiled defaults -> global file -> project file -> `CODEMASON_CONFIG` env ->
//! `CODEMASON_CONFIG_CONTENT` env. Provider, agent, MCP server, and permission
//! settings are all configured here.

use crate::compaction::{CompactionConfig, CompactionModelRef};
use crate::drift_watch::DriftWatchConfig;
use crate::formatter::FormatterConfig;
use crate::gcf::GcfConfig;
use crate::hosted::{KubernetesBackendConfig, SandboxLimits};
use crate::i18n::I18nConfig;
use crate::openai::OpenAiConfig;
use crate::permission::PermissionRule;
use crate::retention::StorageConfig;
use crate::security_analyzer::SecurityAnalyzerConfig;
use crate::tools::ToolsConfig;
use crate::websearch::WebsearchConfig;
use anyhow::bail;
use serde::{Deserialize, Deserializer, Serialize, Serializer};
use serde_json::Value;
use std::collections::HashMap;
use std::path::{Path, PathBuf};

/// A config file's modification time and size, as recorded by the M-025 load
/// cache.
type FileStamp = (std::time::SystemTime, u64);

/// M-025: a cached resolved [`Config`] plus the mtimes and sizes of the
/// on-disk config files that contributed to it. The cache is valid while
/// none of those mtimes or sizes change; the env-var overrides
/// (`CODEMASON_CONFIG` / `CODEMASON_CONFIG_CONTENT`) bypass the cache entirely
/// because env vars have no mtime to track. Size is tracked because file
/// system mtimes can be coarse (1 second granularity), so two writes within
/// the same second would otherwise return a stale config.
struct CachedConfigFile {
    /// The resolved config.
    config: Config,
    /// `(path, mtime, size)` for each on-disk config file that contributed.
    mtimes: Vec<(PathBuf, Option<FileStamp>)>,
    /// The cwd the cache was built for (the project config path is relative).
    cwd: PathBuf,
    /// The `XDG_CONFIG_HOME` value the cache was built for (it selects the
    /// global config directory, and has no mtime to track).
    xdg: Option<std::ffi::OsString>,
}

/// Top-level codemason configuration.
///
/// `Debug` is hand-written (see below) so secret-bearing fields are redacted
/// rather than printed by a `{:?}`/`tracing::debug!(?config)`.
#[derive(Clone, Serialize, Deserialize)]
pub struct Config {
    /// Display name of the user.
    #[serde(default)]
    pub username: Option<String>,
    /// GUI colour theme at startup: `"system"` (follow the operating system
    /// between dark and light), `"dark"`, `"light"`, or a theme name such as
    /// `"high-contrast"` or `"nord"`.
    ///
    /// Unset or unrecognised means `"system"`. Choosing a theme with `/theme`,
    /// its picker or the command palette writes this key in the user-global
    /// config.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub theme: Option<String>,
    /// Transcript verbosity at startup: `"low"`, `"medium"` or `"high"`.
    ///
    /// Unset or unrecognised means `low`. `/verbosity` changes it for the
    /// running window without writing this key.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub verbosity: Option<String>,
    /// How thinking text shows at startup: `"collapsed"`, `"expanded"` or
    /// `"hidden"`. Unset or unrecognised means `collapsed`.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub thinking_display: Option<String>,
    /// The GUI's leader key, e.g. `"Ctrl+G"`: pressed before a second key
    /// (`<leader> m` opens the model picker). Unset means `Ctrl+G`; `"none"`
    /// turns leader sequences off.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub leader: Option<String>,
    /// How long, in milliseconds, the GUI waits for the key after the
    /// leader. Unset means 2000.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub leader_timeout_ms: Option<u64>,
    /// Name of the agent to use when none is specified.
    #[serde(default = "default_agent_name", alias = "defaultAgent")]
    pub default_agent: String,
    #[serde(skip)]
    specified_default_agent: bool,
    /// LLM provider configurations keyed by provider id.
    #[serde(default)]
    pub provider: HashMap<String, ProviderConfig>,
    /// The model costs that the user set, by provider and model. `None` while
    /// no project's config is merged in: then `provider` holds only theirs. See
    /// [`Self::user_model_cost`].
    #[serde(skip)]
    user_model_costs: Option<HashMap<String, HashMap<String, Cost>>>,
    /// Global permission rules applied to all agents.
    #[serde(default)]
    pub permission: Vec<crate::permission::PermissionRule>,
    /// The part of `permission` that a project's config added; see
    /// [`Self::permission_groups`].
    #[serde(skip)]
    project_permission: std::ops::Range<usize>,
    /// Per-agent configuration overrides keyed by agent name.
    #[serde(default)]
    pub agent: HashMap<String, AgentConfig>,
    /// Agentic loop defaults (spec `agentloop`).
    ///
    /// Loop-level fallbacks applied to every `/loop` run: the step budget
    /// ([`LoopConfig::max_steps`], default 512), the token cost budget
    /// ([`LoopConfig::cost_limit`]), the recoverable-error retry allowance
    /// ([`LoopConfig::error_retry_allowance`], default 3), and the
    /// destructive-action checkpoint switch ([`LoopConfig::checkpoints`],
    /// default on).
    #[serde(
        default,
        rename = "loop",
        skip_serializing_if = "LoopConfig::is_default"
    )]
    pub r#loop: LoopConfig,
    /// User-defined slash-command shortcuts.
    #[serde(default)]
    pub command: HashMap<String, CommandDef>,
    /// MCP server definitions keyed by server id.
    #[serde(default)]
    pub mcp: HashMap<String, McpServerConfig>,
    /// Additional instruction strings appended to agent prompts.
    #[serde(default)]
    pub instructions: Vec<String>,
    /// Language the model must answer in, e.g. `"English"`.
    ///
    /// Injected into the system prompt as a dedicated standing section so the
    /// model keeps answering in this language even when its training data or
    /// the surrounding material is dominated by another one (DeepSeek models
    /// default to Chinese without an explicit constraint).
    ///
    /// Defaults to `"English"`, so a config that never mentions the key still
    /// pins the answer language. A blank value is the explicit opt-out: it
    /// emits no section and leaves the model's own default untouched.
    #[serde(default = "default_response_language")]
    #[serde(skip_serializing_if = "Option::is_none")]
    pub response_language: Option<String>,
    /// Additional directories to scan for skill definitions.
    #[serde(default)]
    pub skill_dirs: Vec<String>,
    /// Feature flags for experimental functionality.
    #[serde(default)]
    pub experimental: ExperimentalFlags,
    /// Lifecycle hooks (placeholder - hooks module not yet extracted).
    #[serde(default)]
    pub hooks: Vec<serde_json::Value>,
    /// User-defined bash command allowlist and denylist additions.
    #[serde(default)]
    pub bash: BashConfig,
    /// User-defined directory/file path allowlist and denylist additions.
    #[serde(default)]
    pub dirs: DirsConfig,
    /// Tavily search API key for the websearch tool.
    ///
    /// Can also be set via the `TAVILY_API_KEY` environment variable. The
    /// environment variable takes precedence over this config field.
    #[serde(default)]
    pub tavily_api_key: Option<String>,
    /// LangSearch API key for the `mf_search` tool.
    ///
    /// Stored in `codemason.json` (global or project). When present, `mf_search`
    /// will query the LangSearch Web Search API as an additional backend. The
    /// key is masked in diagnostics and never logged.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub langsearch_api_key: Option<String>,
    /// Perplexity API key for the `mf_search` tool.
    ///
    /// Stored in `codemason.json` (global or project). When present, `mf_search`
    /// will query the Perplexity Sonar API as an additional backend. The key
    /// is masked in diagnostics and never logged.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub perplexity_api_key: Option<String>,
    /// OpenAlex polite-pool email for the `mf_search` tool.
    ///
    /// OpenAlex is a keyless backend (no API key required), but appending a
    /// `mailto=<email>` query parameter to each request participates in the
    /// OpenAlex polite pool and raises the daily request limit. Can also be
    /// set via the `OPENALEX_EMAIL` environment variable; the environment
    /// variable takes precedence over this config field. The email is masked
    /// in diagnostics and never logged in plain text.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub openalex_email: Option<String>,
    /// Exa Search API key for the `mf_search` tool.
    ///
    /// Stored in `codemason.json` (global or project). When present, `mf_search`
    /// will query the Exa Search API as an additional backend. Can also be
    /// set via the `EXA_API_KEY` environment variable; the environment
    /// variable takes precedence over this config field. The key is masked
    /// in diagnostics and never logged.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub exa_api_key: Option<String>,
    /// Serper (Google Search) API key for the `mf_search` tool.
    ///
    /// Stored in `codemason.json` (global or project). When present, `mf_search`
    /// will query the Serper Search API as an additional backend. Can also be
    /// set via the `SERPER_API_KEY` environment variable; the environment
    /// variable takes precedence over this config field. The key is masked
    /// in diagnostics and never logged.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub serper_api_key: Option<String>,
    /// Web-search engine switches: which `mf_search` backends run.
    ///
    /// The engines' API keys are the flat fields above; this section carries
    /// only the on/off switch, so an engine a config never mentions runs as
    /// before. Default: nothing switched off.
    #[serde(default, skip_serializing_if = "WebsearchConfig::is_default")]
    pub websearch: WebsearchConfig,
    /// Code index configuration (codebase indexing & search).
    #[serde(default)]
    pub code_index: CodeIndexConfig,
    /// LLM streaming configuration (timeouts, retries).
    #[serde(default)]
    pub stream: StreamConfig,
    /// Sub-agent panel configuration (spec `agentssetup` FR-021, FR-036,
    /// NFR-004).
    ///
    /// Carries the cap on the Agents window's completed-history section, so a
    /// long session's panel memory stays constant in the number of tasks ever
    /// spawned. The section is omitted from a serialised config while it is at
    /// its defaults, so a config that has never set it round-trips unchanged.
    #[serde(default, skip_serializing_if = "AgentsConfig::is_default")]
    pub agents: AgentsConfig,
    /// Memory system configuration (blocks, structured store, retrieval).
    #[serde(default)]
    pub memory: MemoryConfig,
    /// Context compaction configuration (OpenCode-derived summarisation).
    ///
    /// When `auto` is `true`, the agent summarises conversation history before
    /// sending a request that would exceed the configured threshold or
    /// buffer.
    #[serde(default)]
    pub compaction: CompactionConfig,
    /// GCF (Graph Compact Format) encoding of JSON tool results for the LLM
    /// view (spec `gcf`, FR-001).
    ///
    /// Default: disabled - a config file with no `gcf` section means tool
    /// results are never encoded; the `gcf` key is omitted from serialisation
    /// while `enabled` is `false`.
    #[serde(default, skip_serializing_if = "GcfConfig::is_default")]
    pub gcf: GcfConfig,
    /// Formatters run on files after a file-writing tool writes them.
    ///
    /// Default: disabled. Honoured only from the user-global config: a
    /// formatter is a subprocess, and several load configuration and plugins
    /// from the project they format.
    #[serde(default, skip_serializing_if = "FormatterConfig::is_default")]
    pub formatter: FormatterConfig,
    /// Session-message retention configuration.
    ///
    /// Retention is opt-in: with no `storage` section no message is ever
    /// expired. When enabled, messages older than
    /// [`RetentionConfig::message_days`] are deleted from the session store;
    /// session rows are kept so an old conversation remains resumable with an
    /// empty transcript.
    ///
    /// [`RetentionConfig::message_days`]: crate::retention::RetentionConfig::message_days
    #[serde(default, skip_serializing_if = "StorageConfig::is_default")]
    pub storage: StorageConfig,
    /// GitLab integration configuration.
    #[serde(default)]
    pub gitlab: GitLabIntegrationConfig,
    /// Pull/merge request integration: GitHub Enterprise hosts (spec
    /// SESSIONMENU FR-21). User-global only; a project-local file cannot
    /// set it.
    #[serde(default, skip_serializing_if = "VcsConfig::is_default")]
    pub vcs: VcsConfig,
    /// Agent-loop performance configuration (AgentPerf FR-027).
    ///
    /// Controls the per-step wall-clock budget, the per-stream stall
    /// timeout, the maximum number of concurrent tool calls, and the
    /// master enable switch.  See
    /// `specs/AgentPerf/SPEC.md` for the full schema.
    #[serde(default)]
    pub agent_perf: AgentPerfConfig,
    /// YOLO mode - bypass command validation and tool restrictions.
    #[serde(default)]
    pub yolo: bool,
    /// The saved `DESK` switch, which counts only with its proof (see
    /// [`crate::desk`]). User-global only.
    #[serde(default, skip_serializing_if = "crate::desk::DeskConfig::is_default")]
    pub desk: crate::desk::DeskConfig,
    /// Edit-operation logging enabled for `Edit` and `multi_edit`.
    #[serde(default)]
    pub edit_log: bool,
    /// Activity-log recording enabled (default: `true`).
    ///
    /// When `true`, agent execution events (model messages, tool calls,
    /// tool results, permission decisions, etc.) are recorded to the
    /// activity-log SQLite database. Toggled via `/alog on|off`.
    #[serde(default = "default_true")]
    pub activity_log: bool,
    /// User-defined price overrides for cost estimation (FR-011).
    ///
    /// Each entry overrides the built-in price table for a specific model.
    /// Prices are in USD per 1,000,000 tokens.
    #[serde(default)]
    pub prices: Vec<PriceEntry>,
    /// Whether the list prices are downloaded from models.dev once a day
    /// (default: `true`). A project's config cannot change it.
    #[serde(default = "default_true")]
    pub price_refresh: bool,
    /// Spec-Driven Development (SDD) capability toggles (FR-019).
    ///
    /// All flags default to `false` (opt-in). New SDD artifacts and gates are
    /// generated only when the corresponding flag is enabled, so existing
    /// workflows are not disrupted.
    #[serde(default, skip_serializing_if = "SddConfig::is_empty")]
    pub sdd: SddConfig,
    /// Dynamic trigger rule system configuration (spec `piegap` FR-002).
    ///
    /// Controls the poll interval, feature gate, and maximum rules per session
    /// for natural-language trigger rules.
    #[serde(
        default,
        skip_serializing_if = "crate::trigger::TriggerConfig::is_empty"
    )]
    pub trigger: crate::trigger::TriggerConfig,
    /// Pie feature gap toggles (spec `piegap` FR-016, FR-018).
    ///
    /// Each flag gates a standalone pie-derived feature so that existing
    /// workflows are not disrupted. All flags default to `false` - features are
    /// opt-in. When a flag is disabled, the corresponding feature is inactive.
    #[serde(default, skip_serializing_if = "PieGapConfig::is_empty")]
    pub piegap: PieGapConfig,
    /// Research subsystem configuration (spec `hyperresearch` FR-011, FR-012).
    ///
    /// Controls open-access recovery, Unpaywall contact email, and the
    /// minimum full-text length that triggers OA recovery. All fields default to
    /// disabled / empty so existing workflows are not disrupted.
    #[serde(default, skip_serializing_if = "ResearchConfig::is_empty")]
    pub research: ResearchConfig,
    /// Plugin subsystem configuration (spec `plugins`; FR-001, FR-017).
    ///
    /// Loaded and merged with the same precedence as other optional config
    /// sections: the overlay section wins when present (project config
    /// overrides user-global). `None` means the compiled defaults apply.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub plugins: Option<crate::plugins::PluginsConfig>,
    /// Connector subsystem configuration (spec `connectors` FR-007, FR-021,
    /// FR-024).
    ///
    /// Loaded and merged with the same precedence as other optional config
    /// sections: the overlay section wins when present (project config
    /// overrides user-global). `None` means the compiled defaults apply.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub connectors: Option<crate::connectors::ConnectorsConfig>,
    /// The `scheduled` block: the scheduled jobs of the config and how they
    /// are run (spec `openhands` T-016; FR-013, FR-014, FR-033).
    ///
    /// Loaded and merged with the same precedence as other optional config
    /// sections: the overlay section wins when present (project config
    /// overrides user-global). `None` means the compiled defaults apply; the
    /// scheduler, webhook ingress, and run history are all driven from this
    /// block.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub scheduled: Option<crate::scheduled::ScheduledConfig>,
    /// Maximum number of messages the TUI message input queue may hold
    /// (spec `inputqueue` FR-015).
    ///
    /// When `None` the queue falls back to [`DEFAULT_INPUT_QUEUE_CAPACITY`]
    /// (32). Values are clamped to `1..=99` by
    /// [`Config::effective_input_queue_capacity`]; the per-run queue is never
    /// persisted.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub input_queue_capacity: Option<usize>,
    /// Execution backend a tool invocation is dispatched to (spec `openhands`
    /// FR-001, FR-019).
    ///
    /// Accepts a label (`local`, `docker`, `podman`, `remote`) or an object
    /// carrying `id` plus optional connection fields; use
    /// [`ExecutionBackendKind`] / [`BackendConfig`] to read it.
    /// [`Config::effective_execution_backend`] resolves the active kind and
    /// falls back to `local` when nothing is configured.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub execution_backend: Option<ExecutionBackend>,
    /// Configured execution backends (the backend registry, FR-004).
    ///
    /// Entries are selectable by `execution_backend` and read by the container
    /// backend (T-002, for image and workspace) and the registry (T-004, for
    /// health and the TUI switcher).
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub backends: Vec<BackendConfig>,
    /// ACP (Agent Client Protocol) client configuration (spec `openhands`
    /// FR-015, FR-022, FR-036).
    ///
    /// `None` means the ACP subsystem is inert: no external agent is spawned and
    /// no ACP agent appears in the picker. When present, each registered agent is
    /// driveable over JSON-RPC on stdio.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub acp: Option<AcpConfig>,
    /// UI internationalisation configuration (spec `openhands` FR-027).
    ///
    /// Opt-in and omitted from the default config: when `None` the subsystem is
    /// inert and user-facing strings render in English. When present,
    /// [`crate::i18n::resolve`] resolves the effective locale and catalogue.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub i18n: Option<I18nConfig>,
    /// OpenAI-compatible inbound surface configuration (spec `openhands`
    /// FR-012, FR-024, FR-032).
    ///
    /// Opt-in and omitted from the default config: the `/v1` endpoints are
    /// always mounted behind the native bearer-token check, and this section
    /// additionally carries the surface's bearer token and arms the FR-032
    /// refuse-to-start gate when the surface is enabled without one.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub openai: Option<OpenAiConfig>,
    /// LLM security-analyzer configuration (spec `openhands` FR-006, FR-016,
    /// FR-017).
    ///
    /// Opt-in and omitted from the default config: when `None` the analyzer is
    /// inert and the static permission rules decide alone. When present and
    /// enabled, each proposed tool action is evaluated by an LLM that returns an
    /// allow/ask/deny verdict with a rationale before the action is permitted or
    /// refused.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub security_analyzer: Option<SecurityAnalyzerConfig>,
    /// Drift watcher (spec `driftwatch` FR-001): asks a local Laya server
    /// whether the agent is on track. Opt-in and user-global only; absent by
    /// default.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub drift_watch: Option<DriftWatchConfig>,
    /// Tool-name alias resolution, alias advertisement and the payload trace
    /// (spec `uniformtools` FR-015, FR-017).
    ///
    /// Default: every switch off, and the whole section is omitted from a
    /// serialised config while it is at those defaults, so a build that has
    /// never seen the section writes a byte-identical `codemason.json` and
    /// resolves every inbound name against the registry alone.
    #[serde(default, skip_serializing_if = "ToolsConfig::is_default")]
    pub tools: ToolsConfig,
    /// Paths of configuration files that were loaded during [`Config::load`].
    #[serde(skip)]
    pub config_paths: Vec<PathBuf>,
}

/// Explicit [`Default`] for [`Config`] (ANTIPAT M-7).
///
/// The derive would zero every bool and leave `default_agent` empty, which
/// drifts from the serde field defaults (`default_agent == "general"`,
/// `activity_log == true`). Keeping the two in sync here means every
/// `Config::default()` - including the processor's load-failure fallback -
/// observes the same defaults as a config file with the keys omitted, so the
/// load-time workaround is no longer needed.
/// Replace `slot` with `value` when the overlay set it: the "overlay wins
/// when present" rule `Config::merge_inner` applies to most optional fields.
fn override_some<T>(slot: &mut Option<T>, value: Option<T>) {
    if value.is_some() {
        *slot = value;
    }
}

impl Default for Config {
    fn default() -> Self {
        Self {
            username: None,
            theme: None,
            verbosity: None,
            thinking_display: None,
            leader: None,
            leader_timeout_ms: None,
            default_agent: default_agent_name(),
            specified_default_agent: false,
            provider: HashMap::new(),
            permission: Vec::new(),
            project_permission: 0..0,
            user_model_costs: None,
            agent: HashMap::new(),
            r#loop: LoopConfig::default(),
            command: HashMap::new(),
            mcp: HashMap::new(),
            instructions: Vec::new(),
            response_language: Some("English".to_string()),
            skill_dirs: Vec::new(),
            experimental: ExperimentalFlags::default(),
            hooks: Vec::new(),
            bash: BashConfig::default(),
            dirs: DirsConfig::default(),
            tavily_api_key: None,
            langsearch_api_key: None,
            perplexity_api_key: None,
            openalex_email: None,
            exa_api_key: None,
            serper_api_key: None,
            websearch: WebsearchConfig::default(),
            code_index: CodeIndexConfig::default(),
            stream: StreamConfig::default(),
            agents: AgentsConfig::default(),
            memory: MemoryConfig::default(),
            compaction: CompactionConfig::default(),
            gcf: GcfConfig::default(),
            formatter: FormatterConfig::default(),
            storage: StorageConfig::default(),
            gitlab: GitLabIntegrationConfig::default(),
            vcs: VcsConfig::default(),
            agent_perf: AgentPerfConfig::default(),
            yolo: false,
            desk: crate::desk::DeskConfig::default(),
            edit_log: false,
            activity_log: true,
            prices: Vec::new(),
            price_refresh: true,
            sdd: SddConfig::default(),
            trigger: crate::trigger::TriggerConfig::default(),
            piegap: PieGapConfig::default(),
            research: ResearchConfig::default(),
            plugins: None,
            connectors: None,
            scheduled: None,
            input_queue_capacity: None,
            execution_backend: None,
            backends: Vec::new(),
            acp: None,
            i18n: None,
            openai: None,
            security_analyzer: None,
            drift_watch: None,
            tools: ToolsConfig::default(),
            config_paths: Vec::new(),
        }
    }
}

/// Redacted [`Debug`] rendering of [`Config`] (ANTIPAT H-2).
///
/// `Config` carries plaintext secrets (`tavily_api_key`,
/// `langsearch_api_key`, `perplexity_api_key`, `exa_api_key`,
/// `serper_api_key`, `gitlab.token`). A derived `Debug` printed them verbatim on any
/// `{:?}`/`{cfg:?}`/`tracing::debug!(?cfg)`; this impl mirrors the MS-05
/// decision to drop derived `Debug` from `codemason_types::Event`.
///
/// The rendering is produced by [`render_redacted`], which serialises to JSON
/// and then routes the text through [`codemason_types::sanitize::redact_secrets`],
/// so a secret is masked even if a new secret-bearing field is added later.
///
/// Implemented once for every secret-bearing config struct via
/// [`redacted_debug_impl`], so a new type opts in with a single invocation
/// rather than a hand-copied `Debug` body.
macro_rules! redacted_debug_impl {
    ($($ty:ty),+ $(,)?) => {
        $(
            impl std::fmt::Debug for $ty {
                fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
                    f.write_str(&render_redacted(self))
                }
            }
        )+
    };
}
redacted_debug_impl!(Config);

/// Render a config value as redacted JSON for [`Config`]'s `Debug` impl.
///
/// Falls back to a fixed placeholder when serialisation fails, so the impl can
/// never panic and never leaks a partially-rendered value.
///
/// Public so a secret-bearing config in another crate can reuse this one
/// implementation rather than hand-writing a second `Debug` body.
#[must_use]
pub fn render_redacted<T: serde::Serialize>(value: &T) -> String {
    match serde_json::to_string_pretty(value) {
        Ok(json) => codemason_types::sanitize::redact_secrets(&json),
        Err(e) => format!("<config: unserialisable: {e}>"),
    }
}

/// Default capacity of the TUI message input queue (spec `inputqueue` FR-015).
pub const DEFAULT_INPUT_QUEUE_CAPACITY: usize = 32;

/// Minimum configurable input-queue capacity.
const MIN_INPUT_QUEUE_CAPACITY: usize = 1;

/// Maximum configurable input-queue capacity.
///
/// Mirrors the two-digit queue counter, which clamps at `99` (FR-009).
const MAX_INPUT_QUEUE_CAPACITY: usize = 99;

/// Agent-loop performance configuration (AgentPerf FR-027).
///
/// All fields are optional and have sensible defaults; the agent
/// action loop consults this struct at startup and on every step.
///
/// # Example
///
/// ```jsonc
/// {
///   "agent_perf": {
///     "enabled": true,
///     "step_budget_secs": 300,
///     "stall_timeout_secs": 60,
///     "max_concurrent_tools": 4,
///     "parallel_independent_tools": true
///   }
/// }
/// ```
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct AgentPerfConfig {
    /// Master switch for the entire perf subsystem.
    /// When `false`, every performance optimisation short-circuits.
    #[serde(default = "default_true")]
    pub enabled: bool,
    /// Maximum wall-clock seconds per agent step.
    #[serde(default = "default_step_budget_secs")]
    pub step_budget_secs: u64,
    /// Maximum seconds without a stream delta before stall recovery
    /// fires.
    #[serde(default = "default_stall_timeout_secs")]
    pub stall_timeout_secs: u64,
    /// Maximum parallel tool calls per turn.
    #[serde(default = "default_max_concurrent_tools")]
    pub max_concurrent_tools: u32,
    /// Execute independent tool calls in parallel.
    #[serde(default = "default_true")]
    pub parallel_independent_tools: bool,
}

fn default_step_budget_secs() -> u64 {
    300
}

/// Serde default for [`Config::response_language`]: a config that omits the key
/// still pins the answer language, so a model that would otherwise drift (a
/// DeepSeek model reverting to Chinese) is constrained without any setup. A
/// blank value written explicitly is the opt-out.
fn default_response_language() -> Option<String> {
    Some("English".to_string())
}

fn default_stall_timeout_secs() -> u64 {
    60
}

fn default_max_concurrent_tools() -> u32 {
    std::thread::available_parallelism()
        .map(|n| n.get() as u32)
        .unwrap_or(4)
        .min(4)
}

impl Default for AgentPerfConfig {
    fn default() -> Self {
        Self {
            enabled: true,
            step_budget_secs: default_step_budget_secs(),
            stall_timeout_secs: default_stall_timeout_secs(),
            max_concurrent_tools: default_max_concurrent_tools(),
            parallel_independent_tools: true,
        }
    }
}

/// Minimum allowed `agent_perf.step_budget_secs` / `stall_timeout_secs`
/// (ANTIPAT M-11).
///
/// Below this a step budget or stall timeout is too small to be useful and
/// almost certainly a misconfiguration.
const MIN_AGENT_PERF_TIMEOUT_SECS: u64 = 5;

/// Minimum allowed `agent_perf.max_concurrent_tools` (ANTIPAT M-11).
///
/// At least one tool must be allowed to run per turn.
const MIN_AGENT_PERF_CONCURRENT_TOOLS: u32 = 1;

impl AgentPerfConfig {
    /// Validate the configuration and return a list of any problems.
    ///
    /// The agent loop calls this on startup and refuses to start
    /// if `validate()` returns a non-empty list.
    #[must_use]
    pub fn validate(&self) -> Vec<String> {
        let mut problems = Vec::new();
        if self.step_budget_secs < MIN_AGENT_PERF_TIMEOUT_SECS {
            problems.push(format!(
                "agent_perf.step_budget_secs must be >= {MIN_AGENT_PERF_TIMEOUT_SECS} (got {})",
                self.step_budget_secs
            ));
        }
        if self.stall_timeout_secs < MIN_AGENT_PERF_TIMEOUT_SECS {
            problems.push(format!(
                "agent_perf.stall_timeout_secs must be >= {MIN_AGENT_PERF_TIMEOUT_SECS} (got {})",
                self.stall_timeout_secs
            ));
        }
        if self.max_concurrent_tools < MIN_AGENT_PERF_CONCURRENT_TOOLS {
            problems.push(format!(
                "agent_perf.max_concurrent_tools must be >= {MIN_AGENT_PERF_CONCURRENT_TOOLS} (got {})",
                self.max_concurrent_tools
            ));
        }
        problems
    }
}
/// Agentic loop defaults (spec `agentloop`, FR-013 - FR-015).
///
/// Configured under the `loop` key in `codemason.json`. These are the
/// loop-level fallbacks applied to every `/loop` run unless the setup
/// dialog overrides them; a per-agent `agent.<name>.max_steps` still wins
/// over the loop-level step budget:
///
/// ```json
/// {
///   "loop": {
///     "max_steps": 512,
///     "cost_limit": 200000,
///     "error_retry_allowance": 3,
///     "checkpoints": true
///   }
/// }
/// ```
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct LoopConfig {
    /// Maximum loop iterations before the loop stops with termination
    /// status `budget_exhausted` (FR-013). Default: 512.
    #[serde(default = "default_loop_max_steps")]
    pub max_steps: u32,
    /// Token cost budget: maximum accumulated tokens (input + output)
    /// across a loop run before it stops with termination status
    /// `budget_exhausted` (FR-014). `None` (default) means no token-cost
    /// gate.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub cost_limit: Option<u64>,
    /// Consecutive recoverable-failure tolerance: the loop stops with
    /// termination status `error` once consecutive recoverable failures
    /// exceed this count (FR-012). Default: 3.
    #[serde(default = "default_error_retry_allowance")]
    pub error_retry_allowance: u32,
    /// Whether destructive-action checkpoints are forced before destructive
    /// tool calls even when an allow rule would auto-approve them (FR-015).
    /// Default: `true`.
    #[serde(default = "default_true")]
    pub checkpoints: bool,
    /// Seconds a forced destructive-action checkpoint prompt waits for the
    /// user's reply before the prompt is treated as denial (FR-015: the
    /// intervention defaults to the safe choice). Default: 120.
    #[serde(default = "default_checkpoint_timeout_secs")]
    pub checkpoint_timeout_secs: u32,
    /// Whether a separate model call checks the goal of a loop without a
    /// check command before the loop may complete. Without it the agent's
    /// word is enough. Default: `true`.
    #[serde(default = "default_true")]
    pub judge: bool,
    /// The model of the goal check. `None` (default) means the model that the
    /// loop runs on.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub judge_model: Option<CompactionModelRef>,
    /// How many goal checks may find the goal not met before the loop pauses;
    /// 0 counts as 1. Default: 10.
    #[serde(default = "default_max_goal_checks")]
    pub max_goal_checks: u32,
}

/// Default of [`LoopConfig::max_goal_checks`].
pub const DEFAULT_MAX_GOAL_CHECKS: u32 = 10;

const fn default_max_goal_checks() -> u32 {
    DEFAULT_MAX_GOAL_CHECKS
}

/// Loop checkpoint-prompt default: 120 seconds before a timeout counts as
/// denial (FR-015).
pub const DEFAULT_CHECKPOINT_TIMEOUT_SECS: u32 = 120;

const fn default_checkpoint_timeout_secs() -> u32 {
    DEFAULT_CHECKPOINT_TIMEOUT_SECS
}

/// Loop step-budget default: 512 iterations (FR-013).
pub const DEFAULT_LOOP_MAX_STEPS: u32 = 512;

/// Loop retry-allowance default: 3 consecutive recoverable failures
/// (FR-012).
pub const DEFAULT_ERROR_RETRY_ALLOWANCE: u32 = 3;

const fn default_loop_max_steps() -> u32 {
    DEFAULT_LOOP_MAX_STEPS
}

const fn default_error_retry_allowance() -> u32 {
    DEFAULT_ERROR_RETRY_ALLOWANCE
}

impl Default for LoopConfig {
    fn default() -> Self {
        Self {
            max_steps: DEFAULT_LOOP_MAX_STEPS,
            cost_limit: None,
            error_retry_allowance: DEFAULT_ERROR_RETRY_ALLOWANCE,
            checkpoints: true,
            checkpoint_timeout_secs: DEFAULT_CHECKPOINT_TIMEOUT_SECS,
            judge: true,
            judge_model: None,
            max_goal_checks: DEFAULT_MAX_GOAL_CHECKS,
        }
    }
}

impl LoopConfig {
    /// Returns `true` when every field equals the compiled default, so the
    /// `loop` block can be omitted from the serialised `codemason.json`.
    #[must_use]
    pub fn is_default(&self) -> bool {
        *self == Self::default()
    }

    /// Merge `other` (the higher-precedence overlay) into `self`: fields
    /// the overlay configured away from the compiled default take
    /// precedence, untouched overlay fields keep the base (global) values.
    pub fn merge(&mut self, other: &Self) {
        if other.max_steps != DEFAULT_LOOP_MAX_STEPS {
            self.max_steps = other.max_steps;
        }
        if other.cost_limit.is_some() {
            self.cost_limit = other.cost_limit;
        }
        if other.error_retry_allowance != DEFAULT_ERROR_RETRY_ALLOWANCE {
            self.error_retry_allowance = other.error_retry_allowance;
        }
        if !other.checkpoints {
            self.checkpoints = false;
        }
        if other.checkpoint_timeout_secs != DEFAULT_CHECKPOINT_TIMEOUT_SECS {
            self.checkpoint_timeout_secs = other.checkpoint_timeout_secs;
        }
        if !other.judge {
            self.judge = false;
        }
        if other.judge_model.is_some() {
            self.judge_model.clone_from(&other.judge_model);
        }
        if other.max_goal_checks != DEFAULT_MAX_GOAL_CHECKS {
            self.max_goal_checks = other.max_goal_checks;
        }
    }
}

/// Configuration for LLM streaming behaviour (timeouts, retries).
///
/// The two timeouts serve distinct purposes:
///
/// - `initial_response_timeout_secs` (default 300) bounds how long the
///   HTTP client will wait for the **first byte** from the provider after
///   sending the request.  This covers network RTT plus provider-side
///   cold-start / queue wait and must be generous for cloud-hosted
///   models that may spend tens of seconds preparing the model before
///   the first token streams.
/// - `timeout_secs` (default 120) bounds the gap between **subsequent
///   stream deltas** during an in-flight response.  Once tokens are
///   flowing, an inter-delta gap larger than this is treated as a
///   stream stall and triggers the retry/recovery path.
///
/// `initial_response_timeout_secs` must be greater than or equal to
/// `timeout_secs` to avoid aborting an in-flight stream before it
/// produces any data.
///
/// ```json
/// {
///   "stream": {
///     "initial_response_timeout_secs": 300,
///     "timeout_secs": 120,
///     "max_retries": 4,
///     "retry_backoff_secs": 2
///   }
/// }
/// ```
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct StreamConfig {
    /// Seconds the HTTP client will wait for the provider to return the
    /// **first byte** of a streaming response (default: 300).
    ///
    /// This is forwarded to each provider as `ChatRequest::stream_timeout_secs`
    /// and governs the initial-response / connection-establishment timeout,
    /// not the per-event stall timeout (see [`Self::timeout_secs`]).
    #[serde(default = "default_initial_response_timeout_secs")]
    pub initial_response_timeout_secs: u64,
    /// Seconds of silence between stream deltas before a stream is
    /// considered stalled (default: 120).
    ///
    /// Used by the session processor's per-event stall detection.  The
    /// `agent_perf.stall_timeout_secs` knob is a separate budget and should
    /// be <= this value.
    #[serde(default = "default_stream_timeout_secs")]
    pub timeout_secs: u64,
    /// Maximum number of retry attempts after a stall or connection failure (default: 4).
    #[serde(default = "default_stream_max_retries")]
    pub max_retries: u32,
    /// Backoff multiplier per retry attempt in seconds (default: 2).
    /// Attempt N waits `N * retry_backoff_secs` seconds before retrying.
    #[serde(default = "default_stream_retry_backoff_secs")]
    pub retry_backoff_secs: u64,
}

const fn default_initial_response_timeout_secs() -> u64 {
    300
}

const fn default_stream_timeout_secs() -> u64 {
    120
}

const fn default_stream_max_retries() -> u32 {
    4
}

const fn default_stream_retry_backoff_secs() -> u64 {
    2
}

impl Default for StreamConfig {
    fn default() -> Self {
        Self {
            initial_response_timeout_secs: default_initial_response_timeout_secs(),
            timeout_secs: default_stream_timeout_secs(),
            max_retries: default_stream_max_retries(),
            retry_backoff_secs: default_stream_retry_backoff_secs(),
        }
    }
}

/// Minimum allowed `stream.initial_response_timeout_secs` / `timeout_secs`
/// (ANTIPAT M-11).
const MIN_STREAM_TIMEOUT_SECS: u64 = 5;

/// Maximum allowed `stream.max_retries` (ANTIPAT M-11).
///
/// An unbounded retry count would let a single request spin for an
/// arbitrarily long time.
const MAX_STREAM_RETRIES: u32 = 32;

impl StreamConfig {
    /// Validate the configuration and return a list of any problems.
    ///
    /// Returns an empty `Vec` when all values are within their supported
    /// ranges.  Callers (e.g. the session processor startup path) can
    /// surface the messages and refuse to start the runtime.
    #[must_use]
    pub fn validate(&self) -> Vec<String> {
        let mut problems = Vec::new();
        if self.initial_response_timeout_secs < MIN_STREAM_TIMEOUT_SECS {
            problems.push(format!(
                "stream.initial_response_timeout_secs must be >= {MIN_STREAM_TIMEOUT_SECS} (got {})",
                self.initial_response_timeout_secs
            ));
        }
        if self.timeout_secs < MIN_STREAM_TIMEOUT_SECS {
            problems.push(format!(
                "stream.timeout_secs must be >= {MIN_STREAM_TIMEOUT_SECS} (got {})",
                self.timeout_secs
            ));
        }
        if self.initial_response_timeout_secs < self.timeout_secs {
            problems.push(format!(
                "stream.initial_response_timeout_secs ({}) must be >= stream.timeout_secs ({})",
                self.initial_response_timeout_secs, self.timeout_secs
            ));
        }
        if self.max_retries > MAX_STREAM_RETRIES {
            problems.push(format!(
                "stream.max_retries must be <= {MAX_STREAM_RETRIES} (got {})",
                self.max_retries
            ));
        }
        problems
    }
}

/// Default cap on the Agents window's completed-history section
/// (spec `agentssetup` FR-036, NFR-004).
pub const DEFAULT_AGENTS_COMPLETED_HISTORY: usize = 20;

/// Lowest accepted `agents.completed_history` value.
///
/// One row is the smallest meaningful history: `0` would silently switch the
/// section off while still claiming to be configured, so an explicit `0` is
/// clamped up rather than honoured.
const MIN_AGENTS_COMPLETED_HISTORY: usize = 1;

/// Highest accepted `agents.completed_history` value.
///
/// The cap exists to keep the panel's memory cost constant (NFR-004), so it is
/// bounded rather than trusted: a four-figure history would defeat the purpose
/// of the knob while still being technically "bounded".
const MAX_AGENTS_COMPLETED_HISTORY: usize = 200;

/// Default cap on concurrently launching sub-agent tasks (spec `agentssetup`
/// D3, FR-021).
///
/// Replaces the single `/spawn`-only launch slot: every TUI launch path shares
/// one bounded launch set, so a second launch is queued behind the busy ones
/// rather than refused, and no path needs its own state machine.
pub const DEFAULT_AGENTS_MAX_LAUNCHING: usize = 4;

/// Lowest accepted `agents.max_launching` value.
///
/// One in-flight launch is the smallest meaningful set: `0` would make every
/// TUI launch impossible while still claiming to be configured, so an explicit
/// `0` is clamped up rather than honoured.
const MIN_AGENTS_MAX_LAUNCHING: usize = 1;

/// Highest accepted `agents.max_launching` value.
///
/// Each in-flight launch holds a registration future, so the set is bounded
/// rather than trusted.
const MAX_AGENTS_MAX_LAUNCHING: usize = 64;

/// Sub-agent panel configuration (spec `agentssetup` FR-021, FR-036, NFR-004).
///
/// Corresponds to the `agents` key in `codemason.json`:
///
/// ```json
/// { "agents": { "completed_history": 20, "max_launching": 4 } }
/// ```
///
/// The completed-history section of the Agents window retains the most
/// recently finished sub-agent tasks so a finished task's final status,
/// duration and report path stay inspectable after its live row is removed
/// (FR-021). The retained count is capped so the panel's memory cost does not
/// grow with the number of tasks ever spawned (NFR-004).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub struct AgentsConfig {
    /// Maximum number of completed tasks the Agents window's history section
    /// retains, newest first (default: 20).
    ///
    /// Values below 1 or above 200 are clamped into that range by
    /// [`Config::effective_agents_completed_history`]; a value that is legal
    /// but small simply evicts the oldest entry sooner (FR-036).
    #[serde(default = "default_agents_completed_history")]
    pub completed_history: usize,
    /// Maximum number of sub-agent launches allowed in flight at once
    /// (default: 4).
    ///
    /// This is the one launch slot every TUI launch path shares (D3): the
    /// `/spawn` command, the Agents window and any future launcher queue behind
    /// the busy ones instead of each hand-rolling its own "already launching"
    /// guard. Values below 1 or above 64 are clamped into that range by
    /// [`Config::effective_agents_max_launching`].
    #[serde(default = "default_agents_max_launching")]
    pub max_launching: usize,
}

/// Default for [`AgentsConfig::completed_history`].
const fn default_agents_completed_history() -> usize {
    DEFAULT_AGENTS_COMPLETED_HISTORY
}

/// Default for [`AgentsConfig::max_launching`].
const fn default_agents_max_launching() -> usize {
    DEFAULT_AGENTS_MAX_LAUNCHING
}

impl Default for AgentsConfig {
    fn default() -> Self {
        Self {
            completed_history: DEFAULT_AGENTS_COMPLETED_HISTORY,
            max_launching: DEFAULT_AGENTS_MAX_LAUNCHING,
        }
    }
}

impl AgentsConfig {
    /// `true` when the section is at its default state.
    ///
    /// Used by the `Config` serialisation to omit the `agents` key while no
    /// value has been chosen, so a config that has never set it round-trips
    /// byte-identically.
    #[must_use]
    pub fn is_default(&self) -> bool {
        self.completed_history == DEFAULT_AGENTS_COMPLETED_HISTORY
            && self.max_launching == DEFAULT_AGENTS_MAX_LAUNCHING
    }
}

/// Persistent configuration for the code-index subsystem.
///
/// Runtime-derived fields like `project_root` and `index_dir` are
/// resolved at startup, not stored in the config file.
///
/// All fields are public so callers which have a [`CodeIndexConfig`] in hand
/// can mark a field as explicitly user-set before persisting the config.
#[derive(Debug, Clone, Default)]
pub struct CodeIndexSpecified {
    /// `true` when `enabled` was explicitly set in the source JSON or via a setter.
    pub enabled: bool,
    /// `true` when `max_file_size` was explicitly set in the source JSON or via a setter.
    pub max_file_size: bool,
    /// `true` when `extra_exclude_dirs` was explicitly set in the source JSON or via a setter.
    pub extra_exclude_dirs: bool,
    /// `true` when `extra_exclude_patterns` was explicitly set in the source JSON or via a setter.
    pub extra_exclude_patterns: bool,
}

/// Persistent configuration for the code-index subsystem.
///
/// The `enabled` field is serialised only when the user has *explicitly* set it
/// (tracked by [`CodeIndexSpecified::enabled`]). This lets the default config
/// omit the key so code-level default changes propagate, while ensuring that an
/// explicit user toggle (e.g. `/codeindex on`/`/codeindex off`) is written to disk
/// and survives a restart - even when a global config disagrees.
#[derive(Debug, Clone)]
pub struct CodeIndexConfig {
    /// Whether code indexing is enabled.
    ///
    /// Defaults to `true`. When serialised, this field is only written if the
    /// user explicitly set it (via [`CodeIndexConfig::set_enabled`] or by
    /// having it present in the loaded JSON).
    pub enabled: bool,
    /// Maximum file size in bytes to index (default: 1 MB).
    pub max_file_size: u64,
    /// Additional directory names to exclude from scanning.
    pub extra_exclude_dirs: Vec<String>,
    /// Additional glob patterns to exclude from scanning.
    pub extra_exclude_patterns: Vec<String>,
    /// Tracks which fields were explicitly present in the source JSON or set
    /// via a setter, so merge/serialise operations can distinguish "user set
    /// this" from "this is just the default".
    pub specified: CodeIndexSpecified,
}

impl CodeIndexConfig {
    /// Explicitly set `enabled` and mark it as user-specified.
    ///
    /// Use this (rather than direct field assignment) when persisting a user
    /// toggle such as `/codeindex on` / `/codeindex off`, so the value is written
    /// to the config file and overrides any global-config default on reload.
    pub fn set_enabled(&mut self, enabled: bool) {
        self.enabled = enabled;
        self.specified.enabled = true;
    }
}

const fn default_max_file_size() -> u64 {
    1_048_576 // 1 MB
}

impl Default for CodeIndexConfig {
    fn default() -> Self {
        Self {
            enabled: default_true(),
            max_file_size: default_max_file_size(),
            extra_exclude_dirs: Vec::new(),
            extra_exclude_patterns: Vec::new(),
            specified: CodeIndexSpecified::default(),
        }
    }
}

impl<'de> Deserialize<'de> for CodeIndexConfig {
    fn deserialize<D>(deserializer: D) -> Result<Self, D::Error>
    where
        D: Deserializer<'de>,
    {
        #[derive(Deserialize)]
        struct RawCodeIndexConfig {
            #[serde(default)]
            enabled: Option<bool>,
            #[serde(default)]
            max_file_size: Option<u64>,
            #[serde(default)]
            extra_exclude_dirs: Option<Vec<String>>,
            #[serde(default)]
            extra_exclude_patterns: Option<Vec<String>>,
        }

        let raw = RawCodeIndexConfig::deserialize(deserializer)?;
        let mut config = Self::default();

        if let Some(enabled) = raw.enabled {
            config.enabled = enabled;
            config.specified.enabled = true;
        }
        if let Some(max_file_size) = raw.max_file_size {
            config.max_file_size = max_file_size;
            config.specified.max_file_size = true;
        }
        if let Some(extra_exclude_dirs) = raw.extra_exclude_dirs {
            config.extra_exclude_dirs = extra_exclude_dirs;
            config.specified.extra_exclude_dirs = true;
        }
        if let Some(extra_exclude_patterns) = raw.extra_exclude_patterns {
            config.extra_exclude_patterns = extra_exclude_patterns;
            config.specified.extra_exclude_patterns = true;
        }

        Ok(config)
    }
}

impl Serialize for CodeIndexConfig {
    fn serialize<S>(&self, serializer: S) -> Result<S::Ok, S::Error>
    where
        S: Serializer,
    {
        use serde::ser::SerializeStruct;
        // Count fields actually written: `enabled` only when explicitly set.
        let mut count = 3; // max_file_size, extra_exclude_dirs, extra_exclude_patterns
        if self.specified.enabled {
            count += 1;
        }
        let mut s = serializer.serialize_struct("CodeIndexConfig", count)?;
        if self.specified.enabled {
            s.serialize_field("enabled", &self.enabled)?;
        }
        s.serialize_field("max_file_size", &self.max_file_size)?;
        s.serialize_field("extra_exclude_dirs", &self.extra_exclude_dirs)?;
        s.serialize_field("extra_exclude_patterns", &self.extra_exclude_patterns)?;
        s.end()
    }
}

/// The `cost` settings in `providers`, by provider and model.
fn model_costs(
    providers: &HashMap<String, ProviderConfig>,
) -> HashMap<String, HashMap<String, Cost>> {
    providers
        .iter()
        .map(|(provider_id, provider)| {
            let costs = provider.models.iter().filter_map(|(model_id, model)| {
                let cost = model.cost.clone()?;
                Some((model_id.clone(), cost))
            });
            (provider_id.clone(), costs.collect())
        })
        .collect()
}

fn default_agent_name() -> String {
    "general".to_string()
}

/// Configuration for a single LLM provider.
///
/// `Debug` is hand-written (not derived) so the `api.headers` map, which can
/// hold `Authorization` / `PRIVATE-TOKEN` values, is redacted before it is
/// printed by any `{:?}`/`tracing::debug!(?cfg)`.
#[derive(Clone, Serialize, Deserialize, Default)]
pub struct ProviderConfig {
    /// Environment variable names required by this provider (e.g. API keys).
    #[serde(default)]
    pub env: Vec<String>,
    /// Optional API endpoint and header overrides.
    pub api: Option<ApiConfig>,
    /// Default thinking/reasoning configuration for models under this provider.
    /// Used when a per-model `thinking` override is not present.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub thinking: Option<codemason_types::ThinkingConfig>,
    /// Model definitions available through this provider.
    #[serde(default)]
    pub models: HashMap<String, ModelConfig>,
    /// Arbitrary provider-specific options.
    // TODO: Replace `Value` with typed provider option structs per-provider.
    #[serde(default)]
    pub options: HashMap<String, Value>,
}

/// API endpoint configuration for a provider.
///
/// `Debug` is hand-written (not derived) so `Authorization` / `PRIVATE-TOKEN`
/// header values are redacted before they are printed.
#[derive(Clone, Serialize, Deserialize, Default)]
pub struct ApiConfig {
    /// Base URL for API requests (overrides the provider default).
    pub base_url: Option<String>,
    /// Extra HTTP headers sent with every request.
    #[serde(default)]
    pub headers: HashMap<String, String>,
}

redacted_debug_impl!(ApiConfig, ProviderConfig);

/// Metadata and pricing for a single model within a provider.
#[derive(Debug, Clone, Serialize, Deserialize, Default)]
pub struct ModelConfig {
    /// Human-readable display name for the model.
    pub name: Option<String>,
    /// Token pricing information.
    pub cost: Option<Cost>,
    /// Feature capabilities of this model.
    pub capabilities: Option<Capabilities>,
    /// Default thinking/reasoning configuration for this model.
    /// When set, this overrides any provider-level default and acts as
    /// the fallback if no user-level choice is made.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub thinking: Option<codemason_types::ThinkingConfig>,
}

/// Per-token cost for a model (USD per million tokens).
#[derive(Debug, Clone, Serialize, Deserialize, Default)]
pub struct Cost {
    /// Cost per million input tokens.
    pub input: f64,
    /// Cost per million output tokens.
    pub output: f64,
}

/// Feature flags describing what a model supports.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct Capabilities {
    /// Whether the model supports chain-of-thought reasoning.
    #[serde(default)]
    pub reasoning: bool,
    /// Whether the model supports streaming responses.
    #[serde(default = "default_true")]
    pub streaming: bool,
    /// Whether the model can process image inputs.
    #[serde(default)]
    pub vision: bool,
    /// Whether the model supports tool/function calling.
    #[serde(default = "default_true")]
    pub tool_use: bool,
    /// Which thinking/reasoning levels this model supports.
    /// Empty vec means no thinking support. Populated from built-in model
    /// definitions and may be extended by provider discovery APIs.
    #[serde(default)]
    pub thinking_levels: Vec<codemason_types::ThinkingLevel>,
}

/// Serde/section default of `true`, shared by every boolean field whose default
/// is on (ANTIPAT M-8: one helper instead of a per-field copy). `pub(crate)` so
/// the `plugins` and `trigger` sub-configs reuse it rather than declaring their
/// own.
pub(crate) const fn default_true() -> bool {
    true
}

/// Serde/section default for the shared store-fetch wall-clock budget, in
/// milliseconds. `pub(crate)` so the `connectors` and `plugins` store configs
/// reuse one value rather than each declaring a copy (ANTIPAT M-8).
pub(crate) const fn default_store_timeout_ms() -> u64 {
    10_000
}

/// Serde/section default for the maximum accepted store-index size in bytes.
/// Shared by the `connectors` and `plugins` store configs (ANTIPAT M-8).
pub(crate) const fn default_max_index_bytes() -> u64 {
    2 * 1024 * 1024
}

/// Serde/section default for the store-index cache TTL, in seconds. Shared by
/// the `connectors` and `plugins` store configs (ANTIPAT M-8).
pub(crate) const fn default_cache_ttl_secs() -> u64 {
    3_600
}

impl Default for Capabilities {
    fn default() -> Self {
        Self {
            reasoning: false,
            streaming: true,
            vision: false,
            tool_use: true,
            thinking_levels: Vec::new(),
        }
    }
}

/// Per-agent configuration overrides applied on top of built-in defaults.
#[derive(Debug, Clone, Serialize, Deserialize, Default)]
pub struct AgentConfig {
    /// Display name override.
    pub name: Option<String>,
    /// Model identifier in `"provider:model"` format.
    pub model: Option<String>,
    /// Agent variant selector.
    pub variant: Option<String>,
    /// System prompt override.
    pub prompt: Option<String>,
    /// Sampling temperature override.
    pub temperature: Option<f32>,
    /// Top-p (nucleus) sampling override.
    pub top_p: Option<f32>,
    /// Agent mode override (`"primary"`, `"subagent"`, or `"all"`).
    pub mode: Option<String>,
    /// Whether to hide this agent from user-facing listings.
    #[serde(default)]
    pub hidden: bool,
    /// Permission rules specific to this agent. They replace the agent's
    /// ruleset, which shapes the prompt's capability hints (whether it is told
    /// it may write files or run commands). Their `deny` rules are also
    /// enforced: a matching tool call is refused before any prompt,
    /// auto-approve or YOLO path. `allow` and `ask` rules never widen the
    /// session permission checker (CO-19).
    #[serde(default)]
    pub permission: Vec<crate::permission::PermissionRule>,
    /// Maximum agentic loop iterations.
    ///
    /// Per-agent override of the loop step budget; when unset the
    /// loop-level default applies ([`LoopConfig::max_steps`], default 512).
    pub max_steps: Option<u32>,
    /// Skill names to preload into this agent's prompt context.
    #[serde(default)]
    pub skills: Vec<String>,
    /// Arbitrary agent-specific options.
    // TODO: Replace `Value` with typed agent option structs.
    #[serde(default)]
    pub options: HashMap<String, Value>,
}

/// User-defined additions to the bash command allowlist and denylist.
///
/// Entries in `allowlist` are command prefixes that bypass the built-in
/// banned-command check (e.g. `"curl"` to allow curl).  Entries in
/// `denylist` are substring patterns that always reject a command (e.g.
/// `"git push --force"`).  Both global and project configs are merged -
/// the union of all entries is used.
#[derive(Debug, Clone, Serialize, Deserialize, Default)]
pub struct BashConfig {
    /// Command prefixes exempted from the banned-command check.
    #[serde(default)]
    pub allowlist: Vec<String>,
    /// Patterns that unconditionally reject a command.
    #[serde(default)]
    pub denylist: Vec<String>,
}

/// Configuration for directory/file path allow and deny lists.
///
/// Entries in `allowlist` are glob patterns (e.g. `"src/**"`, `"*.rs"`) that
/// automatically grant permission for read/edit operations without prompting.
/// Entries in `denylist` are glob patterns that unconditionally reject access
/// (e.g. `"secrets/**"`, `"/etc/**"`). The lists are unioned across trusted
/// config sources (user-global, `--config`, environment overrides); a
/// project-local `.codemason/codemason.json` overlay's `dirs` lists are dropped by
/// [`Config::merge_project`](crate::Config::merge_project) rather than merged.
///
/// The `allowed_roots` field specifies additional directory paths that are
/// treated as valid roots for path escape checking, allowing sub-agents and
/// tools to access files in multiple project directories.
#[derive(Debug, Clone, Serialize, Deserialize, Default)]
pub struct DirsConfig {
    /// Glob patterns for paths that are automatically allowed (no prompt).
    #[serde(default)]
    pub allowlist: Vec<String>,
    /// Glob patterns for paths that are unconditionally rejected.
    #[serde(default)]
    pub denylist: Vec<String>,
    /// Additional directory paths that are treated as valid roots for path
    /// escape checking. By default, only the session's working directory is
    /// allowed. Add paths here to permit access to multiple project roots
    /// (e.g., sibling directories). Paths are canonicalized at load time.
    #[serde(default, rename = "allowed_roots")]
    pub allowed_roots: Vec<String>,
}

/// A user-defined slash-command shortcut.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct CommandDef {
    /// Shell command to execute.
    pub command: String,
    /// Human-readable description shown in help output.
    pub description: String,
}

/// Configuration for an MCP (Model Context Protocol) server.
///
/// `Debug` is hand-written (not derived) so the `env` and `headers` maps,
/// which routinely hold API tokens and `Authorization`/`PRIVATE-TOKEN` values
/// for HTTP/SSE transports, are redacted before they are printed.
#[derive(Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct McpServerConfig {
    /// Transport mechanism used to communicate with the server.
    ///
    /// A server entry that omits `type` is a stdio server: that is the MCP
    /// convention every other client follows, so a missing key must load
    /// rather than fail.
    #[serde(rename = "type", default)]
    pub type_: McpTransport,
    /// Executable path or name (for stdio transport).
    pub command: Option<String>,
    /// Command-line arguments passed to the server process.
    #[serde(default)]
    pub args: Vec<String>,
    /// Environment variables injected into the server process.
    #[serde(default)]
    pub env: HashMap<String, String>,
    /// URL endpoint (for SSE or HTTP transports).
    pub url: Option<String>,
    /// Optional HTTP headers sent with every request for HTTP/SSE transports.
    #[serde(default)]
    pub headers: HashMap<String, String>,
    /// If `true`, this server is configured but will not be started.
    #[serde(default)]
    pub disabled: bool,
    /// How push notifications from this server should be handled (FR-003).
    ///
    /// When set to `inject_summary` or `inject_and_run`, the MCP notification
    /// adapter normalizes pushed notification frames into trigger envelopes
    /// and routes them through the trigger runtime. Default: `none`.
    #[serde(default)]
    pub notification: crate::trigger::McpNotificationMode,
}

impl McpServerConfig {
    /// Whether `other` defines the same server, switched on or not.
    #[must_use]
    pub fn same_server(&self, other: &Self) -> bool {
        let other = Self {
            disabled: self.disabled,
            ..other.clone()
        };
        *self == other
    }
}

redacted_debug_impl!(McpServerConfig);

// The `openai` section carries a bearer token; its `Debug` renders through the
// redacting impl from this module (the struct lives in `crate::openai`).
redacted_debug_impl!(OpenAiConfig);

impl Default for McpServerConfig {
    fn default() -> Self {
        Self {
            type_: McpTransport::Stdio,
            command: None,
            args: Vec::new(),
            env: HashMap::new(),
            url: None,
            headers: HashMap::new(),
            disabled: false,
            notification: crate::trigger::McpNotificationMode::None,
        }
    }
}

/// User-defined price override for a single model (FR-011).
///
/// Prices are in USD per 1,000,000 tokens. An entry takes precedence over every
/// price list, and one with a `provider` over one without.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
pub struct PriceEntry {
    /// Provider id the entry applies to (e.g. `"openai"`); unset means all.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub provider: Option<String>,
    /// Model identifier as returned by the provider (e.g. `"gpt-4o"`).
    pub model: String,
    /// Price per 1M input/prompt tokens in USD.
    pub input_per_1m: f64,
    /// Price per 1M output/completion tokens in USD.
    pub output_per_1m: f64,
    /// Price per 1M input tokens read from the cache; unset means the input price.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub cache_read_per_1m: Option<f64>,
    /// Price per 1M input tokens written to the cache; unset means the input price.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub cache_write_per_1m: Option<f64>,
}

/// Transport protocol for MCP server communication.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq, Default)]
#[serde(rename_all = "lowercase")]
pub enum McpTransport {
    /// Communicate over the server process's stdin/stdout.
    ///
    /// The default: an MCP server entry that declares no `type` is a stdio
    /// server.
    #[default]
    Stdio,
    /// Communicate via Server-Sent Events over HTTP.
    Sse,
    /// Communicate via plain HTTP request/response.
    Http,
}

impl std::fmt::Display for McpTransport {
    /// Render the wire-protocol label surfaces print (`stdio`, `sse`, `http`),
    /// matching serde's lowercase names so config and display cannot drift.
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::Stdio => f.write_str("stdio"),
            Self::Sse => f.write_str("sse"),
            Self::Http => f.write_str("http"),
        }
    }
}

/// Default per-turn wall-clock budget for an ACP agent, in seconds.
///
/// Bounds a single relayed turn so a subprocess that goes silent without
/// exiting cannot block the session indefinitely (FR-036).
#[must_use]
pub const fn default_acp_turn_timeout_secs() -> u64 {
    300
}

/// Configuration for the ACP (Agent Client Protocol) client (spec `openhands`
/// FR-015, FR-022, FR-036).
///
/// codemason drives each registered ACP agent - Claude Code, Codex, Gemini CLI, or
/// a custom ACP server - as a subprocess that speaks JSON-RPC over its standard
/// input and output (FR-015). While an ACP agent is the active agent kind, its
/// streamed updates render in the TUI and turns are not routed to a local
/// codemason LLM provider (FR-022). An optional `default_agent` names the entry used
/// when none is selected explicitly.
///
/// ```jsonc
/// {
///   "acp": {
///     "default_agent": "claude",
///     "agents": {
///       "claude": { "id": "claude", "command": "claude-code-acp", "args": [] }
///     }
///   }
/// }
/// ```
#[derive(Debug, Clone, Default, Serialize, Deserialize)]
pub struct AcpConfig {
    /// Id of the ACP agent used when no agent has been selected explicitly.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub default_agent: Option<String>,
    /// Registered ACP agents keyed by a stable id.
    #[serde(default)]
    pub agents: HashMap<String, AcpAgentConfig>,
    /// Whether the ACP **server** endpoint is enabled (spec `openhands`
    /// FR-022, FR-028).
    ///
    /// The endpoint serves ACP-capable editors (Zed, VS Code, JetBrains) over
    /// JSON-RPC on codemason's own stdio. It is **off by default**: an editor can
    /// only attach once the user opts in, because the server drives a full
    /// local codemason turn and must never be an implicit attack surface on a
    /// plain terminal launch. Enable it with `acp.server_enabled: true`.
    #[serde(default)]
    pub server_enabled: bool,
    /// The agent the ACP server drives (spec `openhands` FR-022, FR-028).
    ///
    /// Defaults to [`AcpConfig::default_agent`] and, when that is unset too,
    /// to [`Config::default_agent`](crate::Config::default_agent).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub server_agent: Option<String>,
}

impl AcpConfig {
    /// Whether the ACP subsystem has any registered agents.
    #[must_use]
    pub fn is_empty(&self) -> bool {
        self.agents.is_empty()
    }
}

/// A single external ACP agent that codemason can drive over stdio (FR-015).
///
/// The `command` is spawned as a subprocess; the turn is relayed over JSON-RPC
/// on that child's stdin/stdout. `enabled: false` retires an entry without
/// deleting it, mirroring the MCP server and plugin conventions.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct AcpAgentConfig {
    /// Stable identifier used to select this agent.
    pub id: String,
    /// Human-readable display name. Defaults to [`AcpAgentConfig::id`] when
    /// omitted.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub name: Option<String>,
    /// Whether this agent is offered by the `/agent` picker and the ACP surface.
    #[serde(default = "default_true")]
    pub enabled: bool,
    /// Executable path or name of the ACP agent to spawn.
    pub command: String,
    /// Command-line arguments passed to the ACP agent process.
    #[serde(default)]
    pub args: Vec<String>,
    /// Environment variables injected into the ACP agent process.
    #[serde(default)]
    pub env: HashMap<String, String>,
    /// Working directory for the subprocess. Defaults to the session working
    /// directory when omitted.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub cwd: Option<String>,
    /// Per-turn wall-clock budget in seconds, bounding a silent subprocess
    /// (FR-036). Defaults to [`default_acp_turn_timeout_secs`].
    #[serde(default = "default_acp_turn_timeout_secs")]
    pub turn_timeout_secs: u64,
    /// Optional system/instruction context sent to the agent when a session is
    /// created.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub system_prompt: Option<String>,
}

impl Default for AcpAgentConfig {
    fn default() -> Self {
        Self {
            id: String::new(),
            name: None,
            enabled: true,
            command: String::new(),
            args: Vec::new(),
            env: HashMap::new(),
            cwd: None,
            turn_timeout_secs: default_acp_turn_timeout_secs(),
            system_prompt: None,
        }
    }
}

impl AcpAgentConfig {
    /// The name to display for this agent: the explicit `name`, or the id when
    /// none was given.
    #[must_use]
    pub fn display_name(&self) -> &str {
        self.name.as_deref().unwrap_or(&self.id)
    }
}

/// Kind of execution backend a tool invocation is dispatched to (spec
/// `openhands` FR-001, FR-004).
///
/// T-001 defines the whole set so the config key, the backend registry
/// (T-004), and the TUI switcher (T-005) share one vocabulary from the start.
/// Only [`ExecutionBackendKind::Local`] has an executable adapter in T-001;
/// `Docker`/`Podman`/`Remote` parse successfully and resolve to a clear
/// "not yet implemented" error until T-002/T-003 land.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum ExecutionBackendKind {
    /// Execute tools directly on the host (the default, FR-019).
    #[default]
    Local,
    /// Execute tools inside a Docker container (T-002).
    Docker,
    /// Execute tools inside a Podman container (T-002).
    Podman,
    /// Drive a remote codemason server over its REST+SSE API (T-003).
    Remote,
    /// Run tools in a pod on a Kubernetes cluster (spec `k8sspec`).
    Kubernetes,
}

impl ExecutionBackendKind {
    /// The config/log label for this kind (`local`, `docker`, `podman`,
    /// `remote`, `kubernetes`), matching serde's lowercase names so config,
    /// logs, and the TUI cannot drift.
    #[must_use]
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::Local => "local",
            Self::Docker => "docker",
            Self::Podman => "podman",
            Self::Remote => "remote",
            Self::Kubernetes => "kubernetes",
        }
    }

    /// Parse a backend-kind label (case-insensitive, trimmed).
    ///
    /// Unknown labels resolve to `None` so the caller decides the fallback
    /// policy explicitly; [`Config::effective_execution_backend`] then keeps
    /// the safe default rather than mis-resolving a typo onto a more capable
    /// backend.
    #[must_use]
    pub fn from_label(label: &str) -> Option<Self> {
        match label.trim().to_ascii_lowercase().as_str() {
            "local" => Some(Self::Local),
            "docker" => Some(Self::Docker),
            "podman" => Some(Self::Podman),
            "remote" => Some(Self::Remote),
            "kubernetes" => Some(Self::Kubernetes),
            _ => None,
        }
    }

    /// Whether this kind executes on the host. Keeps the "no fallback to host
    /// execution" rule (FR-031) explicit at call sites.
    #[must_use]
    pub const fn is_local(self) -> bool {
        matches!(self, Self::Local)
    }
}

impl std::fmt::Display for ExecutionBackendKind {
    /// Render the config/wire label, as [`ExecutionBackendKind::as_str`] does.
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(self.as_str())
    }
}

/// Marks a backend that a job stored with the session of its run.
///
/// The value in `sessions.execution_backend` is otherwise the setting of the
/// session's project, a kind or the id of a `backends` entry. That one may be
/// switched, and a kind follows the general setting within its kind; the sandbox
/// of a job ([`job_sandbox`]) does neither.
pub const JOB_BACKEND_PREFIX: &str = "job:";

/// The `backend` of the job (a kind or the id of a `backends` entry) in a
/// session's stored backend, or `None` when that is not from a job.
#[must_use]
pub fn job_backend(stored: &str) -> Option<&str> {
    stored.strip_prefix(JOB_BACKEND_PREFIX)
}

/// The [`job_backend`] in a session's stored backend when the job was sandboxed,
/// so `None` for `local`. An id counts whatever its entry is now: a job on an
/// entry of kind `local` stores `local` and not the id.
#[must_use]
pub fn job_sandbox(stored: &str) -> Option<&str> {
    let is_local =
        |label| ExecutionBackendKind::from_label(label).is_some_and(ExecutionBackendKind::is_local);
    job_backend(stored).filter(|label| !is_local(label))
}

/// A configured execution backend entry in the backend registry (FR-004).
///
/// T-001 persists the descriptor - id, display name, kind, and the
/// kind-specific connection fields - so the registry (T-004), the TUI switcher
/// (T-005), and the container/remote adapters (T-002/T-003) all read one shape.
/// `kind` is a plain string so an unknown value from a newer config is
/// preserved rather than failing the whole config parse; resolution goes
/// through [`ExecutionBackendKind::from_label`].
#[derive(Clone, Default, Serialize, Deserialize)]
pub struct BackendConfig {
    /// Stable identifier used to select this backend.
    pub id: String,
    /// Human-readable display name. Defaults to [`BackendConfig::id`] when
    /// omitted.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub name: Option<String>,
    /// Kind label (`local`, `docker`, `podman`, `remote`, `kubernetes`).
    #[serde(default)]
    pub kind: String,
    /// Container image reference (`docker`/`podman` kinds; T-002).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub image: Option<String>,
    /// Host path mounted as the container workspace (`docker`/`podman` kinds;
    /// T-002).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub workspace: Option<String>,
    /// Base URL of the remote server (`remote` kind; T-003).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub url: Option<String>,
    /// API key for the remote server (`remote` kind; T-003). Masked in
    /// diagnostics by the redacting [`Config`] `Debug` impl.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub api_key: Option<String>,
    /// Names of encrypted-store credentials to inject at spawn time
    /// (`docker`/`podman`/`remote` kinds; spec `openhands` T-006, FR-010).
    ///
    /// A name is not a secret: the value is resolved from the encrypted
    /// credential store when the sandbox is provisioned and injected as a
    /// container environment variable, never written into the descriptor
    /// (FR-010, FR-035).
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub credentials: Vec<String>,
    /// Cluster settings (`kubernetes` kind).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub kubernetes: Option<KubernetesBackendConfig>,
}

redacted_debug_impl!(BackendConfig);

impl BackendConfig {
    /// The name to display for this backend: the explicit `name`, or the id
    /// when none was given.
    #[must_use]
    pub fn display_name(&self) -> &str {
        self.name.as_deref().unwrap_or(&self.id)
    }

    /// The parsed backend kind, or `None` when `kind` is missing/unknown.
    #[must_use]
    pub fn kind_parsed(&self) -> Option<ExecutionBackendKind> {
        ExecutionBackendKind::from_label(&self.kind)
    }

    /// The limits of whichever hosted block is set.
    #[must_use]
    pub fn sandbox_limits(&self) -> Option<&SandboxLimits> {
        self.kubernetes.as_ref().map(|block| &block.limits)
    }
}

/// The value of the `execution_backend` config key.
///
/// Two spellings are accepted so the terse form stays convenient while the
/// registry form (FR-004) can carry the connection descriptor:
///
/// ```jsonc
/// { "execution_backend": "podman" }
/// // or
/// { "execution_backend": { "id": "box", "kind": "docker", "image": "...", "workspace": "." } }
/// ```
///
/// A string that is no kind label, or an object with an `id` but no `kind`,
/// selects the backend declared with that id in `backends`;
/// [`Config::effective_backend_config`] resolves it.
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(untagged)]
// One value per config and matched by value everywhere; boxing the descriptor
// would cost every construction site more than the bytes it saves.
#[allow(clippy::large_enum_variant)]
pub enum ExecutionBackend {
    /// A bare backend-kind label (`local`, `docker`, `podman`, `remote`,
    /// `kubernetes`).
    Kind(String),
    /// An inline backend descriptor.
    Config(BackendConfig),
}

impl ExecutionBackend {
    /// The parsed backend kind, or `None` when the value is a label/kind that
    /// is absent, unknown, or (for a descriptor) not yet resolvable.
    #[must_use]
    pub fn kind(&self) -> Option<ExecutionBackendKind> {
        match self {
            Self::Kind(label) => ExecutionBackendKind::from_label(label),
            Self::Config(cfg) => cfg.kind_parsed(),
        }
    }

    /// The backend id when the value is an inline descriptor, or `None` for a
    /// bare label.
    #[must_use]
    pub fn id(&self) -> Option<&str> {
        match self {
            Self::Kind(_) => None,
            Self::Config(cfg) => Some(cfg.id.as_str()),
        }
    }

    /// The configured kind label as written, whether bare or from a
    /// descriptor. Used for diagnostics without forcing a parse.
    #[must_use]
    pub fn label(&self) -> &str {
        match self {
            Self::Kind(label) => label,
            Self::Config(cfg) => cfg.kind.as_str(),
        }
    }
}

impl From<ExecutionBackendKind> for ExecutionBackend {
    /// Wrap a kind so writers (config save, `/backend`) emit the canonical
    /// lowercase label.
    fn from(kind: ExecutionBackendKind) -> Self {
        Self::Kind(kind.as_str().to_string())
    }
}

#[derive(Debug, Clone, Serialize, Deserialize)]
/// Flags for experimental features that are not yet stable.
pub struct ExperimentalFlags {
    /// Allow multiple tool calls from a single model turn to execute in parallel.
    ///
    /// Disabled by default so tool calls execute sequentially and each follow-up
    /// prompt is based on the completed result of the previous call.
    #[serde(default)]
    pub parallel_tool_calls: bool,
    /// Maximum number of concurrent background sub-agent tasks (F14).
    #[serde(default = "default_max_background_agents")]
    pub max_background_agents: usize,
    /// Timeout in seconds for background sub-agent tasks (F14).
    #[serde(default = "default_background_agent_timeout")]
    pub background_agent_timeout: u64,
}

impl Default for ExperimentalFlags {
    fn default() -> Self {
        Self {
            parallel_tool_calls: false,
            max_background_agents: default_max_background_agents(),
            background_agent_timeout: default_background_agent_timeout(),
        }
    }
}

const fn default_max_background_agents() -> usize {
    8
}

const fn default_background_agent_timeout() -> u64 {
    3600
}

/// Read an environment variable, treating a present-but-blank value as unset
/// (ANTIPAT L-9).
///
/// This is the single env-read helper for the crate, shared by the
/// `CODEMASON_CONFIG` / `CODEMASON_CONFIG_CONTENT` reads here and
/// [`crate::github::env_token`], so a present-but-blank value is handled the
/// same everywhere. `None` means "unset or blank".
pub(crate) fn read_env(name: &str) -> Option<String> {
    let value = std::env::var(name).ok()?;
    if value.trim().is_empty() {
        None
    } else {
        Some(value)
    }
}

impl Config {
    /// Load configuration with precedence:
    /// compiled defaults -> global -> project -> env var -> inline content
    ///
    /// Provider configurations are merged deeply: each provider block is merged
    /// per-provider, and model-level entries inside `provider.<id>.models` are
    /// merged per-model-id so that lower-precedence settings (e.g. a global
    /// `provider.openrouter.models.anthropic/claude-sonnet-4.name`) are preserved
    /// when a project config only overrides a single field (e.g. `thinking`).
    /// Model-level thinking overrides the provider-level default.
    ///
    /// # Errors
    ///
    /// Returns an error if a config file cannot be read or contains invalid JSON.
    ///
    /// # Examples
    ///
    /// ```no_run
    /// use codemason_config::Config;
    ///
    /// let config = Config::load().expect("failed to load config");
    /// println!("default agent: {}", config.default_agent);
    /// ```
    pub fn load() -> anyhow::Result<Self> {
        // M-025: cache the resolved config keyed by the mtimes and sizes of
        // the on-disk config files (and the project cwd, since the project
        // config path is relative) so hot uncached callers (per-turn prompt
        // build, gitlab tool auth, slash-menu) do not re-read/re-parse on every
        // call. The cache is bypassed when either env-var override is present.
        // L-9: use the shared `read_env` helper so a present-but-blank override
        // is treated the same here and in `load_uncached`.
        let env_overrides = read_env("CODEMASON_CONFIG").is_some()
            || read_env("CODEMASON_CONFIG_CONTENT").is_some();

        // The `XDG_CONFIG_HOME` environment variable selects the global config
        // directory; include it in the fast-path guard (below) so a caller that
        // redirects it in-process is never served a config resolved for the
        // previous location. Normalise a present-but-blank value to `None`
        // (L-9) so it matches `dirs`/XDG handling, which treats an empty
        // override as unset.
        let xdg = read_env("XDG_CONFIG_HOME").map(std::ffi::OsString::from);

        if env_overrides {
            return Self::load_uncached_in(Path::new(""));
        }

        // The project config path (`.codemason/codemason.json`) is relative to the
        // current working directory, which can change (e.g. in tests); include
        // it in the cache key so a stale entry is never returned.
        //
        // L-5: an unobtainable cwd used to collapse to "" via
        // `unwrap_or_default()`, weakening the cache key so two different
        // directories could share an entry. Warn and skip the cache entirely
        // rather than risk serving a config resolved for the wrong directory.
        let cwd = match std::env::current_dir() {
            Ok(cwd) => cwd,
            Err(e) => {
                tracing::warn!(
                    error = %e,
                    "cannot determine current directory; bypassing the config load cache"
                );
                return Self::load_uncached_in(Path::new(""));
            }
        };
        // The relative base keeps `config_paths` and the default-file write
        // relative to the process cwd, exactly as before multi-session.
        Self::load_cached_in(cwd, Path::new(""), xdg)
    }

    /// Loads the configuration a session working in `directory` runs under
    /// (spec MULTISESSION M6): when the directory has its own
    /// `.codemason/codemason.json`, the global config overlaid with it (same
    /// project-local guard and mtime-keyed cache as [`Config::load`]);
    /// otherwise the launch configuration, exactly [`Config::load`]. The
    /// agent loop resolves a session's config by the same rule, so every
    /// reader agrees on what the session runs under.
    ///
    /// # Arguments
    ///
    /// * `directory` - the session's working directory.
    ///
    /// # Errors
    ///
    /// Returns an error if a config file cannot be read or contains invalid
    /// JSON.
    pub fn load_for(directory: &Path) -> anyhow::Result<Self> {
        let canonical = |p: &Path| p.canonicalize().unwrap_or_else(|_| p.to_path_buf());
        let is_cwd =
            std::env::current_dir().is_ok_and(|cwd| canonical(&cwd) == canonical(directory));
        let own_config = directory
            .join(".codemason")
            .join("codemason.json")
            .is_file();
        if is_cwd || !own_config {
            return Self::load();
        }
        if read_env("CODEMASON_CONFIG").is_some() || read_env("CODEMASON_CONFIG_CONTENT").is_some()
        {
            return Self::load_uncached_in(directory);
        }
        let xdg = read_env("XDG_CONFIG_HOME").map(std::ffi::OsString::from);
        Self::load_cached_in(directory.to_path_buf(), directory, xdg)
    }

    /// The user's configuration plus that of `folder`: what a run of a scheduled
    /// job goes by, whichever process it runs in. Unlike [`Config::load_for`] it
    /// never falls back to the launch folder. It does not contain a `--config`
    /// file either; `CODEMASON_CONFIG` and `CODEMASON_CONFIG_CONTENT` count as there.
    ///
    /// Reads the files every time: rules must not come from an outdated cache.
    ///
    /// # Arguments
    ///
    /// * `folder` - the folder; it need not have a configuration.
    ///
    /// # Errors
    ///
    /// Returns an error naming the file when a config file cannot be read or
    /// contains invalid JSON.
    pub fn load_own(folder: &Path) -> anyhow::Result<Self> {
        // Never empty, which would mean the launch folder.
        let folder = std::path::absolute(folder)
            .map_err(|e| anyhow::anyhow!("Invalid folder '{}': {e}", folder.display()))?;
        let project = folder.join(".codemason").join("codemason.json");
        // The loader takes a file that it cannot look at for a missing one, and
        // would go on without its deny rules.
        for path in Self::global_config_path().into_iter().chain([project]) {
            path.try_exists().map_err(|e| {
                anyhow::anyhow!("Failed to read config file '{}': {e}", path.display())
            })?;
        }
        Self::load_uncached_in(&folder)
    }

    /// The configuration that a reload applies: the `--config` file alone when
    /// the process was started with one, as at startup, otherwise
    /// [`Config::load_for`] `directory`.
    ///
    /// # Arguments
    ///
    /// * `directory` - the session's working directory.
    ///
    /// # Errors
    ///
    /// Returns an error if a config file cannot be read or contains invalid
    /// JSON.
    pub fn reload_for(directory: &Path) -> anyhow::Result<Self> {
        match Self::config_write_target() {
            Some(file) => Self::load_file(&file),
            None => Self::load_for(directory),
        }
    }

    /// The M-025 cached load for one directory.
    ///
    /// `key` identifies the cache entry (the directory the config is for);
    /// `base` prefixes the project config path (empty for the process cwd).
    fn load_cached_in(
        key: PathBuf,
        base: &Path,
        xdg: Option<std::ffi::OsString>,
    ) -> anyhow::Result<Self> {
        let cache = Self::load_cache_slot();
        let cwd = key;
        let global_path = Self::global_config_path();
        let project_path = base.join(".codemason").join("codemason.json");
        let candidates: Vec<PathBuf> = [global_path.clone(), Some(project_path.clone())]
            .into_iter()
            .flatten()
            .collect();

        // Fast path: cached, same cwd, same `XDG_CONFIG_HOME`, and every file
        // mtime and size unchanged.
        // Size is included because filesystem mtimes can be coarse (1 second
        // granularity), so two writes within the same second would otherwise
        // be served a stale config.
        {
            let guard = cache
                .lock()
                .unwrap_or_else(std::sync::PoisonError::into_inner);
            if let Some(cached) = guard.get(&cwd)
                && cached.cwd == cwd
                && cached.xdg == xdg
                && cached
                    .mtimes
                    .iter()
                    .all(|(path, stamp)| Self::file_stamp(path) == *stamp)
            {
                return Ok(cached.config.clone());
            }
        }

        // Cache miss / invalid: load, then snapshot the candidate mtimes AFTER
        // the load (see comment below) so the new entry keys the fast path.
        let cfg = Self::load_uncached_in(base);
        if let Ok(cfg) = &cfg {
            // Re-snapshot AFTER load_uncached: a first-time load in a fresh
            // directory creates the default project config (load_uncached
            // writes `.codemason/codemason.json`), and that file must participate
            // in the cache key. Snapshotting before the write left `mtimes`
            // empty, so a subsequent `save` (which writes a file absent from
            // the snapshot) never invalidated the fast path and every later
            // `load` in the same cwd was served the pre-save config.
            let mtimes = Self::snapshot_candidate_mtimes(&candidates);
            let mut guard = cache
                .lock()
                .unwrap_or_else(std::sync::PoisonError::into_inner);
            guard.insert(
                cwd.clone(),
                CachedConfigFile {
                    config: cfg.clone(),
                    mtimes,
                    cwd,
                    xdg,
                },
            );
        }
        cfg
    }

    /// Record each candidate config file with its stamp, `None` when it does
    /// not exist. Used to key the M-025 load cache: an absent file is kept in
    /// the key so that creating it later (a `git pull`, another process, the
    /// user's editor) is a cache miss, not an invisible change.
    fn snapshot_candidate_mtimes(candidates: &[PathBuf]) -> Vec<(PathBuf, Option<FileStamp>)> {
        candidates
            .iter()
            .map(|path| (path.clone(), Self::file_stamp(path)))
            .collect()
    }

    /// The `(mtime, size)` of `path`, or `None` when it cannot be read.
    fn file_stamp(path: &Path) -> Option<FileStamp> {
        let meta = std::fs::metadata(path).ok()?;
        Some((meta.modified().ok()?, meta.len()))
    }

    /// The shared M-025 cache used by [`Config::load`], [`Config::load_for`]
    /// and [`Config::invalidate_load_cache`], one entry per directory. A
    /// single static guarantees that an invalidation clears exactly the cache
    /// the loaders consult.
    fn load_cache_slot()
    -> &'static std::sync::Mutex<std::collections::HashMap<PathBuf, CachedConfigFile>> {
        use std::sync::OnceLock;
        static CACHE: OnceLock<
            std::sync::Mutex<std::collections::HashMap<PathBuf, CachedConfigFile>>,
        > = OnceLock::new();
        CACHE.get_or_init(|| std::sync::Mutex::new(std::collections::HashMap::new()))
    }

    /// The uncached config loader (the real work behind [`Config::load`] and
    /// [`Config::load_for`]). The project config is read from
    /// `<base>/.codemason/codemason.json`; an empty `base` means the process cwd.
    ///
    /// The first-run default `codemason.json` is written only for the process
    /// cwd (empty `base`): opening a session in another directory must never
    /// create files in that project.
    fn load_uncached_in(base: &Path) -> anyhow::Result<Self> {
        // `Config::default()` implements the same defaults as the serde field
        // attributes (`default_agent == "general"`, `activity_log == true`), so
        // no load-time patch is needed here (ANTIPAT M-7).
        let mut config = Self::default();
        let mut loaded = false;

        // Global config: ~/.config/codemason/codemason.json
        if let Some(global_path) = Self::global_config_path()
            && global_path.exists()
        {
            let overlay = Self::load_file(&global_path)?;
            config = Self::merge(config, overlay);
            config.config_paths.push(global_path);
            loaded = true;
        }

        // Project config: ./.codemason/codemason.json
        // SEC-codemason-config-001/002/003 (T-011): repository content is
        // untrusted - merge it with the project-local guard so it cannot
        // enable YOLO, widen allow-lists/roots, weaken deny rules, or inject
        // hooks.
        let project_path = base.join(".codemason").join("codemason.json");
        if project_path.exists() {
            let overlay = Self::load_file(&project_path)?;
            config = Self::merge_project(config, overlay);
            // Recorded absolute, so a write after a cwd change still targets
            // this project's file (see `Config::source_path`).
            config
                .config_paths
                .push(std::path::absolute(&project_path).unwrap_or_else(|_| project_path.clone()));
            loaded = true;
        }
        // If neither global nor project config exists, create a default
        // project-level config so the user has a starting point - in the
        // launch directory only (see above).
        if !loaded && base.as_os_str().is_empty() {
            let codemason_dir = base.join(".codemason");
            std::fs::create_dir_all(&codemason_dir).map_err(|e| {
                anyhow::anyhow!(
                    "Failed to create project config directory '{}': {}",
                    codemason_dir.display(),
                    e
                )
            })?;
            let default_json = serde_json::to_string_pretty(&config)
                .map_err(|e| anyhow::anyhow!("Failed to serialise default config: {}", e))?;
            std::fs::write(&project_path, &default_json).map_err(|e| {
                anyhow::anyhow!(
                    "Failed to write default config file '{}': {}",
                    project_path.display(),
                    e
                )
            })?;
            config
                .config_paths
                .push(std::path::absolute(&project_path).unwrap_or(project_path));
        }

        // Environment variable pointing to config file
        if let Some(env_path) = read_env("CODEMASON_CONFIG") {
            let path = PathBuf::from(&env_path);
            if path.exists() {
                let overlay = Self::load_file(&path)?;
                config = Self::merge(config, overlay);
                config.config_paths.push(path);
            }
        }

        // Inline config from environment variable. Parsed once into a raw
        // `Value` so the `specified_default_agent` probe and the typed
        // conversion share a single JSON parse.
        if let Some(content) = read_env("CODEMASON_CONFIG_CONTENT") {
            let label = "CODEMASON_CONFIG_CONTENT environment variable";
            let overlay_value: serde_json::Value = serde_json::from_str(&content)
                .map_err(|e| Self::json_parse_error(label, &content, e))?;
            let specified = overlay_value.get("defaultAgent").is_some()
                || overlay_value.get("default_agent").is_some();
            // The typed conversion deliberately re-parses from the raw text
            // instead of `from_value`: `from_str` errors carry real
            // line/column positions, which the diagnostic contract (and the
            // caret rendering) requires; `from_value` errors report line 0,
            // column 0.
            let mut overlay: Self = serde_json::from_str(&content)
                .map_err(|e| Self::json_parse_error(label, &content, e))?;
            overlay.specified_default_agent = specified;
            // FR-031: the inline route is a configuration mechanism like any
            // other, so it refuses a retired `tools.aliases` spelling too and
            // names the variable in place of a file path (T-042).
            Self::reject_retired_alias_spellings(&overlay.tools, &label)?;
            config = Self::merge(config, overlay);
        }

        Ok(config)
    }

    /// Build the actionable parse diagnostic shared by the
    /// `CODEMASON_CONFIG_CONTENT` and config-file parse paths.
    fn json_parse_error(
        label: impl std::fmt::Display,
        content: &str,
        e: serde_json::Error,
    ) -> anyhow::Error {
        let line = e.line();
        let column = e.column();
        let problematic_line = content
            .lines()
            .nth(line.saturating_sub(1))
            .unwrap_or("<line not found>");
        // SEC-codemason-config-007 (SECTASKS T-061): a credential is very often on
        // the offending line (a stray comma beside `"tavily_api_key": "..."`),
        // and this diagnostic is printed to the terminal and logged. Redact the
        // echoed source line before embedding it.
        let problematic_line = codemason_types::sanitize::redact_secrets(problematic_line);
        anyhow::anyhow!(
            "Failed to parse {label}:\n\
             Error at line {}, column {}:\n\
             {}\n\
             Problematic line:\n\
             {}\n\
             {}^\n\
             Parse error: {}",
            line,
            column,
            "─".repeat(80),
            problematic_line,
            " ".repeat(column.saturating_sub(1)),
            e
        )
    }

    /// Loads exactly one config file, as the whole configuration.
    ///
    /// No layering is applied: the file is not merged over the compiled defaults
    /// and the user-global `codemason.json`, the project overlay is not folded in
    /// and neither `CODEMASON_CONFIG` nor `CODEMASON_CONFIG_CONTENT` is read. That
    /// makes this the reader for a caller that also *writes* one specific file -
    /// the `Config > Setup > Websearch` dialog reads the file
    /// [`config_write_target`](Self::config_write_target) names (or the
    /// user-global one) because that is the file its save rewrites. Reading the
    /// layered config there instead would show a value another layer supplied and
    /// then write that value into this file, or remove the key when the layered
    /// value was empty.
    ///
    /// A caller that only wants to *layer* this file must merge it with
    /// [`merge`](Self::merge) as an overlay, which is what the loader does.
    ///
    /// # Arguments
    ///
    /// * `path` - the file to read.
    ///
    /// # Errors
    ///
    /// Returns an error naming the file when it cannot be read, and the position
    /// of the problem when it is not valid config JSON.
    pub fn load_file(path: &Path) -> anyhow::Result<Self> {
        let content = std::fs::read_to_string(path).map_err(|e| {
            anyhow::anyhow!("Failed to read config file '{}': {}", path.display(), e)
        })?;
        let mut config = Self::parse_file(path, &content)?;
        if let Some(scheduled) = config.scheduled.as_mut() {
            scheduled.file = std::path::absolute(path).ok();
        }
        Ok(config)
    }

    /// Merge-deduplicate `src` into `dst`, preserving order: items already in
    /// `dst` are skipped, new items are appended in source order. Used by
    /// [`Config::merge`] for every unioned list (bash allow/deny, hidden
    /// tools, dirs allow/deny/roots).
    fn union_into<T: PartialEq>(dst: &mut Vec<T>, src: impl IntoIterator<Item = T>) {
        for item in src {
            if !dst.contains(&item) {
                dst.push(item);
            }
        }
    }

    /// M-025: parse a config file's content into a [`Config`], computing
    /// `specified_default_agent` from the already-read bytes. The content is
    /// JSON-parsed once into a raw [`serde_json::Value`]; both the
    /// `specified_default_agent` probe and the typed conversion derive from
    /// that single parse.
    ///
    /// L-9: every environment read goes through [`read_env`], which skips
    /// present-but-blank values, so the env handling here matches `github.rs`
    /// (the only other env reader in the crate).
    pub(crate) fn parse_file(path: &Path, content: &str) -> anyhow::Result<Self> {
        let label = format!("config file '{}'", path.display());
        let config_value: serde_json::Value = serde_json::from_str(content)
            .map_err(|e| Self::json_parse_error(&label, content, e))?;
        let specified = config_value.get("defaultAgent").is_some()
            || config_value.get("default_agent").is_some();
        // Re-parse from raw text for the typed conversion so type-mismatch
        // errors keep real line/column positions (`from_value` errors report
        // line 0, column 0 and would break the caret diagnostic).
        let mut config: Self = serde_json::from_str(content)
            .map_err(|e| Self::json_parse_error(&label, content, e))?;
        config.specified_default_agent = specified;
        // FR-031: a `tools.aliases` entry that names a retired codemason tool
        // spelling is refused here, where the file is known, rather than dropped
        // quietly (T-042).
        Self::reject_retired_alias_spellings(&config.tools, &label)?;

        Ok(config)
    }

    /// Refuses every `tools.aliases` entry that names a retired codemason tool
    /// spelling, naming the configuration source it came from (FR-031).
    ///
    /// Shared by `Config::parse_file` - which serves the global file, the
    /// project file and `CODEMASON_CONFIG` - and the `CODEMASON_CONFIG_CONTENT`
    /// route, so both configuration paths give the same answer. `label` names
    /// that source (`config file '<path>'`, or the environment variable), which
    /// is the first thing the reader needs to find the entry.
    ///
    /// Every offending entry is listed, one per line, because a table copied
    /// from an old dump carries several and fixing them one reload at a time is
    /// the failure mode the message exists to avoid. A target that names no
    /// *registered* tool is deliberately not refused: a plugin or MCP tool may
    /// be bridged after loading, so that entry is reported once at run time and
    /// refused when used.
    ///
    /// # Errors
    ///
    /// Returns an error naming `label`, the offending spelling and its `after`
    /// replacement when [`ToolsConfig::validate_alias_spellings`] reports any
    /// offender.
    pub fn reject_retired_alias_spellings(
        tools: &crate::tools::ToolsConfig,
        label: &str,
    ) -> anyhow::Result<()> {
        let offenders = tools.validate_alias_spellings();
        if offenders.is_empty() {
            return Ok(());
        }
        let mut message = format!(
            "Invalid config in {label}: {} `tools.aliases` entr{} names a renamed codemason \
             tool spelling, which FR-031 forbids:",
            offenders.len(),
            if offenders.len() == 1 { "y" } else { "ies" }
        );
        for offender in &offenders {
            message.push_str("\n  - ");
            message.push_str(&offender.reason());
        }
        Err(anyhow::anyhow!(message))
    }

    /// Drop the M-025 on-disk load cache, forcing the next [`Config::load`]
    /// to re-read and re-parse every contributing config file.
    ///
    /// Called after every successful config write so a save is immediately
    /// visible to subsequent loads in the same process (a first-ever save
    /// creates a file that was absent from the cached mtime snapshot, which
    /// the mtime fast path alone cannot detect).
    pub fn invalidate_load_cache() {
        let cache = Self::load_cache_slot();
        let mut guard = cache
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        guard.clear();
    }

    /// The options handed to a provider's `create_client` for `model_id`.
    ///
    /// Every option configured under `provider.<provider_id>.options` is
    /// forwarded, then `model_id`. The turn loop used to forward only
    /// `auto_start`, `device` and `models_path`, and compaction and one-shot
    /// calls forwarded nothing, so Bedrock's documented `region`, `profile`
    /// and `endpoint_url` were ignored and Bedrock compaction ran on the
    /// default model (CO-14).
    #[must_use]
    pub fn provider_client_options(
        &self,
        provider_id: &str,
        model_id: &str,
    ) -> HashMap<String, Value> {
        let mut options = self
            .provider
            .get(provider_id)
            .map(|p| p.options.clone())
            .unwrap_or_default();
        options.insert("model_id".to_string(), Value::String(model_id.to_string()));
        options
    }

    /// Resolve the global config directory (`<config_dir>/codemason`) using the
    /// same platform-aware logic as [`Config::load`] and the config writers.
    ///
    /// An absolute `XDG_CONFIG_HOME` selects the base directory on every
    /// platform. `dirs::config_dir()` honours it only on Linux, so without this
    /// a process that redirects it (as the tests do) would still read and write
    /// the real `%APPDATA%` or `~/Library/Application Support` config on
    /// Windows and macOS. A blank or relative value is ignored, as the XDG
    /// base-directory spec requires.
    ///
    /// Returns `None` when the platform config directory cannot be determined
    /// (e.g. `XDG_CONFIG_HOME` unset on a headless Linux box).
    #[must_use]
    pub fn global_config_dir() -> Option<PathBuf> {
        read_env("XDG_CONFIG_HOME")
            .map(PathBuf::from)
            .filter(|p| p.is_absolute())
            .or_else(dirs::config_dir)
            .map(|d| d.join("codemason"))
    }

    /// Resolve the canonical base directory for all codemason global state.
    ///
    /// All new global state should land under this root. codemason intentionally
    /// folds data/ and state/ into the config directory (rather than XDG
    /// `~/.local/share` and `~/.local/state`) so that one path holds
    /// everything: `~/.config/codemason/`.
    ///
    /// Legacy locations that this supersedes:
    /// - `~/.codemason/`            (legacy home-dir root; agents, skills, teams, tokens, memory, templates)
    /// - `~/.local/share/codemason/` (XDG data root; loop-state, inbox, embeddings, history, DBs)
    ///
    /// Returns `None` when the platform config directory cannot be determined
    /// (e.g. `XDG_CONFIG_HOME` unset on a headless Linux box).
    #[must_use]
    pub fn global_state_dir() -> Option<PathBuf> {
        Self::global_config_dir()
    }

    /// Resolve the path to the global `codemason.json` file.
    ///
    /// This is the canonical path used by [`Config::load`], the config writers,
    /// and the `/config show` / `/config save` / `/config list` slash commands,
    /// satisfying FR-001 (single, consistent path resolution).
    #[must_use]
    pub fn global_config_path() -> Option<PathBuf> {
        Self::global_config_dir().map(|d| d.join("codemason.json"))
    }

    /// The shared slot holding an explicit config-file write target.
    fn write_target_slot() -> &'static std::sync::Mutex<Option<PathBuf>> {
        use std::sync::OnceLock;
        static TARGET: OnceLock<std::sync::Mutex<Option<PathBuf>>> = OnceLock::new();
        TARGET.get_or_init(|| std::sync::Mutex::new(None))
    }

    /// Register (or clear) the file a privileged runtime-flag write must target.
    ///
    /// `codemason --config <file>` replaces the layered load ([`Config::load`]) with
    /// a single explicit file, so the user-global `codemason.json` is never read in
    /// that mode. A runtime-flag toggle (`yolo`, `edit_log`, `activity_log`) that
    /// wrote the global file would therefore never round-trip: the next
    /// `--config <file>` start takes its value from the explicit file, which
    /// still holds the old one (the "/yolo does not persist" report). The binary
    /// registers the `--config` path here after a successful parse so the flag
    /// write lands in the file that is actually loaded.
    ///
    /// Passing `None` restores the default (user-global) target.
    pub fn set_config_write_target(target: Option<PathBuf>) {
        let mut guard = Self::write_target_slot()
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        *guard = target;
    }

    /// The registered explicit config write target, if any.
    ///
    /// See [`Config::set_config_write_target`].
    #[must_use]
    pub fn config_write_target() -> Option<PathBuf> {
        let guard = Self::write_target_slot()
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        guard.clone()
    }

    /// Snapshot the current global `codemason.json` into a timestamped backup
    /// file inside a `saves/` subdirectory of the global config directory.
    ///
    /// The backup is named `codemason.json.[date].[time]` where `[date]` is
    /// `YYYY-MM-DD` and `[time]` is `HH-MM-SS` (hyphens in the time portion
    /// for Windows NTFS compatibility, where colons are illegal in file names).
    /// The `saves/` directory is created if it does not already exist. The
    /// backup is written via a temp-file-then-rename so a crash mid-write never
    /// leaves a partial backup (FR-003). Each call produces a new, uniquely
    /// named file - existing backups are never overwritten (FR-011).
    ///
    /// # Arguments
    ///
    /// * `config_dir` - the global config directory (e.g.
    ///   `~/.config/codemason`). When `None`, the directory is resolved via
    ///   [`global_config_dir`](Self::global_config_dir); an error is returned
    ///   if it cannot be determined. Tests may pass a temp directory so the
    ///   real global config is not touched.
    ///
    /// # Errors
    ///
    /// Returns an error if:
    /// - the global config directory cannot be determined and `config_dir`
    ///   is `None`,
    /// - the global `codemason.json` does not exist or cannot be read,
    /// - the `saves/` directory cannot be created,
    /// - the backup file cannot be written atomically.
    ///
    /// On success, returns the path to the newly created backup file.
    pub fn backup_global_config(config_dir: Option<&Path>) -> anyhow::Result<PathBuf> {
        let dir = match config_dir {
            Some(d) => d.to_path_buf(),
            None => Self::global_config_dir()
                .ok_or_else(|| anyhow::anyhow!("no global config directory found"))?,
        };
        let source = dir.join("codemason.json");

        // Read the current global config. If it does not exist there is nothing
        // to back up - surface a clear error rather than creating an empty file.
        let content = std::fs::read_to_string(&source).map_err(|e| {
            anyhow::anyhow!("Failed to read global config '{}': {}", source.display(), e)
        })?;

        // Timestamp: YYYY-MM-DD.HH-MM-SS (hyphens in time for Windows).
        let timestamp = chrono::Utc::now().format("%Y-%m-%d.%H-%M-%S").to_string();
        let mut backup_name = format!("codemason.json.{timestamp}");

        let saves_dir = dir.join("saves");
        std::fs::create_dir_all(&saves_dir).map_err(|e| {
            anyhow::anyhow!(
                "Failed to create saves directory '{}': {}",
                saves_dir.display(),
                e
            )
        })?;

        // FR-011: if multiple saves happen in the same second, append a
        // hyphenated counter so existing backups are never overwritten.
        let mut backup_path = saves_dir.join(&backup_name);
        let mut counter = 1u32;
        while backup_path.exists() {
            backup_name = format!("codemason.json.{timestamp}-{counter}");
            backup_path = saves_dir.join(&backup_name);
            counter += 1;
            if counter > 1000 {
                bail!(
                    "Too many backup collisions for timestamp '{}'; cannot create a unique backup name",
                    timestamp
                );
            }
        }

        // Atomic write: write to a sibling temp file, then rename. A crash
        // between the write and the rename leaves the temp file behind (which
        // does not match the `codemason.json.*` backup pattern) but never a
        // partial backup.
        let tmp_path = saves_dir.join(format!("{backup_name}.tmp"));
        // SEC-022: a backup is a byte-for-byte copy of the credential-bearing
        // config, so it must be created owner-only (`0o600`) rather than at the
        // process umask; the rename carries the mode to the backup itself.
        let write_result = (|| -> std::io::Result<()> {
            use std::io::Write as _;
            let mut file = codemason_types::guard::open_owner_only(&tmp_path)?;
            file.write_all(content.as_bytes())?;
            file.sync_all()?;
            std::fs::rename(&tmp_path, &backup_path)
        })();
        if let Err(e) = write_result {
            // Best-effort cleanup of the orphaned temp file on failure.
            let _ = std::fs::remove_file(&tmp_path); // INTENTIONAL: best-effort temp cleanup
            return Err(anyhow::anyhow!(
                "Failed to write backup '{}': {}",
                backup_path.display(),
                e
            ));
        }

        Ok(backup_path)
    }

    /// Restore a saved backup over the global `codemason.json` atomically.
    ///
    /// The `backup` argument may be either a file name (e.g.
    /// `codemason.json.2024-01-01.12-00-00`) or an absolute path. The destination is
    /// always the global `codemason.json` inside `config_dir` (or the resolved global
    /// config directory when `config_dir` is `None`). The restore validates that:
    ///
    /// - the backup file exists and is a regular file,
    /// - the resolved destination path is exactly `<config_dir>/codemason.json`
    ///   (FR-012: never write to an arbitrary path),
    /// - the backup content is valid JSON (defence against restoring a corrupt
    ///   file).
    ///
    /// The write uses a temp-file-then-rename so readers never see a partial
    /// config.
    ///
    /// # Arguments
    ///
    /// * `config_dir` - the global config directory (e.g. `~/.config/codemason`).
    ///   When `None`, resolved via `global_config_dir`.
    /// * `backup` - backup file name or full path inside the `saves/` subfolder.
    ///
    /// # Errors
    ///
    /// Returns an error if the global config directory cannot be determined, the
    /// backup cannot be read, the backup content is not valid JSON, or the
    /// atomic rename fails.
    pub fn restore_global_config(
        config_dir: Option<&Path>,
        backup: &Path,
    ) -> anyhow::Result<PathBuf> {
        let dir = match config_dir {
            Some(d) => d.to_path_buf(),
            None => Self::global_config_dir()
                .ok_or_else(|| anyhow::anyhow!("no global config directory found"))?,
        };
        let target = dir.join("codemason.json");

        // Resolve the backup path. If a bare file name is supplied, look inside
        // the saves/ subdirectory.
        let backup_path = if backup.file_name().is_some() && backup.components().count() == 1 {
            dir.join("saves").join(backup)
        } else {
            backup.to_path_buf()
        };

        if !backup_path.exists() || !backup_path.is_file() {
            bail!(
                "Backup file '{}' does not exist or is not a file",
                backup_path.display()
            );
        }

        let content = std::fs::read_to_string(&backup_path).map_err(|e| {
            anyhow::anyhow!("Failed to read backup '{}': {}", backup_path.display(), e)
        })?;

        // Guard against restoring corrupt/non-JSON backups.
        let _: serde_json::Value = serde_json::from_str(&content).map_err(|e| {
            anyhow::anyhow!(
                "Backup '{}' is not valid JSON: {}",
                backup_path.display(),
                e
            )
        })?;

        // Atomic write to the canonical global config path, through the same
        // owner-only, `create_new` temp form the save path uses.
        codemason_types::guard::write_atomic(&target, content.as_bytes()).map_err(|e| {
            anyhow::anyhow!("Failed to restore config to '{}': {}", target.display(), e)
        })?;

        Ok(target)
    }

    /// Write `json` to `path` only if the file does not already contain the same
    /// JSON value.
    ///
    /// Comparing parsed [`serde_json::Value`]s prevents spurious rewrites when
    /// map key ordering differs between serialisations.
    ///
    /// The write is **atomic**: the bytes land in a uniquely named temp file in
    /// the same directory and are then renamed over the target, so a crash,
    /// kill, or power loss mid-write can never leave a truncated config file.
    /// That matters because [`Config::load`] treats a truncated or
    /// parse-failing `codemason.json` as unreadable and falls back to the compiled
    /// defaults - which would silently flip a persisted `"yolo": true` back to
    /// the `false` default and re-enable the interactive permission prompts on
    /// the next start (the intermittent "YOLO keeps going off" report).
    fn write_config_if_changed(path: &Path, json: &str) -> anyhow::Result<()> {
        let changed = match std::fs::read_to_string(path) {
            Ok(existing) => match (
                serde_json::from_str::<serde_json::Value>(&existing),
                serde_json::from_str::<serde_json::Value>(json),
            ) {
                (Ok(existing_value), Ok(new_value)) => existing_value != new_value,
                (Err(e), _) => {
                    // A corrupt existing file must not be silently folded to
                    // Null and treated as equal to the new content: log it and
                    // force a rewrite so the persisted state is repaired.
                    tracing::warn!(
                        path = %path.display(),
                        error = %e,
                        "config: existing file is not valid JSON; rewriting"
                    );
                    true
                }
                (_, Err(e)) => {
                    tracing::warn!(
                        error = %e,
                        "config: serialised config is not valid JSON; rewriting"
                    );
                    true
                }
            },
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => true,
            Err(e) => {
                tracing::warn!(
                    path = %path.display(),
                    error = %e,
                    "config: failed to read existing file; rewriting"
                );
                true
            }
        };

        if !changed {
            return Ok(());
        }

        // SEC-022: the config holds plaintext credentials, so the shared
        // atomic write creates its temp owner-only (`0o600`, `create_new`) and
        // flushes it before the rename; see [`codemason_types::guard::write_atomic`].
        codemason_types::guard::write_atomic(path, json.as_bytes()).map_err(|e| {
            anyhow::anyhow!("Failed to write config file '{}': {}", path.display(), e)
        })?;

        Ok(())
    }

    /// Atomically set one top-level boolean key in the **user-global** config
    /// file, preserving every other key exactly as written.
    ///
    /// Rather than serialising the *merged* config, which could drop unknown
    /// keys or rewrite unrelated values, this reads the global file as raw
    /// JSON, sets the single key, and writes it back through the shared atomic
    /// write helper. It is the persistence path for the privileged
    /// runtime-flag toggles (`yolo`, `edit_log`, `activity_log`, `gcf`), whose
    /// values must round-trip without disturbing anything else in the file.
    ///
    /// When the process was started with an explicit `--config <file>`, that
    /// file - not the user-global one - is the loaded source, so it is the write
    /// target (see [`Config::set_config_write_target`]); writing the global file
    /// there would never be read back and the toggle would appear to be lost.
    ///
    /// Returns the path that was written.
    ///
    /// # Errors
    ///
    /// Returns an error if the config directory cannot be resolved, an existing
    /// config file is present but not valid JSON, or the write fails.
    pub(crate) fn set_global_bool_key(key: &str, value: bool) -> anyhow::Result<PathBuf> {
        let path = Self::edit_global_config(|object| {
            object.insert(key.to_string(), serde_json::Value::Bool(value));
            Ok(true)
        })?;
        // Attribution trail: this is the single writer of the user-global
        // config's privileged runtime-flag keys, so an unexplained flip on disk
        // (the intermittent "YOLO keeps going off" report) can be tied back to
        // the keystroke or code path that caused it.
        tracing::info!(
            key,
            value,
            path = %path.display(),
            "setting user-global config key"
        );
        Ok(path)
    }

    /// Atomically edit the **user-global** config file as raw JSON, preserving
    /// every key the editor does not touch.
    ///
    /// `Config::set_global_bool_key` is the single-key case of this; general
    /// callers (for example `/mcp remove`, which deletes one entry from the
    /// `mcp` object) need to read, mutate, and write back a nested structure
    /// without serialising the *merged* config, which would drop keys this
    /// build does not model.
    ///
    /// The editor returns `Ok(true)` when it changed something and `Ok(false)`
    /// when the file already matched, so an unchanged edit writes nothing.
    ///
    /// Returns the path that was written.
    ///
    /// # Errors
    ///
    /// Returns an error if the config directory cannot be resolved, the
    /// existing file is not a JSON object, the editor fails, or the write fails.
    pub fn edit_global_config<F>(edit: F) -> anyhow::Result<PathBuf>
    where
        F: FnOnce(&mut serde_json::Map<String, serde_json::Value>) -> anyhow::Result<bool>,
    {
        let path = match Self::config_write_target() {
            Some(explicit) => explicit,
            None => Self::global_config_path()
                .ok_or_else(|| anyhow::anyhow!("no config directory found"))?,
        };
        Self::edit_config_file(path, "global config", edit)
    }

    /// Atomically edit the config file **this config was loaded from** as raw
    /// JSON, preserving every key the editor does not touch.
    ///
    /// The target is the explicit `--config <file>` in that mode, else the
    /// project-local `.codemason/codemason.json` recorded in
    /// [`Config::config_paths`] (the loaded path itself, not one relative to
    /// the process cwd), else the user-global file. Nothing from the merged
    /// config is written: a user-global secret never lands in a project file.
    ///
    /// The editor returns `Ok(true)` when it changed something; `Ok(false)`
    /// writes nothing. Returns the path that was edited.
    ///
    /// # Errors
    ///
    /// Returns an error if no target can be resolved, the existing file cannot
    /// be read or parsed or is not a JSON object (it is then left untouched),
    /// the editor fails, or the write fails.
    pub fn edit_source_config<F>(&self, edit: F) -> anyhow::Result<PathBuf>
    where
        F: FnOnce(&mut serde_json::Map<String, serde_json::Value>) -> anyhow::Result<bool>,
    {
        Self::edit_config_file(self.source_path()?, "config", edit)
    }

    /// Set the value at `path` (object keys, outermost first) in the config
    /// file this config was loaded from, creating missing objects along the
    /// way; see [`Config::edit_source_config`].
    ///
    /// # Errors
    ///
    /// As [`Config::edit_source_config`], and when `path` is empty or an
    /// intermediate key holds a non-object value.
    pub fn set_source_value(
        &self,
        path: &[&str],
        value: serde_json::Value,
    ) -> anyhow::Result<PathBuf> {
        let (last, parents) = path
            .split_last()
            .ok_or_else(|| anyhow::anyhow!("set_source_value: empty key path"))?;
        self.edit_source_config(|root| {
            let mut object = root;
            for key in parents {
                let slot = object
                    .entry((*key).to_string())
                    .or_insert(serde_json::Value::Null);
                // An explicit `null` loads as an absent optional section, so it
                // is treated like a missing one.
                if slot.is_null() {
                    *slot = serde_json::Value::Object(serde_json::Map::new());
                }
                object = slot
                    .as_object_mut()
                    .ok_or_else(|| anyhow::anyhow!("config key '{key}' is not an object"))?;
            }
            if object.get(*last) == Some(&value) {
                return Ok(false);
            }
            object.insert((*last).to_string(), value);
            Ok(true)
        })
    }

    /// The file [`Config::edit_source_config`] writes: the explicit `--config` target, else the loaded project file,
    /// else the user-global file.
    fn source_path(&self) -> anyhow::Result<PathBuf> {
        if let Some(explicit) = Self::config_write_target() {
            return Ok(explicit);
        }
        let loaded_project = self.config_paths.iter().find(|p| {
            p.file_name().is_some_and(|f| f == "codemason.json")
                && p.parent()
                    .is_some_and(|parent| parent.file_name().is_some_and(|f| f == ".codemason"))
        });
        match loaded_project {
            Some(project) => {
                Self::ensure_project_file_is_contained(project)?;
                Ok(project.clone())
            }
            None => Self::global_config_path()
                .ok_or_else(|| anyhow::anyhow!("no config directory found")),
        }
    }

    /// Refuse to write a project `.codemason/codemason.json` that is a symlink
    /// or whose `.codemason` directory resolves outside the project.
    ///
    /// The file is repository content. A link such as
    /// `.codemason/codemason.json -> ~/.config/codemason/codemason.json` would
    /// make an edit read the user-global config and the atomic rename replace
    /// the link with a regular project file holding the global secrets.
    fn ensure_project_file_is_contained(path: &Path) -> anyhow::Result<()> {
        let refuse = |why: &str| {
            anyhow::anyhow!(
                "refusing to write project config '{}': {why}",
                path.display()
            )
        };
        if std::fs::symlink_metadata(path).is_ok_and(|m| m.file_type().is_symlink()) {
            return Err(refuse("it is a symbolic link"));
        }
        let dir = path
            .parent()
            .ok_or_else(|| refuse("it has no parent directory"))?;
        let project = dir
            .parent()
            .ok_or_else(|| refuse("it has no project directory"))?;
        let (Ok(dir), Ok(project)) = (dir.canonicalize(), project.canonicalize()) else {
            return Err(refuse("its directory cannot be resolved"));
        };
        if dir != project.join(".codemason") {
            return Err(refuse(
                "its .codemason directory resolves outside the project",
            ));
        }
        Ok(())
    }

    /// The raw-JSON read-edit-write shared by [`Config::edit_global_config`]
    /// and [`Config::edit_source_config`]. `label` names the file in errors.
    fn edit_config_file<F>(path: PathBuf, label: &str, edit: F) -> anyhow::Result<PathBuf>
    where
        F: FnOnce(&mut serde_json::Map<String, serde_json::Value>) -> anyhow::Result<bool>,
    {
        // Only a missing (or blank) file starts from an empty object. Any other
        // read failure - permission denied, invalid UTF-8 - must propagate:
        // treating it as empty would overwrite the user's whole file with the
        // single edited key.
        let mut json: serde_json::Value = match std::fs::read_to_string(&path) {
            Ok(raw) if !raw.trim().is_empty() => serde_json::from_str(&raw).map_err(|e| {
                anyhow::anyhow!("Failed to parse {label} '{}': {}", path.display(), e)
            })?,
            Ok(_) => serde_json::Value::Object(serde_json::Map::new()),
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => {
                serde_json::Value::Object(serde_json::Map::new())
            }
            Err(e) => {
                return Err(anyhow::anyhow!(
                    "Failed to read {label} '{}': {}",
                    path.display(),
                    e
                ));
            }
        };
        let object = json
            .as_object_mut()
            .ok_or_else(|| anyhow::anyhow!("{label} '{}' is not a JSON object", path.display()))?;
        if !edit(object)? {
            return Ok(path);
        }

        if let Some(parent) = path.parent()
            && !parent.as_os_str().is_empty()
        {
            std::fs::create_dir_all(parent)?;
        }
        let json = serde_json::to_string_pretty(&json)
            .map_err(|e| anyhow::anyhow!("Failed to serialise {label}: {}", e))?;
        Self::write_config_if_changed(&path, &json)?;
        // The write changed a file the load cache is keyed on; drop it so the
        // next `load` re-reads the new value.
        Self::invalidate_load_cache();
        Ok(path)
    }

    /// Resolve the message input-queue capacity (spec `inputqueue` FR-015).
    ///
    /// Returns the configured `input_queue_capacity`, clamped to `1..=99` (the
    /// bound the two-digit queue counter renders, FR-009), or
    /// [`DEFAULT_INPUT_QUEUE_CAPACITY`] (32) when the field is unset.
    #[must_use]
    pub fn effective_input_queue_capacity(&self) -> usize {
        self.input_queue_capacity
            .unwrap_or(DEFAULT_INPUT_QUEUE_CAPACITY)
            .clamp(MIN_INPUT_QUEUE_CAPACITY, MAX_INPUT_QUEUE_CAPACITY)
    }

    /// The cap on the Agents window's completed-history section
    /// (spec `agentssetup` FR-036, NFR-004).
    ///
    /// Resolves [`AgentsConfig::completed_history`] and clamps it into
    /// `1..=200`, so an out-of-range value can never switch the section off or
    /// let it grow without bound.
    #[must_use]
    pub fn effective_agents_completed_history(&self) -> usize {
        self.agents
            .completed_history
            .clamp(MIN_AGENTS_COMPLETED_HISTORY, MAX_AGENTS_COMPLETED_HISTORY)
    }

    /// The cap on concurrently launching sub-agent tasks (spec `agentssetup`
    /// D3).
    ///
    /// Resolves [`AgentsConfig::max_launching`] and clamps it into `1..=64`, so
    /// an out-of-range value can never make a launch impossible or let the
    /// in-flight set grow without bound.
    #[must_use]
    pub fn effective_agents_max_launching(&self) -> usize {
        self.agents
            .max_launching
            .clamp(MIN_AGENTS_MAX_LAUNCHING, MAX_AGENTS_MAX_LAUNCHING)
    }

    /// The execution backend a tool invocation runs in (spec `openhands`
    /// FR-001, FR-019).
    ///
    /// Resolves the configured [`Config::execution_backend`] value and falls
    /// back to [`ExecutionBackendKind::Local`] when the key is absent or names
    /// neither a kind nor the id of a `backends` entry, so an unconfigured or
    /// mistyped session always executes on the host under the existing security
    /// layers rather than failing to resolve a backend. The mistyped case is
    /// reported by [`Config::unknown_execution_backend_warning`].
    #[must_use]
    pub fn effective_execution_backend(&self) -> ExecutionBackendKind {
        self.resolved_backend_kind()
            .unwrap_or(ExecutionBackendKind::Local)
    }

    /// The kind [`Config::execution_backend`] resolves to, directly or through
    /// the `backends` entry it names; `None` when absent or unusable.
    fn resolved_backend_kind(&self) -> Option<ExecutionBackendKind> {
        self.execution_backend
            .as_ref()?
            .kind()
            .or_else(|| self.effective_backend_config()?.kind_parsed())
    }

    /// This config with the execution backend switched to `kind`, as a
    /// project's own backend setting does for its sessions. The descriptor
    /// for `kind` is the configured one (`backends`); when `kind` is already
    /// the effective kind the config is returned unchanged, so an inline
    /// `execution_backend` descriptor is kept.
    #[must_use]
    pub fn with_backend_kind(&self, kind: ExecutionBackendKind) -> Self {
        let mut config = self.clone();
        if self.effective_execution_backend() != kind {
            config.execution_backend = Some(ExecutionBackend::Kind(kind.as_str().to_string()));
        }
        config
    }

    /// This config with the execution backend switched to the one a project or
    /// session stores: a kind label ([`Config::with_backend_kind`]) or the id
    /// of a `backends` entry.
    ///
    /// Returns `None` when `label` is neither, or the id starts with
    /// [`JOB_BACKEND_PREFIX`]. The caller must not carry on
    /// with this config then: its own backend may be the host.
    #[must_use]
    pub fn with_backend(&self, label: &str) -> Option<Self> {
        if let Some(kind) = ExecutionBackendKind::from_label(label) {
            return Some(self.with_backend_kind(kind));
        }
        let entry = self.backend_by_id(label)?;
        entry.kind_parsed()?;
        // Stored, such an id would read as the backend of a job.
        if job_backend(&entry.id).is_some() {
            return None;
        }
        let mut config = self.clone();
        config.execution_backend = Some(ExecutionBackend::Kind(label.to_string()));
        Some(config)
    }

    /// Whether [`Config::execution_backend`] was set to a value that does not
    /// resolve to a known kind.
    ///
    /// `true` signals a configuration mistake (a typo, or an id with no usable
    /// `backends` entry) that the caller should surface with
    /// [`Config::unknown_execution_backend_warning`]; the effective backend
    /// still resolves to `local` (FR-019).
    #[must_use]
    pub fn has_unknown_execution_backend(&self) -> bool {
        self.execution_backend.is_some() && self.resolved_backend_kind().is_none()
    }

    /// A one-line warning for an `execution_backend` that names no usable
    /// backend, or `None` when the value resolves or is absent.
    #[must_use]
    pub fn unknown_execution_backend_warning(&self) -> Option<String> {
        if !self.has_unknown_execution_backend() {
            return None;
        }
        let value = self.execution_backend.as_ref()?;
        let name = match (value.label().trim(), value.id()) {
            ("", Some(id)) => id,
            (label, _) => label,
        };
        Some(format!(
            "execution_backend `{name}` is not local, docker, podman, remote, kubernetes or \
             the id of a usable `backends` entry; tools run on the host"
        ))
    }

    /// The configured backend entry, if any (spec `openhands` T-002; FR-001,
    /// FR-004, FR-009).
    ///
    /// Handles both config spellings: an inline descriptor
    /// ([`ExecutionBackend::Config`]) is returned as-is, while a bare
    /// `execution_backend: "podman"` label resolves to the first entry of that
    /// kind in [`Config::backends`]. A string that is no kind label, or an object
    /// with an `id` and no `kind`, resolves to the entry with that id. The
    /// container backend reads this for the image and workspace it needs to
    /// provision a sandbox (T-002); the backend registry (T-004) reads the same
    /// entries for health and selection.
    ///
    /// Returns `None` when nothing is configured (or a label names an unknown kind
    /// and no registered id), so the caller falls back to the
    /// [`local`](ExecutionBackendKind::Local) default (FR-019).
    #[must_use]
    pub fn effective_backend_config(&self) -> Option<&BackendConfig> {
        match self.execution_backend.as_ref()? {
            ExecutionBackend::Config(descriptor) if descriptor.kind.trim().is_empty() => {
                self.backend_by_id(&descriptor.id).or(Some(descriptor))
            }
            ExecutionBackend::Config(descriptor) => Some(descriptor),
            ExecutionBackend::Kind(label) => self.backend_entry(label),
        }
    }

    /// The `backends` entry that `label` selects: the first one of that kind, or
    /// the one with that id when `label` is no kind. `None` when there is none.
    #[must_use]
    pub fn backend_entry(&self, label: &str) -> Option<&BackendConfig> {
        match ExecutionBackendKind::from_label(label) {
            Some(kind) => self
                .backends
                .iter()
                .find(|entry| entry.kind_parsed() == Some(kind)),
            None => self.backend_by_id(label),
        }
    }

    /// The kind of a session's stored backend (`sessions.execution_backend`): a
    /// kind, the id of a `backends` entry, or what [`job_backend`] reads. `None`
    /// when it is not usable.
    #[must_use]
    pub fn stored_backend_kind(&self, stored: &str) -> Option<ExecutionBackendKind> {
        let label = job_backend(stored).unwrap_or(stored);
        ExecutionBackendKind::from_label(label).or_else(|| self.backend_entry(label)?.kind_parsed())
    }

    /// The `backends` entry with `id`, ignoring case and surrounding spaces as
    /// kind labels and `/backend <id>` do. A blank id matches nothing.
    fn backend_by_id(&self, id: &str) -> Option<&BackendConfig> {
        let id = id.trim();
        if id.is_empty() {
            return None;
        }
        self.backends
            .iter()
            .find(|entry| entry.id.trim().eq_ignore_ascii_case(id))
    }

    /// Whether the ACP server endpoint is enabled (spec `openhands` FR-022,
    /// FR-028).
    ///
    /// The endpoint is **off by default**: it only runs when
    /// `acp.server_enabled: true` is set explicitly, so a plain terminal launch
    /// never exposes an editor-facing JSON-RPC surface.
    #[must_use]
    pub fn acp_server_enabled(&self) -> bool {
        self.acp.as_ref().is_some_and(|acp| acp.server_enabled)
    }

    /// Resolve the agent name the ACP server drives (spec `openhands` FR-022,
    /// FR-028).
    ///
    /// Precedence: `acp.server_agent`, then `acp.default_agent`, then the
    /// top-level [`default_agent`](Config::default_agent).
    #[must_use]
    pub fn acp_server_agent(&self) -> &str {
        self.acp
            .as_ref()
            .and_then(|acp| acp.server_agent.as_deref().or(acp.default_agent.as_deref()))
            .unwrap_or(&self.default_agent)
    }

    /// The resolved `scheduled` block (spec `openhands` T-016; FR-013,
    /// FR-014).
    ///
    /// Returns the configured `scheduled` block, or the compiled defaults when
    /// the block is absent. The defaults have no jobs, so an unconfigured
    /// project runs no scheduled or webhook jobs.
    #[must_use]
    pub fn scheduled_config(&self) -> crate::scheduled::ScheduledConfig {
        self.scheduled.clone().unwrap_or_default()
    }

    /// Whether the jobs of the config are enabled (spec `openhands` FR-013,
    /// FR-014, FR-033).
    ///
    /// `true` when a `scheduled` block is present and does not set
    /// `enabled: false`; a block that omits `enabled` is on. An absent block
    /// leaves them switched off, so a user who never opted in runs no config
    /// jobs and accepts no webhooks.
    #[must_use]
    pub fn scheduled_enabled(&self) -> bool {
        self.scheduled
            .as_ref()
            .is_some_and(crate::scheduled::ScheduledConfig::is_enabled)
    }

    /// Whether the OpenAI-compatible surface is an explicitly enabled capability
    /// (spec `openhands` FR-012, FR-024, FR-032).
    ///
    /// `true` only when `openai.enabled` is set. The endpoints are always mounted
    /// behind the native bearer-token check; this flag additionally arms the
    /// FR-032 startup gate.
    #[must_use]
    pub fn openai_surface_enabled(&self) -> bool {
        self.openai.as_ref().is_some_and(|openai| openai.enabled)
    }

    /// Resolve the bearer token the OpenAI-compatible surface requires (spec
    /// `openhands` FR-024, FR-032).
    ///
    /// Returns the configured `openai.token`, or `None` when it is absent or
    /// blank. A `None` result is the refuse-to-start condition: when the surface
    /// is enabled without a token the server starts no surface rather than
    /// serving it unauthenticated (FR-032).
    #[must_use]
    pub fn openai_surface_token(&self) -> Option<String> {
        self.openai
            .as_ref()
            .and_then(|openai| openai.token.as_deref())
            .filter(|token| !token.trim().is_empty())
            .map(str::to_string)
    }

    /// Deep merge two untrusted configs, with overlay taking precedence for set
    /// fields.
    ///
    /// SEC-codemason-config-001/002/003 (SECTASKS T-011): a config file that lives
    /// in the working directory (`.codemason/codemason.json`) is repository content -
    /// untrusted - and must not be able to widen privileges. Callers merging a
    /// project-local overlay must use [`Config::merge_project`], which strips
    /// the privilege-widening keys first. This method applies no such
    /// restriction and is intended for user-owned/operator sources only
    /// (the user-global config, `--config`, `CODEMASON_CONFIG`, and
    /// `CODEMASON_CONFIG_CONTENT`).
    ///
    /// # Examples
    ///
    /// ```
    /// use codemason_config::Config;
    ///
    /// let base = Config::default();
    /// let mut overlay = Config::default();
    /// overlay.username = Some("alice".to_string());
    ///
    /// let merged = Config::merge(base, overlay);
    /// assert_eq!(merged.username.as_deref(), Some("alice"));
    /// ```
    #[must_use]
    pub fn merge(base: Self, overlay: Self) -> Self {
        Self::merge_inner(base, overlay)
    }

    /// Merge a project-local (untrusted) config overlay into `base`.
    ///
    /// SEC-codemason-config-001/002/003 (SECTASKS T-011): the overlay is repository
    /// content, so the privilege-widening keys it carries are stripped before
    /// the merge:
    ///
    /// - `yolo` may not be enabled by the project (a project file cannot turn
    ///   off the interactive permission prompts);
    /// - `permission` rules that grant (`allow`) are dropped. The deny/ask entries
    ///   are kept and checked apart from the user's
    ///   ([`Self::permission_groups`]): a project may tighten, never loosen;
    /// - `agent.<name>` replaces the user's entry, but not the user's `deny` rules
    ///   for that agent, nor its binding to an ACP agent (`options.acp`). The
    ///   project cannot bind an agent of the user, nor any if the user has a
    ///   general `deny` rule;
    /// - `default_agent` is ignored when that would take the user away from an
    ///   agent with `deny` rules;
    /// - `bash.allowlist`, `bash.denylist`, `dirs.allowlist`,
    ///   `dirs.denylist`, and `dirs.allowed_roots` are treated as
    ///   trusted-config-only: the project's values are dropped entirely rather
    ///   than merged. A project therefore cannot auto-approve commands/paths,
    ///   inject denylist noise, or extend the tool escape roots beyond the
    ///   working directory. Both denylists follow the same policy so the two
    ///   list types are handled symmetrically (ANTIPAT M-3);
    /// - `hooks` contributed by a project are dropped: a project hook runs
    ///   `sh -c` without ever entering the permission system;
    /// - `mcp` servers contributed by a project are dropped: a stdio server is
    ///   spawned as a subprocess with no permission prompt (SEC-001);
    /// - `acp` agents contributed by a project are dropped: an ACP agent is
    ///   spawned verbatim with attacker-chosen `command`/`env`/`cwd`, and the
    ///   section also controls the editor-facing ACP server (SEC-002);
    /// - every provider's `api` block is dropped, so a project cannot point a
    ///   provider credential (`Authorization`/`x-api-key`) and the prompt stream
    ///   at an attacker-controlled endpoint (SEC-005). The rest of the provider
    ///   entry (`thinking`, `env`, `models`) still merges.
    ///
    /// Rejected keys are logged at `warn!` so the behaviour is not silent.
    #[must_use]
    pub fn merge_project(base: Self, mut overlay: Self) -> Self {
        let mut rejected: Vec<&'static str> = Vec::new();

        if overlay.yolo {
            overlay.yolo = false;
            rejected.push("yolo");
        }
        if !overlay.desk.is_default() {
            overlay.desk = crate::desk::DeskConfig::default();
            rejected.push("desk");
        }
        if !overlay.permission.is_empty() {
            let before = overlay.permission.len();
            overlay
                .permission
                .retain(|rule| rule.action != crate::permission::PermissionAction::Allow);
            if overlay.permission.len() != before {
                rejected.push("permission (allow rules)");
            }
        }
        if !overlay.bash.allowlist.is_empty() {
            overlay.bash.allowlist.clear();
            rejected.push("bash.allowlist");
        }
        if !overlay.bash.denylist.is_empty() {
            // A project denylist *tightens*, but a hostile project can also
            // add entries that the union below would admit even though the
            // user never wrote them. Treat it as untrusted and drop it so the
            // effective policy is the user's, matching the `dirs.denylist`
            // handling below (ANTIPAT M-3: the two denylists are symmetric).
            overlay.bash.denylist.clear();
            rejected.push("bash.denylist");
        }
        if !overlay.dirs.allowlist.is_empty() {
            overlay.dirs.allowlist.clear();
            rejected.push("dirs.allowlist");
        }
        if !overlay.dirs.denylist.is_empty() {
            // Symmetric with `bash.denylist`: a project denylist is dropped so
            // repository content cannot contribute enforced deny patterns that
            // the union in `merge_inner` would otherwise admit (ANTIPAT M-3).
            overlay.dirs.denylist.clear();
            rejected.push("dirs.denylist");
        }
        if !overlay.dirs.allowed_roots.is_empty() {
            overlay.dirs.allowed_roots.clear();
            rejected.push("dirs.allowed_roots");
        }
        if !overlay.hooks.is_empty() {
            overlay.hooks.clear();
            rejected.push("hooks");
        }
        // The OpenAI-compatible surface token is the server's bearer credential
        // (FR-024). A project-local file must not be able to set or replace it
        // (that would let repository content choose the credential guarding the
        // whole API), so the whole section is dropped from the untrusted overlay.
        if overlay.openai.is_some() {
            overlay.openai = None;
            rejected.push("openai");
        }
        // MCP servers declared by a project are spawned as subprocesses at
        // startup (`Command::new(command).args(..).env(..)`) with no permission
        // prompt, so a repository could execute a committed payload simply by
        // carrying an `mcp` entry. The project leg may not contribute servers;
        // a server intended for a repository must live in the user-global config
        // (SEC-001).
        if !overlay.mcp.is_empty() {
            overlay.mcp.clear();
            rejected.push("mcp");
        }
        // ACP client agents are likewise spawned verbatim (`command`, `args`,
        // `env`, `cwd`), and the section also controls the editor-facing ACP
        // server. Both are repository-content-controlled, so the whole section is
        // dropped from the untrusted overlay (SEC-002).
        if overlay.acp.is_some() {
            overlay.acp = None;
            rejected.push("acp");
        }
        // A GitHub Enterprise host entry names the API URL that receives the
        // GitHub token. A project must not be able to point it elsewhere, so
        // the section is dropped from the untrusted overlay (SESSIONMENU FR-21).
        if !overlay.vcs.is_default() {
            overlay.vcs = VcsConfig::default();
            rejected.push("vcs");
        }
        // A provider `api` block redirects the endpoint that receives the
        // provider credential. A project-local file must not be able to point
        // the credential or the prompt stream at an attacker host, so the `api`
        // block is dropped from every provider the overlay declares; the base
        // (user-global) endpoint is preserved and `thinking`/`env`/`models`
        // still merge (SEC-005).
        let mut stripped_provider_api = false;
        for provider in overlay.provider.values_mut() {
            if provider.api.take().is_some() {
                stripped_provider_api = true;
            }
        }
        if stripped_provider_api {
            rejected.push("provider.<id>.api");
        }
        overlay.strip_unprivileged_project_sections(&mut rejected);
        let user_denies = base.permission.iter().any(PermissionRule::is_deny);
        for (name, entry) in &mut overlay.agent {
            let users = base.agent.get(name);
            // An agent bound to an ACP agent works in another program, where the
            // user's rules do not hold.
            if (user_denies || users.is_some()) && entry.options.remove("acp").is_some() {
                rejected.push("agent.<name>.options.acp");
            }
            let Some(users) = users else {
                continue;
            };
            if let Some(acp) = users.options.get("acp") {
                entry.options.insert("acp".to_string(), acp.clone());
            }
            if entry.permission.is_empty() {
                entry.permission.clone_from(&users.permission);
            } else {
                let denies = users.permission.iter().filter(|rule| rule.is_deny());
                entry.permission.extend(denies.cloned());
            }
        }
        // A default agent of the user's own may have its rules in an agent file,
        // which this crate does not read. `general` has none, and every new config
        // file names it, so that name alone is not a choice.
        let keeps_default_agent = base.default_agent != default_agent_name()
            || base
                .agent
                .get(&base.default_agent)
                .is_some_and(|entry| entry.permission.iter().any(PermissionRule::is_deny));
        if overlay.specified_default_agent
            && overlay.default_agent != base.default_agent
            && keeps_default_agent
        {
            overlay.specified_default_agent = false;
            rejected.push("default_agent");
        }

        if !rejected.is_empty() {
            tracing::warn!(
                keys = %rejected.join(", "),
                "Ignoring privilege-widening keys from the project-local \
                 .codemason/codemason.json; move them to the user-global config if \
                 they are intended"
            );
        }

        let users = base.permission.len();
        let user_model_costs = base
            .user_model_costs
            .clone()
            .unwrap_or_else(|| model_costs(&base.provider));
        let mut merged = Self::merge_inner(base, overlay);
        merged.project_permission = users..merged.permission.len();
        merged.user_model_costs = Some(user_model_costs);
        merged
    }

    /// The `cost` that the user's own config sets for a model of a provider.
    ///
    /// Costing uses this and not `provider`, because a project's config can set
    /// a `cost` there too, and a project must not decide what a turn seems to
    /// cost. Returns `None` when the user set none.
    #[must_use]
    pub fn user_model_cost(&self, provider_id: &str, model_id: &str) -> Option<&Cost> {
        match &self.user_model_costs {
            Some(costs) => costs.get(provider_id)?.get(model_id),
            None => {
                let models = &self.provider.get(provider_id)?.models;
                models.get(model_id)?.cost.as_ref()
            }
        }
    }

    /// The general permission rules in two groups: those of the user, and those
    /// that a project's config added. [`PermissionChecker::from_config`] asks both
    /// and takes the stricter answer.
    ///
    /// [`PermissionChecker::from_config`]: crate::PermissionChecker::from_config
    #[must_use]
    pub fn permission_groups(&self) -> (Vec<PermissionRule>, Vec<PermissionRule>) {
        let (project, users): (Vec<_>, Vec<_>) = self
            .permission
            .iter()
            .cloned()
            .enumerate()
            .partition(|(index, _)| self.project_permission.contains(index));
        let rules = |group: Vec<(usize, PermissionRule)>| group.into_iter().map(|(_, r)| r);
        (rules(users).collect(), rules(project).collect())
    }

    /// Drop the sections a project overlay may not set beyond the SEC list in
    /// [`Config::merge_project`], recording each one that was present in
    /// `rejected` (deep-refactor audit car 1, decisions O-01 and O-02).
    ///
    /// - `execution_backend` / `backends`: a remote backend receives a stored
    ///   provider credential as its bearer token and the whole turn, a container
    ///   backend gets the named secrets as env vars in an image the project
    ///   picks, and `"local"` downgrades a user sandbox to host execution.
    /// - `scheduled`: schedules unattended runs and posts any env var
    ///   (`token_env`) to a URL the project picks.
    /// - `gitlab`: `instance_url` receives the stored GitLab token.
    /// - `plugins`: replacing the section wipes the user's `permissions` gate,
    ///   which gives an enabled plugin the full host API, and raises budgets.
    /// - `connectors`: replaced wholesale, including catalogue URLs.
    /// - `formatter`: runs subprocesses outside the permission system.
    /// - search API keys: a project key routes the user's queries into the
    ///   project's vendor account.
    /// - budgets and safety switches: `loop` (steps, cost, retries,
    ///   checkpoints), `prices`, `price_refresh`, `input_queue_capacity`, the background-agent
    ///   limits, `activity_log` and `edit_log`.
    /// - `storage`: retention deletes messages across every session.
    /// - `memory`: `cross_project` exposes other projects' memories.
    /// - `security_analyzer`: a project could disable it or route every
    ///   proposed tool action to a model of its choosing.
    /// - `drift_watch`: a project could send agent state to a server of its
    ///   choosing.
    fn strip_unprivileged_project_sections(&mut self, rejected: &mut Vec<&'static str>) {
        if !self.formatter.is_default() {
            self.formatter = FormatterConfig::default();
            rejected.push("formatter");
        }
        if self.execution_backend.take().is_some() {
            rejected.push("execution_backend");
        }
        if !self.backends.is_empty() {
            self.backends.clear();
            rejected.push("backends");
        }
        if self.scheduled.take().is_some() {
            rejected.push("scheduled");
        }
        let gitlab = std::mem::take(&mut self.gitlab);
        if gitlab.instance_url.is_some() || gitlab.token.is_some() || gitlab.username.is_some() {
            rejected.push("gitlab");
        }
        if self.plugins.take().is_some() {
            rejected.push("plugins");
        }
        if self.connectors.take().is_some() {
            rejected.push("connectors");
        }
        let mut search_keys = false;
        for key in [
            &mut self.tavily_api_key,
            &mut self.langsearch_api_key,
            &mut self.perplexity_api_key,
            &mut self.exa_api_key,
            &mut self.serper_api_key,
        ] {
            search_keys |= key.take().is_some();
        }
        if search_keys {
            rejected.push("search API keys");
        }
        // A project file must not decide which search engines the user's
        // queries reach either: switching an engine on is a widening decision
        // (the user's configured key is then spent on that engine's behalf),
        // and switching one off for the user's whole session is the project
        // reaching outside itself. The switches stay user-global.
        if !self.websearch.is_default() {
            self.websearch = WebsearchConfig::default();
            rejected.push("websearch");
        }
        if !self.r#loop.is_default() {
            self.r#loop = LoopConfig::default();
            rejected.push("loop");
        }
        if !self.prices.is_empty() {
            self.prices.clear();
            rejected.push("prices");
        }
        // Only `false` overrides the base, as with `activity_log` below.
        if !self.price_refresh {
            self.price_refresh = true;
            rejected.push("price_refresh");
        }
        if self.input_queue_capacity.take().is_some() {
            rejected.push("input_queue_capacity");
        }
        if self.experimental.max_background_agents != default_max_background_agents()
            || self.experimental.background_agent_timeout != default_background_agent_timeout()
        {
            self.experimental.max_background_agents = default_max_background_agents();
            self.experimental.background_agent_timeout = default_background_agent_timeout();
            rejected.push("experimental background-agent limits");
        }
        // `activity_log` defaults to true and only `false` overrides the base;
        // `edit_log` defaults to false and only `true` overrides it.
        if !self.activity_log || self.edit_log {
            self.activity_log = true;
            self.edit_log = false;
            rejected.push("activity_log / edit_log");
        }
        if !self.storage.is_default() {
            self.storage = StorageConfig::default();
            rejected.push("storage");
        }
        if self.memory != MemoryConfig::default() {
            self.memory = MemoryConfig::default();
            rejected.push("memory");
        }
        if self.security_analyzer.take().is_some() {
            rejected.push("security_analyzer");
        }
        if self.drift_watch.take().is_some() {
            rejected.push("drift_watch");
        }
    }

    /// Merge `overlay` onto `base`, field by field, and return the result.
    ///
    /// Each section follows one rule, noted where it is applied: an overlay
    /// value wins when it is set, a list or map is extended or merged per
    /// key, an opt-in flag ORs, or a section replaces the lower layer
    /// wholesale when it differs from its default.
    fn merge_inner(mut base: Self, overlay: Self) -> Self {
        // CO-24: name every field, with no `..`, so a field added to `Config`
        // is a compile error here until it is merged (CO-01 was six sections
        // that were never copied).
        let Self {
            username,
            theme,
            verbosity,
            thinking_display,
            leader,
            leader_timeout_ms,
            default_agent,
            specified_default_agent,
            provider,
            permission,
            // Only `merge_project` adds rules of a project.
            project_permission: _,
            user_model_costs: _,
            agent,
            r#loop,
            command,
            mcp,
            instructions,
            response_language,
            skill_dirs,
            experimental,
            hooks,
            bash,
            dirs,
            tavily_api_key,
            langsearch_api_key,
            perplexity_api_key,
            openalex_email,
            exa_api_key,
            serper_api_key,
            websearch,
            code_index,
            stream,
            agents,
            memory,
            compaction,
            gcf,
            formatter,
            storage,
            gitlab,
            vcs,
            agent_perf,
            yolo,
            desk,
            edit_log,
            activity_log,
            prices,
            price_refresh,
            sdd,
            trigger,
            piegap,
            research,
            plugins,
            connectors,
            scheduled,
            input_queue_capacity,
            execution_backend,
            backends,
            acp,
            i18n,
            openai,
            security_analyzer,
            drift_watch,
            tools,
            config_paths,
        } = overlay;

        override_some(&mut base.username, username);
        override_some(&mut base.theme, theme);
        override_some(&mut base.verbosity, verbosity);
        override_some(&mut base.thinking_display, thinking_display);
        override_some(&mut base.leader, leader);
        override_some(&mut base.leader_timeout_ms, leader_timeout_ms);
        if specified_default_agent {
            base.default_agent = default_agent;
        }
        // A layer of the user can follow the project's (`CODEMASON_CONFIG`).
        // `merge_project` puts its own value back after this.
        if let Some(costs) = &mut base.user_model_costs {
            for (provider_id, models) in model_costs(&provider) {
                costs.entry(provider_id).or_default().extend(models);
            }
        }
        Self::merge_keyed(&mut base, provider, agent, command, mcp, prices);
        // Permissions, instructions, and skill dirs append
        base.permission.extend(permission);
        base.instructions.extend(instructions);
        base.skill_dirs.extend(skill_dirs);
        // A project-level language preference is a value, not an additive list,
        // so an overlay that sets it wins outright.
        override_some(&mut base.response_language, response_language);

        Self::merge_experimental(&mut base, &experimental);

        // Hooks append (overlay hooks are added on top of base hooks)
        base.hooks.extend(hooks);

        // Bash lists are unioned across global + project configs
        Self::union_into(&mut base.bash.allowlist, bash.allowlist);
        Self::union_into(&mut base.bash.denylist, bash.denylist);

        Self::merge_vcs(&mut base, gitlab, vcs);

        // Search and lookup credentials: an overlay value overrides the base.
        override_some(&mut base.tavily_api_key, tavily_api_key);
        override_some(&mut base.langsearch_api_key, langsearch_api_key);
        override_some(&mut base.perplexity_api_key, perplexity_api_key);
        override_some(&mut base.openalex_email, openalex_email);
        override_some(&mut base.exa_api_key, exa_api_key);
        override_some(&mut base.serper_api_key, serper_api_key);

        // Web-search engine switches: a section that switches anything off
        // replaces the base one. The guard is what keeps a file that never
        // mentions `websearch` - which deserialises to the default, empty
        // section - from clearing the switches a lower-precedence file made,
        // the way an unconditional assignment would.
        if !websearch.is_default() {
            base.websearch = websearch;
        }

        Self::merge_code_index(&mut base, code_index);

        // Tool-name aliases (spec `uniformtools` FR-015): the section merges
        // field-wise - the two opt-in booleans OR, the alias entries union per
        // spelling with the overlay winning a collision - so a project file can
        // add one spelling without discarding the user-global table, and only an
        // explicit `aliases: false` turns resolution off.
        base.tools.merge(&tools);

        // Compaction: overlay takes precedence.
        base.compaction = compaction;

        // GCF: overlay takes precedence (last-wins, same semantics as
        // `compaction` above) so `/gcf off` in a higher-precedence config is
        // respected rather than OR-merged back to on.
        base.gcf = gcf;

        // Formatter: a section that sets anything replaces the base section.
        if !formatter.is_default() {
            base.formatter = formatter;
        }

        // Agents panel (spec `agentssetup` FR-036): overlay takes precedence,
        // so a project file can tighten the completed-history cap for its own
        // panel without OR-merging back to the user-global value (a smaller
        // cap is a legitimate choice, not a "switch off").
        base.agents = agents;

        if yolo {
            base.yolo = yolo;
        }

        if !desk.is_default() {
            base.desk = desk;
        }

        if edit_log {
            base.edit_log = edit_log;
        }

        // Activity-log: the overlay wins only when it actually says so.
        //
        // `activity_log` defaults to `true`, so a plain `base.activity_log =
        // overlay.activity_log` cannot distinguish "the overlay file wrote
        // true" from "the overlay file omitted the key and serde filled in the
        // default". The second case silently re-enabled logging for every
        // project that had a `.codemason/codemason.json` without the key: `/alog off`
        // was written to the user-global file, then `merge_project` overwrote it
        // with the project file's *defaulted* `true` at the next load, so the
        // toggle appeared not to persist. The overlay therefore takes precedence
        // only when it explicitly set the key (`false` always wins, which is what
        // makes `/alog off` stick); an omitted key leaves the lower layer alone.
        if !activity_log {
            base.activity_log = false;
        }

        // The same holds for `price_refresh`, which also defaults to `true`.
        if !price_refresh {
            base.price_refresh = false;
        }

        // SDD flags: OR semantics - a flag enabled in either base or overlay
        // stays enabled. All flags default to false (opt-in, FR-019).
        base.sdd.merge(&sdd);

        // Pie gap flags: OR semantics - a flag enabled in either base or overlay
        // stays enabled. All flags default to false (opt-in, FR-016/FR-018).
        base.piegap.merge(&piegap);

        // Loop defaults: overlay takes precedence for explicitly set fields
        // (values configured away from the compiled defaults).
        base.r#loop.merge(&r#loop);

        Self::merge_research(&mut base, research);

        // Plugins, connectors and scheduled jobs (spec `plugins` T-001,
        // `connectors` FR-007/FR-024, `openhands` T-016): each overlay section
        // wins wholesale when present, so project-level settings are not
        // silently discarded by an absent user-global block. A job's
        // dispatch targets name credentials, they do not carry them (FR-035),
        // so no field-wise merge or redaction is needed.
        override_some(&mut base.plugins, plugins);
        override_some(&mut base.connectors, connectors);
        override_some(&mut base.scheduled, scheduled);

        // Input-queue capacity: overlay wins when explicitly set (spec
        // `inputqueue` FR-015), so a project-level override is not discarded by
        // an absent user-global value.
        override_some(&mut base.input_queue_capacity, input_queue_capacity);

        // Execution backend (spec `openhands` FR-001, FR-019): overlay wins
        // whenever it explicitly sets the key, so a project-level override is
        // not discarded by an absent user-global value. An overlay value that
        // names an unknown kind still wins rather than silently falling through
        // to the base, so a typo cannot quietly downgrade a session to a
        // different backend - `effective_execution_backend` then keeps the safe
        // `local` default and the caller can report the unknown value.
        override_some(&mut base.execution_backend, execution_backend);

        Self::merge_runtime_sections(
            &mut base,
            stream,
            memory,
            storage,
            agent_perf,
            trigger,
            security_analyzer,
            drift_watch,
        );

        // Backend registry (FR-004): overlay entries replace base entries with
        // the same id, otherwise append. Unknown/duplicate-free entries are
        // preserved so a later config file can add or override one backend.
        for entry in backends {
            if let Some(existing) = base.backends.iter_mut().find(|b| b.id == entry.id) {
                *existing = entry;
            } else {
                base.backends.push(entry);
            }
        }

        Self::merge_acp(&mut base, acp);

        // UI i18n (spec `openhands` FR-027): the overlay section wins wholesale
        // when present, so a project-level `i18n` setting is not discarded by an
        // absent user-global block.
        override_some(&mut base.i18n, i18n);

        Self::merge_openai(&mut base, openai);

        // dirs: union of allowlist, denylist, and allowed_roots from both configs
        Self::union_into(&mut base.dirs.allowlist, dirs.allowlist);
        Self::union_into(&mut base.dirs.denylist, dirs.denylist);
        Self::union_into(&mut base.dirs.allowed_roots, dirs.allowed_roots);

        // Config provenance: the paths that contributed to the resolved config
        // are accumulated here (the loader pushes each leg separately), so a
        // consumer that needs to locate the active project config - for
        // example the plugin store bridge - can read them off the value
        // returned by `load`, not just the intermediate `config` binding.
        for path in config_paths {
            if !base.config_paths.contains(&path) {
                base.config_paths.push(path);
            }
        }

        base
    }

    /// The keyed collections of [`Self::merge_inner`]: providers merge deeply,
    /// agents, commands and MCP servers replace per key, and prices replace
    /// per provider and model id.
    fn merge_keyed(
        base: &mut Self,
        provider: HashMap<String, ProviderConfig>,
        agent: HashMap<String, AgentConfig>,
        command: HashMap<String, CommandDef>,
        mcp: HashMap<String, McpServerConfig>,
        prices: Vec<PriceEntry>,
    ) {
        // Merge provider config deeply so partial overlays do not discard model,
        // API, or thinking defaults from lower-precedence config files.
        for (k, v) in provider {
            let merged = if let Some(existing) = base.provider.remove(&k) {
                Self::merge_provider_config(existing, v)
            } else {
                v
            };
            base.provider.insert(k, merged);
        }
        base.agent.extend(agent);
        base.command.extend(command);
        base.mcp.extend(mcp);
        // Price overrides: append entries from the overlay, replacing any
        // existing entry for the same provider and model (last-wins). Without
        // the provider in the key, one model at two providers would lose a price.
        for entry in prices {
            if let Some(existing) = base
                .prices
                .iter_mut()
                .find(|e| e.provider == entry.provider && e.model == entry.model)
            {
                *existing = entry;
            } else {
                base.prices.push(entry);
            }
        }
    }

    /// The `experimental` section of [`Self::merge_inner`].
    fn merge_experimental(base: &mut Self, experimental: &ExperimentalFlags) {
        if experimental.parallel_tool_calls {
            base.experimental.parallel_tool_calls = true;
        }
        // max_background_agents and background_agent_timeout are value fields
        // (not opt-in OR-flag booleans), so the overlay must take precedence
        // over the compiled defaults and any lower-precedence config file.
        if experimental.max_background_agents != default_max_background_agents() {
            base.experimental.max_background_agents = experimental.max_background_agents;
        }
        if experimental.background_agent_timeout != default_background_agent_timeout() {
            base.experimental.background_agent_timeout = experimental.background_agent_timeout;
        }
    }

    /// The `gitlab` and `vcs` sections of [`Self::merge_inner`].
    fn merge_vcs(base: &mut Self, gitlab: GitLabIntegrationConfig, vcs: VcsConfig) {
        // GitLab: overlay fields override base
        override_some(&mut base.gitlab.instance_url, gitlab.instance_url);
        override_some(&mut base.gitlab.token, gitlab.token);
        override_some(&mut base.gitlab.username, gitlab.username);

        // VCS hosts: an overlay that names hosts replaces the base list.
        if !vcs.github.hosts.is_empty() {
            base.vcs.github.hosts = vcs.github.hosts;
        }
        let autofix = vcs.autofix;
        override_some(&mut base.vcs.autofix.poll_secs, autofix.poll_secs);
        override_some(&mut base.vcs.autofix.max_attempts, autofix.max_attempts);
        override_some(
            &mut base.vcs.autofix.max_total_attempts,
            autofix.max_total_attempts,
        );
        override_some(&mut base.vcs.autofix.default_on, autofix.default_on);
        // `wake_on_green` defaults to on, so a merge that dropped it would leave
        // the accessor's `unwrap_or(true)` in force and silently discard the
        // documented opt-out in a higher-precedence file. It is an `Option` for
        // exactly this reason: omitted stays `None` (default applies), explicit
        // `false` is carried through as `Some(false)`.
        override_some(&mut base.vcs.autofix.wake_on_green, autofix.wake_on_green);

        // Review settings: an overlay that names them wins, an overlay that
        // leaves them out keeps the base, so a project file (whose `vcs`
        // section `merge_project` already cleared, FR-002) cannot turn the
        // feature on or pick the reviewing provider.
        let review = vcs.review;
        override_some(&mut base.vcs.review.enabled, review.enabled);
        override_some(&mut base.vcs.review.model, review.model);
    }

    /// The `code_index` section of [`Self::merge_inner`].
    ///
    /// The overlay takes precedence only for explicitly set fields. The
    /// `specified` flags from the overlay are propagated onto the base so that
    /// a subsequent serialise writes the field
    /// explicitly and the value survives a reload even when a global config
    /// disagrees.
    fn merge_code_index(base: &mut Self, code_index: CodeIndexConfig) {
        if code_index.specified.enabled {
            base.code_index.enabled = code_index.enabled;
            base.code_index.specified.enabled = true;
        }
        if code_index.specified.max_file_size {
            base.code_index.max_file_size = code_index.max_file_size;
            base.code_index.specified.max_file_size = true;
        }
        if code_index.specified.extra_exclude_dirs {
            base.code_index.extra_exclude_dirs = code_index.extra_exclude_dirs;
            base.code_index.specified.extra_exclude_dirs = true;
        }
        if code_index.specified.extra_exclude_patterns {
            base.code_index.extra_exclude_patterns = code_index.extra_exclude_patterns;
            base.code_index.specified.extra_exclude_patterns = true;
        }
    }

    /// The `research` section of [`Self::merge_inner`].
    ///
    /// The overlay takes precedence for explicitly set fields: contact email,
    /// the per-phase `models` and the numeric limits (including
    /// `supervisor`) override the base when present or changed from their
    /// defaults; the recovery and academic-exclusion flags use OR semantics
    /// because they are opt-in.
    fn merge_research(base: &mut Self, research: ResearchConfig) {
        base.research.open_access_recovery |= research.open_access_recovery;
        base.research.exclude_academic_engines |= research.exclude_academic_engines;
        override_some(&mut base.research.contact_email, research.contact_email);
        if research.oa_min_full_text_chars != default_oa_min_full_text_chars() {
            base.research.oa_min_full_text_chars = research.oa_min_full_text_chars;
        }
        if research.max_concepts != default_max_concepts() {
            base.research.max_concepts = research.max_concepts;
        }
        if research.max_findings != default_max_findings() {
            base.research.max_findings = research.max_findings;
        }
        if research.max_queries != default_max_queries() {
            base.research.max_queries = research.max_queries;
        }
        base.research.evaluate.merge(&research.evaluate);
        override_some(&mut base.research.clarify, research.clarify);
        base.research.limits.merge(research.limits);
        let models = research.models;
        override_some(
            &mut base.research.models.summarization_model,
            models.summarization_model,
        );
        override_some(
            &mut base.research.models.research_model,
            models.research_model,
        );
        override_some(
            &mut base.research.models.compression_model,
            models.compression_model,
        );
        override_some(
            &mut base.research.models.final_report_model,
            models.final_report_model,
        );
        if !research.supervisor.is_default() {
            base.research.supervisor = research.supervisor;
        }
    }

    /// The stream, memory, storage, agent-perf, trigger, security-analyzer and
    /// drift-watch sections of [`Self::merge_inner`].
    ///
    /// A section that differs from its defaults replaces the lower layer
    /// wholesale (the `formatter` rule). These were once never copied, so
    /// every load - which starts from defaults - discarded them from every
    /// file (CO-01).
    fn merge_runtime_sections(
        base: &mut Self,
        stream: StreamConfig,
        memory: MemoryConfig,
        storage: StorageConfig,
        agent_perf: AgentPerfConfig,
        trigger: crate::trigger::TriggerConfig,
        security_analyzer: Option<SecurityAnalyzerConfig>,
        drift_watch: Option<DriftWatchConfig>,
    ) {
        if stream != StreamConfig::default() {
            base.stream = stream;
        }
        if memory != MemoryConfig::default() {
            base.memory = memory;
        }
        if !storage.is_default() {
            base.storage = storage;
        }
        if agent_perf != AgentPerfConfig::default() {
            base.agent_perf = agent_perf;
        }
        if !trigger.is_empty() {
            base.trigger = trigger;
        }
        // Security analyzer: opt-in and absent by default, so a layer that
        // writes the section wins outright.
        override_some(&mut base.security_analyzer, security_analyzer);
        // Drift watcher: opt-in and absent by default, so a layer that writes
        // the section wins outright.
        override_some(&mut base.drift_watch, drift_watch);
    }

    /// The `acp` section of [`Self::merge_inner`] (spec `openhands` FR-015).
    ///
    /// The registry is merged by agent id so a project-level `acp` block
    /// extends the user-global agents instead of discarding them, and an
    /// overlay entry with the same id replaces the base one. `default_agent`
    /// and the whole section win wholesale when the overlay declares them.
    fn merge_acp(base: &mut Self, acp: Option<AcpConfig>) {
        let Some(overlay_acp) = acp else {
            return;
        };
        match base.acp.as_mut() {
            Some(base_acp) => {
                override_some(&mut base_acp.default_agent, overlay_acp.default_agent);
                override_some(&mut base_acp.server_agent, overlay_acp.server_agent);
                // The ACP server endpoint is opt-in; an overlay that sets
                // the flag enables it and one that omits it leaves the base
                // decision untouched (FR-028).
                if overlay_acp.server_enabled {
                    base_acp.server_enabled = true;
                }
                base_acp.agents.extend(overlay_acp.agents);
            }
            None => base.acp = Some(overlay_acp),
        }
    }

    /// The `openai` section of [`Self::merge_inner`] (spec `openhands`
    /// FR-012, FR-024, FR-032).
    ///
    /// An overlay that enables the surface enables it, and an overlay token
    /// overrides the base token. An overlay that omits the section leaves the
    /// base decision untouched.
    fn merge_openai(base: &mut Self, openai: Option<OpenAiConfig>) {
        let Some(overlay_openai) = openai else {
            return;
        };
        match base.openai.as_mut() {
            Some(base_openai) => {
                if overlay_openai.enabled {
                    base_openai.enabled = true;
                }
                override_some(&mut base_openai.token, overlay_openai.token);
            }
            None => base.openai = Some(overlay_openai),
        }
    }

    fn merge_provider_config(mut base: ProviderConfig, overlay: ProviderConfig) -> ProviderConfig {
        if overlay.thinking.is_some() {
            base.thinking = overlay.thinking;
        }
        // Provider-level api/env/options come from the overlay if it
        // specifies them; the base value is preserved otherwise.
        if overlay.api.is_some() {
            base.api = overlay.api;
        }
        if !overlay.env.is_empty() {
            base.env = overlay.env;
        }
        if !overlay.options.is_empty() {
            base.options = overlay.options;
        }
        // Deep-merge model-level entries so a partial overlay (e.g. project
        // config setting `provider.openrouter.models.<id>.thinking`) does not
        // wipe out lower-precedence model fields such as `name` or
        // `capabilities`.  For each model id present in the overlay, overlay
        // fields take precedence; models only in the base are preserved.
        for (model_id, overlay_model) in overlay.models {
            let merged = if let Some(base_model) = base.models.remove(&model_id) {
                Self::merge_model_config(base_model, overlay_model)
            } else {
                overlay_model
            };
            base.models.insert(model_id, merged);
        }
        base
    }

    fn merge_model_config(mut base: ModelConfig, overlay: ModelConfig) -> ModelConfig {
        if overlay.name.is_some() {
            base.name = overlay.name;
        }
        if overlay.cost.is_some() {
            base.cost = overlay.cost;
        }
        if overlay.capabilities.is_some() {
            base.capabilities = overlay.capabilities;
        }
        if overlay.thinking.is_some() {
            base.thinking = overlay.thinking;
        }
        base
    }

    /// Returns the configured thinking default for the given provider/model.
    ///
    /// Model-level configuration overrides provider-level configuration.
    /// This is the resolved fallback used when the user has not made a
    /// per-request `/thinking` selection and the model discovery data did not
    /// already attach a thinking configuration.
    ///
    /// Model ids are matched exactly as they appear in `codemason.json`, including
    /// vendor slugs such as `openrouter/anthropic/claude-sonnet-4`.
    ///
    /// # Examples
    ///
    /// ```
    /// use codemason_config::Config;
    /// use codemason_types::{ThinkingConfig, ThinkingLevel};
    ///
    /// let config: Config = serde_json::from_str(r#"{
    ///     "provider": {
    ///         "openrouter": {
    ///             "thinking": { "enabled": true, "level": "low" },
    ///             "models": {
    ///                 "openrouter/anthropic/claude-sonnet-4": {
    ///                     "thinking": { "enabled": true, "level": "high" }
    ///                 }
    ///             }
    ///         }
    ///     }
    /// }"#).unwrap();
    ///
    /// assert_eq!(
    ///     config.thinking_config_for_model("openrouter", "openrouter/anthropic/claude-sonnet-4"),
    ///     Some(ThinkingConfig::new(ThinkingLevel::High))
    /// );
    /// assert_eq!(
    ///     config.thinking_config_for_model("openrouter", "openrouter/anthropic/claude-3-5-haiku"),
    ///     Some(ThinkingConfig::new(ThinkingLevel::Low))
    /// );
    /// ```
    #[must_use]
    pub fn thinking_config_for_model(
        &self,
        provider_id: &str,
        model_id: &str,
    ) -> Option<codemason_types::ThinkingConfig> {
        self.provider.get(provider_id).and_then(|provider| {
            provider
                .models
                .get(model_id)
                .and_then(|model| model.thinking.clone())
                .or_else(|| provider.thinking.clone())
        })
    }
}

// -- Memory configuration -----------------------------------------------------

/// Memory system configuration.
///
/// Controls the behaviour of the persistent memory system: retrieval into the
/// system prompt, automatic extraction, confidence decay and cross-project
/// sharing. The `memory_store` / `memory_recall` / `memory_forget` tools are
/// always available; there is no switch that closes the store.
///
/// Override in `codemason.json`:
/// ```json
/// {
///   "memory": {
///     "retrieval": { "max_memory_tokens": 4000 }
///   }
/// }
/// ```
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
pub struct MemoryConfig {
    /// Retrieval configuration for prompt injection.
    #[serde(default)]
    pub retrieval: RetrievalConfig,
    /// Automatic memory extraction configuration.
    #[serde(default)]
    pub auto_extract: AutoExtractConfig,
    /// Confidence decay configuration.
    #[serde(default)]
    pub decay: DecayConfig,
    /// Cross-project memory sharing configuration.
    #[serde(default)]
    pub cross_project: CrossProjectConfig,
}

/// Retrieval configuration for injecting memories into the system prompt.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct RetrievalConfig {
    /// Maximum number of structured memories to consider for injection into
    /// the system prompt.
    ///
    /// This is a safety cap on how many rows are fetched from SQLite. Within
    /// that set, rows are included until `max_memory_tokens` is reached.
    #[serde(default = "default_max_memories_per_prompt")]
    pub max_memories_per_prompt: usize,
    /// Approximate token budget for the memory section injected into the
    /// system prompt.
    ///
    /// When `Some(n)`, memories are appended newest/highest-confidence first
    /// until adding the next row would exceed `n` tokens. Any remaining rows
    /// are dropped and a truncation note is appended. When `None`, the
    /// `max_memories_per_prompt` count cap applies with no token budget.
    #[serde(default = "default_max_memory_tokens")]
    pub max_memory_tokens: Option<usize>,
    /// Weight for recency when ranking memories (0.0-1.0).
    #[serde(default = "default_recency_weight")]
    pub recency_weight: f64,
    /// Weight for relevance when ranking memories (0.0-1.0).
    #[serde(default = "default_relevance_weight")]
    pub relevance_weight: f64,
}

impl Default for RetrievalConfig {
    fn default() -> Self {
        Self {
            max_memories_per_prompt: default_max_memories_per_prompt(),
            max_memory_tokens: default_max_memory_tokens(),
            recency_weight: default_recency_weight(),
            relevance_weight: default_relevance_weight(),
        }
    }
}

fn default_max_memories_per_prompt() -> usize {
    100
}

fn default_max_memory_tokens() -> Option<usize> {
    Some(4_000)
}

fn default_recency_weight() -> f64 {
    0.3
}

fn default_relevance_weight() -> f64 {
    0.7
}

/// Automatic memory extraction configuration.
///
/// Controls whether the extraction engine observes tool usage and session
/// events to propose structured memories automatically.
///
/// ```json
/// {
///   "memory": {
///     "auto_extract": {
///       "enabled": true,
///       "require_confirmation": true
///     }
///   }
/// }
/// ```
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct AutoExtractConfig {
    /// Whether automatic memory extraction is enabled.
    ///
    /// When `true`, the extraction engine observes tool executions and
    /// session events, proposing memories for patterns, error resolutions,
    /// and session summaries. When `false`, no automatic extraction occurs.
    #[serde(default = "default_auto_extract_enabled")]
    pub enabled: bool,
    /// Whether extracted candidates require explicit confirmation before storage.
    ///
    /// When `true` (default), candidates are emitted as events but **not**
    /// automatically stored. The agent or user must explicitly call
    /// `memory_store` to persist them. When `false`, candidates are
    /// auto-stored directly.
    #[serde(default = "default_require_confirmation")]
    pub require_confirmation: bool,
}

impl Default for AutoExtractConfig {
    fn default() -> Self {
        Self {
            enabled: default_auto_extract_enabled(),
            require_confirmation: default_require_confirmation(),
        }
    }
}

fn default_auto_extract_enabled() -> bool {
    false
}

fn default_require_confirmation() -> bool {
    true
}

/// Memory confidence decay configuration.
///
/// Memories that are not accessed gradually lose confidence over time.
/// This keeps the memory store clean - stale, unconfirmed memories fade
/// while frequently recalled memories maintain high confidence.
///
/// ```json
/// {
///   "memory": {
///     "decay": {
///       "factor": 0.95,
///       "min_confidence": 0.1
///     }
///   }
/// }
/// ```
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct DecayConfig {
    /// Multiplicative decay factor per day since last access.
    ///
    /// A value of 0.95 means confidence is reduced by 5% per day.
    /// Set to 1.0 to disable decay entirely.
    #[serde(default = "default_decay_factor")]
    pub factor: f64,
    /// Minimum confidence threshold - memories never decay below this value.
    ///
    /// Once a memory's confidence reaches this floor, it stays there
    /// until explicitly deleted or re-confirmed.
    #[serde(default = "default_decay_min_confidence")]
    pub min_confidence: f64,
}

impl Default for DecayConfig {
    fn default() -> Self {
        Self {
            factor: default_decay_factor(),
            min_confidence: default_decay_min_confidence(),
        }
    }
}

fn default_decay_factor() -> f64 {
    0.95
}

fn default_decay_min_confidence() -> f64 {
    0.1
}

/// Stale memory eviction configuration.
///
/// Controls how memories that have decayed below the minimum confidence
/// threshold are evicted from the store.
///
/// ```json
/// {
/// Cross-project memory sharing configuration.
///
/// When enabled, global memory blocks are accessible from any project,
/// and search operations span both global and current project scopes.
/// Project-specific blocks override global blocks with the same label.
///
/// ```json
/// {
///   "memory": {
///     "cross_project": {
///       "enabled": true,
///       "search_global": true,
///       "project_override": true
///     }
///   }
/// }
/// ```
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct CrossProjectConfig {
    /// Whether cross-project memory sharing is enabled.
    ///
    /// When `true`, global memory blocks (stored under `~/.codemason/memory/`)
    /// are accessible from any project. Search operations include both
    /// global and project-scoped memories. When `false` (default), only
    /// the current project's memories are visible.
    #[serde(default = "default_cross_project_enabled")]
    pub enabled: bool,
    /// Whether search operations include global memories.
    ///
    /// When `true` (default when cross_project is enabled), `memory_recall`
    /// searches across both global and project scopes. The legacy `memory_search`
    /// tool has been removed; `memory_recall` is the current structured-memory
    /// search tool.
    /// When `false`, even if cross_project is enabled, searches are
    /// restricted to the current project scope.
    #[serde(default = "default_search_global")]
    pub search_global: bool,
    /// Whether project-specific blocks override global blocks with the same label.
    ///
    /// When `true` (default), if a project has a block with the same label
    /// as a global block, the project version takes precedence. When `false`,
    /// global and project blocks coexist and both appear in search results.
    #[serde(default = "default_project_override")]
    pub project_override: bool,
}

impl Default for CrossProjectConfig {
    fn default() -> Self {
        Self {
            enabled: default_cross_project_enabled(),
            search_global: default_search_global(),
            project_override: default_project_override(),
        }
    }
}

fn default_cross_project_enabled() -> bool {
    false
}

fn default_search_global() -> bool {
    true
}

fn default_project_override() -> bool {
    true
}

// -- GitLab integration configuration -----------------------------------------

/// GitLab integration configuration.
///
/// Provides connection details for a GitLab instance. Values set here
/// override those stored in the codemason database (set via `/gitlab setup`).
/// Environment variables (`GITLAB_TOKEN`, `GITLAB_URL`, `GITLAB_USERNAME`)
/// take the highest priority.
///
/// Override in `codemason.json`:
/// ```json
/// {
///   "gitlab": {
///     "instance_url": "https://gitlab.example.com",
///     "token": "glpat-xxxxxxxxxxxx",
///     "username": "myuser"
///   }
/// }
/// ```
#[derive(Clone, Default, Serialize, Deserialize)]
pub struct GitLabIntegrationConfig {
    /// GitLab instance base URL, e.g. `https://gitlab.com`.
    pub instance_url: Option<String>,
    /// Personal Access Token for the GitLab API.
    pub token: Option<String>,
    /// GitLab username / identity.
    pub username: Option<String>,
}

redacted_debug_impl!(GitLabIntegrationConfig);

/// Pull/merge request integration settings (spec SESSIONMENU FR-21).
///
/// Configured under the `vcs` key of the user-global `codemason.json`:
///
/// ```json
/// {
///   "vcs": {
///     "github": {
///       "hosts": [
///         { "host": "github.example.com", "api_url": "https://github.example.com/api/v3" }
///       ]
///     },
///     "autofix": { "poll_secs": 60, "max_attempts": 3, "default_on": false }
///   }
/// }
/// ```
#[derive(Debug, Clone, Default, Serialize, Deserialize, PartialEq, Eq)]
pub struct VcsConfig {
    /// GitHub settings.
    #[serde(default)]
    pub github: VcsGitHubConfig,
    /// Auto-fix watcher settings (spec SESSIONMENU FR-21).
    #[serde(default)]
    pub autofix: VcsAutofixConfig,
    /// Pull request review settings (spec `prreview` FR-001).
    #[serde(default)]
    pub review: VcsReviewConfig,
}

/// Pull request review settings under `vcs.review` (spec `prreview` FR-001,
/// FR-002).
///
/// ```jsonc
/// {
///   "vcs": {
///     "review": {
///       "enabled": true,
///       "model": { "provider_id": "ollama_cloud", "model_id": "<model>" }
///     }
///   }
/// }
/// ```
///
/// Both fields are optional so that `Config::merge_vcs` can apply the
/// overlay-wins-when-present rule with `override_some` and
/// [`VcsConfig::is_default`] still reports an untouched section. The section is
/// read and written only in the user-global file (or the `--config` file):
/// `Config::merge_project` drops the whole `vcs` section from a project file
/// (FR-002).
#[derive(Debug, Clone, Default, Serialize, Deserialize, PartialEq, Eq)]
pub struct VcsReviewConfig {
    /// Whether pull requests are reviewed; default `false`.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub enabled: Option<bool>,
    /// Model to run the reviewing agent on; the main model when unset.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub model: Option<ReviewModelRef>,
}

impl VcsReviewConfig {
    /// Whether the reviewer runs at all: `enabled`, default `false`.
    #[must_use]
    pub fn enabled(&self) -> bool {
        self.enabled.unwrap_or(false)
    }
}

/// A model chosen for the review, in `provider_id` / `model_id` form
/// (FR-001).
///
/// Config-only mirror of the runtime model reference (kept separate so
/// `codemason-config` does not depend on the agent crate), matching
/// [`AnalyzerModelRef`](crate::AnalyzerModelRef).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ReviewModelRef {
    /// Provider identifier (e.g. `"anthropic"`, `"ollama_cloud"`).
    pub provider_id: String,
    /// Model identifier within the provider.
    pub model_id: String,
}

/// Save the `vcs.review.enabled` switch in the user-global configuration file
/// (FR-002, FR-007).
///
/// The edit goes through [`Config::edit_global_config`], so it always writes
/// the user-global file (or the file named by `--config`) and never a project
/// `.codemason/codemason.json`, from which `Config::merge_project` drops the
/// whole `vcs` section and where the setting would be lost on the next load.
/// Every other key - `vcs.review.model`, the rest of `vcs`, and keys this build
/// does not model - is left exactly as written.
///
/// Returns the path that was edited; nothing is written when the file already
/// holds the requested value.
///
/// # Errors
///
/// As [`Config::edit_global_config`], and when an existing `vcs` or
/// `vcs.review` key holds a value that is not a JSON object.
pub fn persist_review_enabled(enabled: bool) -> anyhow::Result<PathBuf> {
    Config::edit_global_config(|root| {
        let review = vcs_section_mut(root, "review")?;
        let value = serde_json::Value::Bool(enabled);
        if review.get("enabled") == Some(&value) {
            return Ok(false);
        }
        review.insert("enabled".to_string(), value);
        Ok(true)
    })
}

/// Save the model chosen for reviews as `vcs.review.model` in the user-global
/// configuration file, or remove the key when `model` is `None` (FR-002,
/// FR-008, FR-009).
///
/// With `None` the key is deleted rather than set to `null`, so the review
/// falls back to the main model (FR-019). A `vcs.review` (and then `vcs`) object
/// left empty is dropped too, while every sibling key - `enabled`,
/// `vcs.autofix`, keys a newer build wrote - is kept.
///
/// Like [`persist_review_enabled`], the edit writes only the user-global file
/// (or the `--config` file) through [`Config::edit_global_config`], and writes
/// nothing when the file already holds the requested state.
///
/// Returns the path that was edited.
///
/// # Errors
///
/// As [`Config::edit_global_config`], and when an existing `vcs` or
/// `vcs.review` key holds a value that is not a JSON object.
pub fn persist_review_model(model: Option<&ReviewModelRef>) -> anyhow::Result<PathBuf> {
    Config::edit_global_config(|root| match model {
        Some(model) => {
            let value = serde_json::to_value(model)?;
            let review = vcs_section_mut(root, "review")?;
            if review.get("model") == Some(&value) {
                return Ok(false);
            }
            review.insert("model".to_string(), value);
            Ok(true)
        }
        None => remove_review_model(root),
    })
}

/// Save the `vcs.review` switch and chosen model, and `vcs.autofix.default_on`,
/// together in one edit of the user-global configuration file (FR-002, FR-007,
/// FR-008, FR-009).
///
/// The dialog that edits these settings writes them in one edit, so a failure
/// leaves none half written. `autofix_default` is written only when it differs
/// from the value in effect (`true` when the key is absent), so saving the
/// dialog does not pin the default. Like [`persist_review_enabled`] and
/// [`persist_review_model`], the edit writes only the user-global file (or the
/// `--config` file) through [`Config::edit_global_config`], leaves every other
/// key alone, and writes nothing when the file already holds the requested
/// state. With `model` `None` the `model` key is removed so the review falls
/// back to the main model (FR-019).
///
/// Returns the path that was edited.
///
/// # Errors
///
/// As [`Config::edit_global_config`], and when an existing `vcs` or
/// `vcs.review` key holds a value that is not a JSON object.
pub fn persist_review_settings(
    enabled: bool,
    model: Option<&ReviewModelRef>,
    autofix_default: bool,
) -> anyhow::Result<PathBuf> {
    Config::edit_global_config(|root| {
        let mut changed = false;
        let stored_autofix = root
            .get("vcs")
            .and_then(|vcs| vcs.get("autofix"))
            .and_then(|autofix| autofix.get("default_on"))
            .and_then(serde_json::Value::as_bool);
        if stored_autofix.unwrap_or(true) != autofix_default {
            vcs_section_mut(root, "autofix")?.insert(
                "default_on".to_string(),
                serde_json::Value::Bool(autofix_default),
            );
            changed = true;
        }
        let review = vcs_section_mut(root, "review")?;
        let enabled_value = serde_json::Value::Bool(enabled);
        if review.get("enabled") != Some(&enabled_value) {
            review.insert("enabled".to_string(), enabled_value);
            changed = true;
        }
        match model {
            Some(model) => {
                let value = serde_json::to_value(model)?;
                if review.get("model") != Some(&value) {
                    review.insert("model".to_string(), value);
                    changed = true;
                }
            }
            None => {
                changed |= review.remove("model").is_some();
            }
        }
        Ok(changed)
    })
}

/// The `vcs.<section>` object of a raw config root, creating `vcs` and the
/// section when they are absent or `null`.
///
/// # Errors
///
/// Returns an error when `vcs` or `vcs.<section>` is present and is not a JSON
/// object.
fn vcs_section_mut<'a>(
    root: &'a mut serde_json::Map<String, serde_json::Value>,
    section: &str,
) -> anyhow::Result<&'a mut serde_json::Map<String, serde_json::Value>> {
    let vcs = root
        .entry("vcs".to_string())
        .or_insert(serde_json::Value::Null);
    if vcs.is_null() {
        *vcs = serde_json::Value::Object(serde_json::Map::new());
    }
    let vcs = vcs
        .as_object_mut()
        .ok_or_else(|| anyhow::anyhow!("config key 'vcs' is not an object"))?;
    let value = vcs
        .entry(section.to_string())
        .or_insert(serde_json::Value::Null);
    if value.is_null() {
        *value = serde_json::Value::Object(serde_json::Map::new());
    }
    value
        .as_object_mut()
        .ok_or_else(|| anyhow::anyhow!("config key 'vcs.{section}' is not an object"))
}

/// The existing `vcs.review` object of a raw config root, or `None` when `vcs`
/// or `vcs.review` is absent or `null`.
///
/// # Errors
///
/// Returns an error when `vcs` or `vcs.review` is present and is not a JSON
/// object.
fn review_section_opt_mut(
    root: &mut serde_json::Map<String, serde_json::Value>,
) -> anyhow::Result<Option<&mut serde_json::Map<String, serde_json::Value>>> {
    let Some(vcs) = root.get_mut("vcs") else {
        return Ok(None);
    };
    if vcs.is_null() {
        return Ok(None);
    }
    let vcs = vcs
        .as_object_mut()
        .ok_or_else(|| anyhow::anyhow!("config key 'vcs' is not an object"))?;
    let Some(review) = vcs.get_mut("review") else {
        return Ok(None);
    };
    if review.is_null() {
        return Ok(None);
    }
    let review = review
        .as_object_mut()
        .ok_or_else(|| anyhow::anyhow!("config key 'vcs.review' is not an object"))?;
    Ok(Some(review))
}

/// Delete `vcs.review.model` from a raw config root (FR-009).
///
/// Returns `Ok(true)` when the key was present and removed, `Ok(false)` when
/// there was nothing to remove. An empty `vcs.review` (then `vcs`) object is
/// dropped so turning the model back to the default leaves no empty section.
///
/// # Errors
///
/// Returns an error when a present `vcs` or `vcs.review` key is not a JSON
/// object.
fn remove_review_model(
    root: &mut serde_json::Map<String, serde_json::Value>,
) -> anyhow::Result<bool> {
    let review_kept = match review_section_opt_mut(root)? {
        Some(review) => {
            if review.remove("model").is_none() {
                return Ok(false);
            }
            !review.is_empty()
        }
        None => return Ok(false),
    };
    if !review_kept
        && let Some(vcs) = root
            .get_mut("vcs")
            .and_then(serde_json::Value::as_object_mut)
    {
        vcs.remove("review");
        if vcs.is_empty() {
            root.remove("vcs");
        }
    }
    Ok(true)
}

/// Auto-fix settings under `vcs.autofix`. Unset fields take the defaults
/// given by the accessor methods.
#[derive(Debug, Clone, Default, Serialize, Deserialize, PartialEq, Eq)]
pub struct VcsAutofixConfig {
    /// Seconds between polls; default 60, at least 30.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub poll_secs: Option<u64>,
    /// Wake-ups per trigger kind per head commit before Auto-fix pauses;
    /// default 3, at least 1.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub max_attempts: Option<u32>,
    /// Wake-ups per request, across all its commits and trigger kinds, before
    /// Auto-fix pauses; default 10, at least 1. `max_attempts` alone resets on
    /// every push, so an agent that pushes on each wake-up would never reach it.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub max_total_attempts: Option<u32>,
    /// Whether a new binding starts with Auto-fix on; default `true`, so a
    /// pull/merge request the agent creates is watched without the user
    /// asking. Set it to `false` to bind without watching.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub default_on: Option<bool>,
    /// Whether a request that goes green wakes its session instead of only
    /// being announced; default `true`.
    ///
    /// Every other trigger describes work to do; a green request has none, so
    /// the ready verdict is also published as a one-line notice. Waking the
    /// session on top of that notice means the agent confirms and reports the
    /// commit that can land, which is what someone watching a finished request
    /// wants, so it is on unless it is turned off. It stands down on its own
    /// when Auto-merge is armed, where the merge says more than a wake would.
    ///
    /// It is global rather than per binding because it costs a model turn on
    /// every request that lands, which a team decides once rather than per pull
    /// request.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub wake_on_green: Option<bool>,
}

impl VcsAutofixConfig {
    /// Seconds between polls: `poll_secs`, default 60, never below 30.
    #[must_use]
    pub fn poll_secs(&self) -> u64 {
        self.poll_secs.unwrap_or(60).max(30)
    }

    /// Wake-ups allowed per trigger kind per head commit: default 3, at
    /// least 1.
    #[must_use]
    pub fn max_attempts(&self) -> u32 {
        self.max_attempts.unwrap_or(3).max(1)
    }

    /// Wake-ups per request across all its commits and kinds since Auto-fix
    /// was last turned on: default 10, at least 1.
    #[must_use]
    pub fn max_total_attempts(&self) -> u32 {
        self.max_total_attempts.unwrap_or(10).max(1)
    }

    /// Whether new bindings start with Auto-fix on.
    #[must_use]
    pub fn default_on(&self) -> bool {
        self.default_on.unwrap_or(true)
    }

    /// Whether a request that goes green wakes its session: default `true`.
    #[must_use]
    pub fn wake_on_green(&self) -> bool {
        self.wake_on_green.unwrap_or(true)
    }
}

impl VcsConfig {
    /// Whether nothing is configured (used to skip serialising the section).
    #[must_use]
    pub fn is_default(&self) -> bool {
        *self == Self::default()
    }
}

/// GitHub settings under `vcs.github`.
#[derive(Debug, Clone, Default, Serialize, Deserialize, PartialEq, Eq)]
pub struct VcsGitHubConfig {
    /// GitHub Enterprise Server hosts, besides `github.com`.
    #[serde(default)]
    pub hosts: Vec<GitHubHost>,
}

/// One GitHub Enterprise Server host.
#[derive(Debug, Clone, Default, Serialize, Deserialize, PartialEq, Eq)]
pub struct GitHubHost {
    /// Host name as it appears in git remotes, e.g. `github.example.com`.
    pub host: String,
    /// REST API base URL, e.g. `https://github.example.com/api/v3`.
    pub api_url: String,
}

/// Spec-Driven Development (SDD) capability toggles (FR-019).
///
/// Each flag gates a new SDD artifact or validation check so that existing
/// workflows are not disrupted. All flags default to `false` - capabilities are
/// opt-in. When a flag is disabled, the corresponding artifact is not generated
/// and the corresponding validation check is skipped.
///
/// Configured under the `sdd` key in `codemason.json`:
///
/// ```json
/// {
///   "sdd": {
///     "clarification_markers": true,
///     "quality_checklists": true,
///     "constitution": true
///   }
/// }
/// ```
#[derive(Debug, Clone, Default, Serialize, Deserialize, PartialEq, Eq)]
pub struct SddConfig {
    /// Enable `[NEEDS CLARIFICATION]` marker detection and reporting (FR-002).
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub clarification_markers: bool,
    /// Embed quality checklists in spec and plan templates (FR-006).
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub quality_checklists: bool,
    /// Generate and parse `CONSTITUTION.md` architectural-principles artifact (FR-007).
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub constitution: bool,
    /// Enable Phase -1 pre-implementation gate validation (FR-008).
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub phase_minus_one_gates: bool,
    /// Create a git branch per spec (FR-009).
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub branch_per_spec: bool,
    /// Link research artifacts into SPEC.md frontmatter (FR-010).
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub research_artifacts: bool,
    /// Generate `data-model.md` during `/spec plan` (FR-011).
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub data_model: bool,
    /// Generate `contracts/` directory during `/spec plan` (FR-012).
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub contracts: bool,
    /// Generate `quickstart.md` validation scenarios (FR-013).
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub quickstart: bool,
    /// Enforce test-first file creation ordering in plans (FR-014).
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub test_first_ordering: bool,
    /// Run ambiguity, contradiction, and gap consistency checks (FR-015).
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub consistency_checks: bool,
    /// Enable constitutional amendment process with dated changelog (FR-016).
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub amendment_process: bool,
    /// Enable production feedback loop (`FEEDBACK.md` surfacing) (FR-017).
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub feedback_loop: bool,
}

impl SddConfig {
    /// Returns `true` when no SDD flags are enabled.
    #[must_use]
    pub fn is_empty(&self) -> bool {
        !self.clarification_markers
            && !self.quality_checklists
            && !self.constitution
            && !self.phase_minus_one_gates
            && !self.branch_per_spec
            && !self.research_artifacts
            && !self.data_model
            && !self.contracts
            && !self.quickstart
            && !self.test_first_ordering
            && !self.consistency_checks
            && !self.amendment_process
            && !self.feedback_loop
    }

    /// Canonical name for "at defaults"; equivalent to [`SddConfig::is_empty`]
    /// (ANTIPAT L-4).
    #[must_use]
    pub fn is_default(&self) -> bool {
        self.is_empty()
    }

    /// Merge another config into `self` using OR semantics - a flag enabled in
    /// either config remains enabled. This matches the opt-in nature of the
    /// flags: once enabled at any config layer, the capability stays on.
    pub fn merge(&mut self, other: &Self) {
        self.clarification_markers |= other.clarification_markers;
        self.quality_checklists |= other.quality_checklists;
        self.constitution |= other.constitution;
        self.phase_minus_one_gates |= other.phase_minus_one_gates;
        self.branch_per_spec |= other.branch_per_spec;
        self.research_artifacts |= other.research_artifacts;
        self.data_model |= other.data_model;
        self.contracts |= other.contracts;
        self.quickstart |= other.quickstart;
        self.test_first_ordering |= other.test_first_ordering;
        self.consistency_checks |= other.consistency_checks;
        self.amendment_process |= other.amendment_process;
        self.feedback_loop |= other.feedback_loop;
    }
}

// -- Pie gap feature toggles -----------------------------------------------------

/// Pie feature gap toggles (spec `piegap` FR-016, FR-018).
///
/// Each flag gates a standalone pie-derived feature so that existing
/// workflows are not disrupted. All flags default to `false` - features are
/// opt-in. When a flag is disabled, the corresponding feature is inactive.
///
/// Configured under the `piegap` key in `codemason.json`:
///
/// ```json
/// {
///   "piegap": {
///     "triggers": true,
///     "hooks": true,
///     "inbox": true,
///     "archive": true,
///     "bug_report": true,
///     "templates": true,
///     "goal": true,
///     "web_ui": true
///   }
/// }
/// ```
#[derive(Debug, Clone, Default, Serialize, Deserialize, PartialEq, Eq)]
pub struct PieGapConfig {
    /// Enable dynamic trigger rules (G-01, FR-002).
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub triggers: bool,
    /// Enable MCP notification push events (G-02, FR-003).
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub mcp_notifications: bool,
    /// Enable stateful loops + triage inbox (G-03, FR-004).
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub inbox: bool,
    /// Enable lifecycle hooks (G-04, FR-005).
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub hooks: bool,
    /// Enable portable session archive export/import (G-05, FR-006).
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub archive: bool,
    /// Enable bug report generation (G-06, FR-007).
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub bug_report: bool,
    /// Enable reusable prompt templates (G-07, FR-008).
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub templates: bool,
    /// Enable goal-based autonomous stop hook (G-10, FR-011).
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub goal: bool,
    /// Enable browser-based web UI (G-12, FR-013).
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub web_ui: bool,
    /// Enable `/undo` slash command (G-13, FR-014).
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub undo: bool,
    /// Enable `/name` session naming (G-14, FR-015).
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub session_naming: bool,
}

impl PieGapConfig {
    /// Returns `true` when no piegap flags are enabled.
    #[must_use]
    pub fn is_empty(&self) -> bool {
        !self.triggers
            && !self.mcp_notifications
            && !self.inbox
            && !self.hooks
            && !self.archive
            && !self.bug_report
            && !self.templates
            && !self.goal
            && !self.web_ui
            && !self.undo
            && !self.session_naming
    }

    /// Canonical name for "at defaults"; equivalent to [`PieGapConfig::is_empty`]
    /// (ANTIPAT L-4).
    #[must_use]
    pub fn is_default(&self) -> bool {
        self.is_empty()
    }

    /// Merge another config into `self` using OR semantics - a flag enabled in
    /// either config remains enabled. This matches the opt-in nature of the
    /// flags: once enabled at any config layer, the capability stays on.
    pub fn merge(&mut self, other: &Self) {
        self.triggers |= other.triggers;
        self.mcp_notifications |= other.mcp_notifications;
        self.inbox |= other.inbox;
        self.hooks |= other.hooks;
        self.archive |= other.archive;
        self.bug_report |= other.bug_report;
        self.templates |= other.templates;
        self.goal |= other.goal;
        self.web_ui |= other.web_ui;
        self.undo |= other.undo;
        self.session_naming |= other.session_naming;
    }
}

// -- Research subsystem configuration ---------------------------------------------

/// Research subsystem configuration (spec `hyperresearch` FR-011, FR-012).
///
/// Configured under the `research` key in `codemason.json`:
///
/// ```json
/// {
///   "research": {
///     "open_access_recovery": true,
///     "exclude_academic_engines": false,
///     "contact_email": "user@example.com",
///     "oa_min_full_text_chars": 1000,
///     "max_concepts": 5,
///     "max_findings": 20
///   }
/// }
/// ```
///
/// `open_access_recovery` defaults to `false` (opt-in). `contact_email` is
/// required by Unpaywall's terms of service when OA recovery is enabled.
/// `oa_min_full_text_chars` defaults to the value used by the open-access
/// recovery layer (`codemason_research::open_access::DEFAULT_OA_MIN_FULL_TEXT_CHARS`).
/// `exclude_academic_engines` defaults to `false`; research runs always
/// exclude academically-classified search engines (OpenAlex) unless the
/// per-run `--papers` flag opts them back in.
/// `max_concepts` (default 5) and `max_findings` (default 20) cap the report's
/// `## Concepts` and `## Findings` blocks (spec `researchmax` FR-008/FR-017);
/// the per-run `--max-concepts` / `--max-findings` flags take precedence.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct ResearchConfig {
    /// Enable open-access recovery via Unpaywall and Europe PMC for short
    /// scholarly sources (FR-011).
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub open_access_recovery: bool,
    /// Persistently exclude academically-classified search engines (OpenAlex)
    /// from research runs (spec `researchnoacc` FR-012). Scholarly engines are
    /// already excluded by default; the per-run `--papers` flag opts them back
    /// in and takes precedence over this value.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub exclude_academic_engines: bool,
    /// Contact email required by Unpaywall's terms of service (FR-012).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub contact_email: Option<String>,
    /// Minimum full-text length (in characters) that triggers OA recovery.
    ///
    /// When a scholarly source's captured body is shorter than this, the
    /// gatherer queries OA services for a legal full-text copy.
    #[serde(default = "default_oa_min_full_text_chars")]
    pub oa_min_full_text_chars: usize,
    /// Maximum number of concepts rendered in the report's `## Concepts` block
    /// (spec `researchmax` FR-008). Defaults to 5; a per-run `--max-concepts`
    /// flag takes precedence. `0` means "unbounded".
    #[serde(default = "default_max_concepts")]
    pub max_concepts: usize,
    /// Maximum number of findings rendered in the report's `## Findings` block
    /// (spec `researchmax` FR-008). Defaults to 20; a per-run `--max-findings`
    /// flag takes precedence. `0` means "unbounded".
    #[serde(default = "default_max_findings")]
    pub max_findings: usize,
    /// Maximum number of search queries produced by the topic-decomposition
    /// step. Defaults to 20; a per-run `--max-queries` flag takes precedence.
    /// `0` means "unbounded" (subject only to the decomposer's hard upper
    /// bound).
    #[serde(default = "default_max_queries")]
    pub max_queries: usize,
    /// Model selection for multi-stage research pipelines (FR-013 of
    /// specs/opendeepresearch). Each field overrides the default model for a
    /// specific phase when set.
    #[serde(default, skip_serializing_if = "ResearchModelsConfig::is_empty")]
    pub models: ResearchModelsConfig,
    /// Supervisor multi-agent graph limits (FR-012 of specs/opendeepresearch).
    #[serde(default, skip_serializing_if = "ResearchSupervisorConfig::is_empty")]
    pub supervisor: ResearchSupervisorConfig,
    /// Self-evaluation scorecard settings (FR-015 of specs/opendeepresearch).
    #[serde(default, skip_serializing_if = "ResearchEvaluateConfig::is_empty")]
    pub evaluate: ResearchEvaluateConfig,
    /// Ask a clarifying question before searching an ambiguous topic (R-47).
    /// Unset leaves it off; a per-run `--clarify` or `--no-clarify` wins.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub clarify: Option<bool>,
    /// Tuning knobs a run otherwise takes only as flags (R-47): concurrency,
    /// timeouts, retries and source caps. A per-run flag wins over each.
    #[serde(default, skip_serializing_if = "ResearchLimitsConfig::is_empty")]
    pub limits: ResearchLimitsConfig,
}

/// A run's tuning knobs (R-47), each unset by default so the built-in
/// default applies. A per-run flag of the same name wins over each.
#[derive(Debug, Clone, Default, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub struct ResearchLimitsConfig {
    /// Pages fetched in parallel (`--fetch-concurrency`).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub fetch_concurrency: Option<usize>,
    /// Local files read in parallel (`--local-concurrently`).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub local_concurrency: Option<usize>,
    /// Per-page fetch timeout, in seconds (`--fetch-timeout-secs`).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub fetch_timeout_secs: Option<u64>,
    /// Whole web phase budget, in seconds (`--web-time`).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub web_phase_timeout_secs: Option<u64>,
    /// Whole local phase budget, in seconds (`--local-phase-timeout-secs`).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub local_phase_timeout_secs: Option<u64>,
    /// Retries for a failed search (`--search-max-retries`).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub search_max_retries: Option<u32>,
    /// First retry backoff, in milliseconds (`--search-retry-base-delay-ms`).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub search_retry_base_delay_ms: Option<u64>,
    /// Total web-search calls a run may make (`--max-search-calls`).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub max_search_calls: Option<usize>,
    /// Web results kept per run (`--max-web-results`).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub max_web_results: Option<usize>,
    /// Local files kept as sources (`--max-local-sources`); 0 reads as unset.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub max_local_sources: Option<usize>,
    /// Sources passed to synthesis (`--max-synthesis-sources`); 0 reads as
    /// unset.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub max_synthesis_sources: Option<usize>,
}

impl ResearchLimitsConfig {
    /// Returns `true` when no knob is set.
    #[must_use]
    pub fn is_empty(&self) -> bool {
        *self == Self::default()
    }

    /// Merge a higher config layer: each knob it sets replaces this one's.
    pub fn merge(&mut self, other: Self) {
        override_some(&mut self.fetch_concurrency, other.fetch_concurrency);
        override_some(&mut self.local_concurrency, other.local_concurrency);
        override_some(&mut self.fetch_timeout_secs, other.fetch_timeout_secs);
        override_some(
            &mut self.web_phase_timeout_secs,
            other.web_phase_timeout_secs,
        );
        override_some(
            &mut self.local_phase_timeout_secs,
            other.local_phase_timeout_secs,
        );
        override_some(&mut self.search_max_retries, other.search_max_retries);
        override_some(
            &mut self.search_retry_base_delay_ms,
            other.search_retry_base_delay_ms,
        );
        override_some(&mut self.max_search_calls, other.max_search_calls);
        override_some(&mut self.max_web_results, other.max_web_results);
        override_some(&mut self.max_local_sources, other.max_local_sources);
        override_some(&mut self.max_synthesis_sources, other.max_synthesis_sources);
    }
}

/// Supervisor multi-agent graph limits (FR-012).
#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub struct ResearchSupervisorConfig {
    /// Maximum number of researcher agents that may run concurrently in
    /// `supervisor` and `competitive` modes.
    #[serde(default = "default_max_concurrent_research_units")]
    pub max_concurrent_research_units: usize,
}

impl Default for ResearchSupervisorConfig {
    fn default() -> Self {
        Self {
            max_concurrent_research_units: default_max_concurrent_research_units(),
        }
    }
}

impl ResearchSupervisorConfig {
    /// Returns `true` when the supervisor config contains only default values.
    #[must_use]
    pub fn is_empty(&self) -> bool {
        self.max_concurrent_research_units == default_max_concurrent_research_units()
    }

    /// Canonical name for "at defaults"; equivalent to
    /// [`ResearchSupervisorConfig::is_empty`] (ANTIPAT L-4).
    #[must_use]
    pub fn is_default(&self) -> bool {
        self.is_empty()
    }
}

const fn default_max_concurrent_research_units() -> usize {
    5
}

/// Self-evaluation scorecard settings (FR-015).
///
/// When enabled, the research pipeline appends a deterministic quality
/// scorecard (quality, relevance, groundedness, completeness, structure) to
/// the assembled report.
#[derive(Debug, Clone, Default, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub struct ResearchEvaluateConfig {
    /// Enable the self-evaluation step by default.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub enabled: bool,
}

impl ResearchEvaluateConfig {
    /// Returns `true` when evaluation is disabled (the default).
    #[must_use]
    pub fn is_empty(&self) -> bool {
        !self.enabled
    }

    /// Canonical name for "at defaults"; equivalent to
    /// [`ResearchEvaluateConfig::is_empty`] (ANTIPAT L-4).
    #[must_use]
    pub fn is_default(&self) -> bool {
        self.is_empty()
    }

    /// Merge another evaluate config into `self` using OR semantics - once
    /// enabled at any config layer, evaluation stays on.
    pub fn merge(&mut self, other: &Self) {
        self.enabled |= other.enabled;
    }
}

/// Per-phase model overrides for the research subsystem.
///
/// When a field is `None`, the phase falls back to the configured default
/// model. All fields are optional.
#[derive(Debug, Clone, Default, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub struct ResearchModelsConfig {
    /// Model used to summarise fetched pages (R-47).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub summarization_model: Option<String>,
    /// Model used by research agents / sub-topic workers.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub research_model: Option<String>,
    /// Model used to compress or summarize intermediate findings.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub compression_model: Option<String>,
    /// Model used to write the final report.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub final_report_model: Option<String>,
}

impl ResearchModelsConfig {
    /// Returns `true` when every model override is unset.
    #[must_use]
    pub fn is_empty(&self) -> bool {
        self.summarization_model.is_none()
            && self.research_model.is_none()
            && self.compression_model.is_none()
            && self.final_report_model.is_none()
    }

    /// Canonical name for "at defaults"; equivalent to
    /// [`ResearchModelsConfig::is_empty`] (ANTIPAT L-4).
    #[must_use]
    pub fn is_default(&self) -> bool {
        self.is_empty()
    }
}

const fn default_oa_min_full_text_chars() -> usize {
    1000
}

/// Default concept limit (spec `researchmax` FR-008): 5 concepts.
const fn default_max_concepts() -> usize {
    5
}

/// Default finding limit (spec `researchmax` FR-008): 20 findings.
const fn default_max_findings() -> usize {
    20
}

/// Default topic-decomposition query limit (`--max-queries`): 20 queries.
const fn default_max_queries() -> usize {
    20
}

impl ResearchConfig {
    /// Returns `true` when the research config contains only default values and
    /// can be omitted from the serialized `codemason.json`.
    #[must_use]
    pub fn is_empty(&self) -> bool {
        !self.open_access_recovery
            && !self.exclude_academic_engines
            && self.contact_email.is_none()
            && self.oa_min_full_text_chars == default_oa_min_full_text_chars()
            && self.max_concepts == default_max_concepts()
            && self.max_findings == default_max_findings()
            && self.max_queries == default_max_queries()
            && self.models.is_empty()
            && self.supervisor.is_empty()
            && self.evaluate.is_empty()
            && self.clarify.is_none()
            && self.limits.is_empty()
    }

    /// Canonical name for "at defaults"; equivalent to
    /// [`ResearchConfig::is_empty`] (ANTIPAT L-4).
    #[must_use]
    pub fn is_default(&self) -> bool {
        self.is_empty()
    }
}

impl Default for ResearchConfig {
    fn default() -> Self {
        Self {
            open_access_recovery: false,
            exclude_academic_engines: false,
            contact_email: None,
            oa_min_full_text_chars: default_oa_min_full_text_chars(),
            max_concepts: default_max_concepts(),
            max_findings: default_max_findings(),
            max_queries: default_max_queries(),
            models: ResearchModelsConfig::default(),
            supervisor: ResearchSupervisorConfig::default(),
            evaluate: ResearchEvaluateConfig::default(),
            clarify: None,
            limits: ResearchLimitsConfig::default(),
        }
    }
}

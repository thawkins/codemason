//! Configuration system for codemason
//!
//! This crate handles:
//! - Configuration loading from codemason.json
//! - Config merging (global + project + CLI overrides)
//! - Permission rules and checking
//! - Runtime allowlists and denylists (bash, directories)
//! - YOLO mode configuration

#![deny(unsafe_code)]

pub mod activity_log;
pub mod bash_lists;
pub mod compaction;
pub mod config;
pub mod connectors;
pub mod credential_env;
pub mod desk;
pub mod dir_lists;
pub mod drift_watch;
pub mod edit_log;
pub mod formatter;
pub mod gcf;
pub mod github;
pub mod hosted;
pub mod i18n;
pub mod list_config;
pub mod openai;
pub mod permission;
pub mod plugins;
pub mod price_refresh;
pub mod retention;
pub mod runtime_flag;
pub mod scheduled;
pub mod security_analyzer;
pub mod tools;
pub mod tools_lazy_load;
pub mod trigger;
pub mod user_dirs;
pub mod websearch;
pub mod yolo;

// Re-export commonly used types
pub use compaction::{CompactionConfig, CompactionModelRef, KeepConfig};
pub use config::{
    AcpAgentConfig, AcpConfig, AgentConfig, AgentPerfConfig, AgentsConfig, AutoExtractConfig,
    BackendConfig, Capabilities, Config, Cost, CrossProjectConfig,
    DEFAULT_AGENTS_COMPLETED_HISTORY, DEFAULT_AGENTS_MAX_LAUNCHING, DEFAULT_ERROR_RETRY_ALLOWANCE,
    DEFAULT_INPUT_QUEUE_CAPACITY, DEFAULT_LOOP_MAX_STEPS, DEFAULT_MAX_GOAL_CHECKS,
    ExecutionBackend, ExecutionBackendKind, GitHubHost, GitLabIntegrationConfig,
    JOB_BACKEND_PREFIX, LoopConfig, McpServerConfig, McpTransport, MemoryConfig, ModelConfig,
    PieGapConfig, PriceEntry, ProviderConfig, ResearchConfig, ResearchEvaluateConfig,
    ResearchLimitsConfig, ResearchModelsConfig, ResearchSupervisorConfig, ReviewModelRef,
    SddConfig, StreamConfig, VcsAutofixConfig, VcsConfig, VcsGitHubConfig, VcsReviewConfig,
    default_acp_turn_timeout_secs, job_backend, job_sandbox, persist_review_enabled,
    persist_review_model, persist_review_settings,
};
pub use connectors::{
    ConnectorCredentialsConfig, ConnectorMarketplaceEntry, ConnectorStoreEndpoint,
    ConnectorStoresConfig, ConnectorsConfig,
};
pub use desk::DeskConfig;
pub use formatter::{FormatterConfig, FormatterEntry};
pub use gcf::GcfConfig;
pub use hosted::{KubernetesBackendConfig, SandboxLimits};
pub use i18n::{I18nConfig, LocaleCatalog, MessageKey};
pub use openai::OpenAiConfig;
pub use permission::{
    Permission, PermissionAction, PermissionChecker, PermissionDecision, PermissionRequest,
    PermissionRule,
};
pub use plugins::{MarketplaceEntry, PluginStoreEndpoint, PluginStoresConfig, PluginsConfig};
pub use scheduled::{ConfigJob, DispatchTarget, JobTrigger, ScheduledConfig};
pub use security_analyzer::{AnalyzerModelRef, SecurityAnalyzerConfig};
pub use tools::{AliasesConfig, RetiredAliasSpelling, TOOLS_ALIASES_KEY, ToolsConfig};
pub use tools_lazy_load::{CORE_BUNDLE_NAME, LazyLoadMode, ToolsLazyLoadConfig};
pub use trigger::{McpNotificationMode, TriggerConfig};
pub use websearch::{SEARCH_ENGINES, WebsearchConfig};

/// Re-synchronise every process-wide runtime flag (`yolo`, `edit_log`,
/// `activity_log`, `price_refresh`, `gcf`, `tools.lazy_load`) and the `bash` and
/// `dirs` access lists from an already-loaded [`Config`].
///
/// Callers that have just loaded or rewritten the config pass the values they
/// already hold here instead of reaching into each module, so the "which
/// config-backed flags exist" list lives in one place and a new flag cannot be
/// left un-synchronised at a second call site.
pub fn sync_runtime_flags(config: &Config) {
    yolo::sync_from_config_value(config.yolo);
    // Not `desk`: only a person turns that on, never a file that is read again.
    edit_log::sync_from_config_value(config.edit_log);
    activity_log::sync_from_config_value(config.activity_log);
    price_refresh::sync_from_config_value(config.price_refresh);
    gcf::sync_from_config_value(config.gcf.enabled);
    // Lazy tool loading (spec `metatoolspec` FR-002, FR-012): the process-wide
    // mode the request builder reads; `off` keeps the eager tool array.
    tools_lazy_load::sync_from_config_value(config.tools.lazy_load.mode);
    // UI i18n (spec `openhands` FR-027): resolve the locale + catalogue from the
    // loaded section (or the ambient locale when the section is absent) so the
    // status bar and help surface render the configured language immediately.
    i18n::sync_from_config(config);
    // Every mode starts with this call, so the user's deny lists and the
    // built-in system folders also hold outside the app.
    bash_lists::sync_from_config(config);
    dir_lists::sync_from_config(config);
}

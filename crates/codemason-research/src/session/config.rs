//! Configuration of a research session: the inputs a caller hands to
//! [`super::ResearchSession::run`].

use crate::engine::EngineConfig;
use crate::recipe::RecipeOptions;
use crate::run_config::{Depth, OutputFormat, ResearchMode, Tier};
use crate::web_gatherer::DEFAULT_FETCH_CONCURRENCY;
use std::path::PathBuf;

/// Inputs the caller supplies to [`ResearchSession::run`](super::ResearchSession::run).
#[derive(Debug, Clone, Default)]
pub struct SessionConfig {
    /// Topic and seed inputs.
    pub input: InputConfig,
    /// Output artifact settings.
    pub output: OutputConfig,
    /// Web-gathering knobs.
    pub web: WebConfig,
    /// Local/spec gathering knobs.
    pub local: LocalConfig,
    /// Analysis and synthesis knobs.
    pub analysis: AnalysisConfig,
    /// Resilience, retry, and open-access recovery knobs.
    pub resilience: ResilienceConfig,
    /// Engine selection (tier/depth/iterations).
    pub engine: RunEngineConfig,
    /// When `true`, ask a single clarifying question before web searches if
    /// the topic is ambiguous (FR-005, FR-017). Defaults to `false`; front-end
    /// callers opt in with `--clarify`.
    pub clarify: bool,
    /// `--review-plan` (gap G5): hand the search queries to the session's
    /// [`crate::plan_review::PlanGate`] before any web search, and search the
    /// approved ones. Ignored when the session has no gate, and by iterative
    /// and supervisor runs, which plan per round.
    pub review_plan: bool,
    /// How long a plan review waits before it approves the plan as proposed,
    /// in seconds; `0` means
    /// [`crate::plan_review::DEFAULT_REVIEW_TIMEOUT`].
    pub review_plan_timeout_secs: u64,
    /// The collection a new item is created in (gap G6).
    pub collection: Option<String>,
    /// Labels recorded on the item (gap G6).
    pub tags: Vec<String>,
    /// Explicit research brief generated from the user's prompt. When `Some`,
    /// downstream agents use this as their mission statement instead of
    /// deriving one from the topic (FR-004 brief context).
    pub brief: Option<String>,
    /// Per-phase model overrides (FR-013).
    pub models: ModelConfig,
    /// Verbatim front-end invocation (CLI command, TUI slash command, or HTTP
    /// request summary) recorded in `RESEARCH.md` frontmatter for replay.
    pub invocation: Option<String>,
    /// When `true`, run the deterministic self-evaluation scorecard and append
    /// it to the assembled report (FR-008 / T-015).
    pub evaluate: bool,
    /// When `true`, a fresh gather checkpoint for the same topic stands in
    /// for gathering (R-21): `continue` sets it so a stopped run picks up at
    /// analysis without fetching again.
    pub resume: bool,
    /// The research type and what the user fixed for it.
    pub recipe: RecipeOptions,
    /// Collection settings the run dropped, by flag name; noted in its log.
    pub ignored_settings: Vec<String>,
    /// Options of a report that the tracker it becomes does not take, by flag
    /// name; noted in the run's log.
    pub dropped_options: Vec<String>,
}

/// Topic and seed inputs for a research session.
#[derive(Debug, Clone, Default)]
pub struct InputConfig {
    /// Free-form research topic - used to derive web queries and grep terms.
    ///
    /// When [`Self::from_urls`] is non-empty and `topic` is empty, the topic is
    /// derived from the fetched page body (cleaned via `readability-rs` in the
    /// `webfetch` tool) so the rest of the pipeline (query decomposition, local
    /// grep terms, synthesis) has a subject that reflects the page's actual
    /// content rather than its `<title>`. The full fetched page body is captured
    /// as the first web source regardless. When the cleaned body yields no
    /// usable topic the page title, then the URL, is used as a fallback.
    pub topic: String,
    /// Optional FR-019 extra sources directory.
    pub sources_dir: Option<PathBuf>,
    /// `--from-url <URL>`: fetch one or more URLs before gathering and use each
    /// returned page as a research subject. Repeat the flag to seed multiple
    /// pages.
    ///
    /// When one or more URLs are supplied, each fetched page is captured as a
    /// primary web source and (when `topic` is empty) the *first* page body is
    /// cleaned by the `readability-rs` extractor in the `webfetch` tool, from
    /// which a concise topic is derived for query decomposition, local-grep
    /// term derivation, and synthesis. The normal web-search phase still runs,
    /// using that derived topic, so additional related sources are gathered as
    /// usual.
    pub from_urls: Vec<String>,
    /// `--from-file <PATH>`: extract one or more local documents and use their
    /// content as research subjects in place of (or alongside) an explicit
    /// topic. Supported formats include PDF and plain text/markdown. When
    /// `topic` is empty, a concise topic is derived from the
    /// extracted text. The extracted content from each file is captured as the
    /// first `Source::Other` source; the normal web-search phase still runs using
    /// the derived topic. Repeat the flag to seed multiple files.
    pub from_files: Vec<PathBuf>,
}

/// Output artifact settings for a research session.
#[derive(Debug, Clone)]
pub struct OutputConfig {
    /// Optional FR-020 template file (resolved against `_templates/`).
    pub template: Option<String>,
    /// Output artifact selected via `--format`.
    pub output_format: OutputFormat,
    /// `--url-cloak`: when `true`, web URLs emitted in the `Sources` bullets
    /// and the `References Index` / `Sources Reference` tables are defanged
    /// (`hxxps://` scheme + `[.]` dots, wrapped in a code span) so automated
    /// URL scanners do not treat them as live links.
    pub url_cloak: bool,
}

/// Web-gathering knobs for a research session.
#[derive(Debug, Clone)]
pub struct WebConfig {
    /// Maximum web sources to capture. A value of `0` means "derive the
    /// budget from the selected depth" (see
    /// [`SessionConfig::effective_web_budget`]); the default config uses the
    /// sentinel so `--depth` actually bounds gathering volume unless the
    /// caller passes an explicit `--max-web-results`.
    pub max_web_results: usize,
    /// Maximum number of candidate pages to fetch concurrently during the
    /// web-gathering phase. Defaults to [`DEFAULT_FETCH_CONCURRENCY`] (10).
    /// Larger values reduce wall-clock latency when a search returns many
    /// hits, at the cost of more in-flight HTTP connections and memory.
    /// Override per-run with the `--fetch-concurrency N` CLI flag.
    pub fetch_concurrency: usize,
    /// Maximum wall-clock time in seconds for a single page fetch. Pages that
    /// take longer are treated as a fetch failure so a slow URL cannot stall the
    /// whole gather pass. Defaults to 30 seconds.
    pub fetch_timeout_secs: u64,
    /// `--use-low-relevance`: when `true`, the web-gathering phase keeps
    /// every fetched page regardless of its query-match relevance score,
    /// disabling the default filter that discards "Low"/"Very low" sources.
    pub use_low_relevance: bool,
    /// `--papers`: when `true`, the web-gathering phase includes hits from
    /// scholarly search engines (e.g. OpenAlex). Scholarly engines are
    /// excluded by default; the flag opts them back in.
    pub disable_scholarly: bool,
    /// `--ignore-site-rules` - read pages without fetching or applying the
    /// `robots.txt` and `agents.txt` of their sites. Off by default.
    pub ignore_site_rules: bool,
    /// `--use-pdf`: does nothing. PDFs are always read; the setting is kept so
    /// that requests, schedules and checkpoints that have it still work.
    pub use_pdf_web_sources: bool,
    /// Optional wall-clock timeout in seconds for the entire web-gathering
    /// phase (Milestone H-001). When `Some(N)`, the web gather pass is wrapped
    /// in a `tokio::time::timeout`; if it exceeds `N` seconds the phase is
    /// aborted and a diagnostic event is emitted so a slow search/fetch
    /// cannot stall the session. When `None`, no phase-level timeout is
    /// applied (only the per-page [`Self::fetch_timeout_secs`] applies).
    /// Defaults to `Some(DEFAULT_WEB_PHASE_TIMEOUT_SECS)` so a stalled
    /// search backend or OA lookup cannot wedge a run indefinitely.
    pub web_phase_timeout_secs: Option<u64>,
    /// `--max-search-calls N`: hard cap on the number of web-search calls the
    /// whole run may issue (including supervisor/competitive researchers and
    /// retries). When `None`, no cap is applied (historic behaviour). The cap
    /// is shared via `Arc` across every gatherer in the run, and exhausted
    /// budgets degrade the run to its partial results instead of failing.
    pub max_search_calls: Option<usize>,
    /// `--max-queries N`: cap on the number of search queries produced by the
    /// topic-decomposition step. `0` means "unbounded" (subject only to the
    /// decomposer's hard upper bound). Consumed by the adapter when it builds
    /// the query decomposer; a value of `0` resolves to `None`.
    pub max_queries: usize,
    /// Most pages read per search query; `None` reads every relevant hit.
    /// Set by a shallow report (see [`crate::recipe::report_plan`]).
    pub pages_per_query: Option<usize>,
    /// `--age <span>`: reject web sources published longer ago than this span
    /// (`30d`, `6m`, `2y`). When `Some`, a web source with no publication date
    /// is rejected as well. When `None` (the default) publication age is not
    /// filtered and undated sources are kept.
    pub max_age: Option<crate::source_age::AgeSpan>,
    /// `--site` / `--exclude-site` / `--prefer-sites`: the site filter applied
    /// to every search hit. The default (empty) filter admits every site.
    pub domain_filter: crate::domain_filter::DomainFilter,
}

/// Default wall-clock budget for the entire web-gathering phase
/// ([`WebConfig::web_phase_timeout_secs`]). 180 seconds gives the web phase
/// room to gather a fuller source set by default: when the budget elapses the
/// gatherer stops issuing new searches and fetches and returns everything
/// captured so far, so the run proceeds to analysis/synthesis with the
/// partial source set. Override per run with `--web-time N`
/// (`--web-phase-timeout-secs N`), or disable with `--web-time 0`.
pub const DEFAULT_WEB_PHASE_TIMEOUT_SECS: u64 = 180;

/// Local/spec gathering knobs for a research session.
#[derive(Debug, Clone)]
pub struct LocalConfig {
    /// Maximum in-project local sources to capture. `0` (the default) derives
    /// the budget from the selected depth (`SessionConfig::effective_local_budget`);
    /// an explicit `--max-local-sources` always wins.
    pub max_local_sources: usize,
    /// When `true`, skip the local-file scanning phase entirely.
    pub disable_local: bool,
    /// When `true`, skip the prior-spec cross-reference phase entirely.
    pub disable_specs: bool,
    /// Maximum number of concurrent candidate scoring/spec-scan tasks during
    /// the local-gathering phase. Defaults to
    /// `codemason_research::local_gatherer::DEFAULT_LOCAL_CONCURRENCY` (8).
    /// Larger values reduce wall-clock latency on large projects at the cost
    /// of more in-flight file handles; smaller values are gentler on the
    /// filesystem.
    pub local_concurrency: usize,
    /// Optional wall-clock timeout in seconds for the entire local-gathering
    /// phase (Milestone H-001). When `Some(N)`, the local gather pass is
    /// wrapped in a `tokio::time::timeout`; if it exceeds `N` seconds the
    /// phase is aborted and a diagnostic event is emitted so a slow filesystem
    /// scan cannot stall the session. When `None`, no phase-level timeout is
    /// applied. Defaults to `None`.
    pub local_phase_timeout_secs: Option<u64>,
}

/// Analysis and synthesis knobs for a research session.
#[derive(Debug, Clone)]
pub struct AnalysisConfig {
    /// Depth preset selected via `--depth`. When `None`, the engine behaves as
    /// `Depth::Standard` for budget purposes and remains single-pass.
    pub depth: Option<Depth>,
    /// Iteration override selected via `--iterations`. When `None`, the depth
    /// preset controls iteration count; the iterative branch is only taken
    /// when this is `Some` or depth is `Deep`.
    pub iterations: Option<u32>,
    /// Maximum number of sources to send to the LLM synthesis engine
    /// (Milestone E-003). When the total corpus exceeds this cap, the
    /// highest-relevance sources are selected and the rest are dropped before
    /// synthesis. When `None`, no cap is applied and all gathered sources are
    /// sent. `--use-low-relevance` still controls whether low-relevance
    /// sources are eligible: when `use_low_relevance` is `false`, low/very-low
    /// sources are already filtered by the web gatherer; when `true`, they
    /// remain in the pool and may be selected by the cap if their relevance
    /// rank is high enough relative to the corpus.
    pub max_synthesis_sources: Option<usize>,
    /// Optional `--summarization-model <provider:model>` override. When
    /// `Some`, the web gatherer summarizes each fetched page with this model
    /// before synthesis and before storing the source in the vault (FR-002,
    /// FR-010). When `None`, the configured default model is used.
    pub summarization_model: Option<String>,
    /// Polarity dimensions for the contradiction-graph builder
    /// (Milestone FUNC-ANL-02). When `None`, the default medical/tech
    /// dimensions are used. When `Some`, the supplied dimensions override the
    /// defaults, enabling contradiction detection for non-medical topics.
    pub contradiction: Option<crate::contradiction::ContradictionConfig>,
    /// Maximum number of concept sections retained in the report's
    /// `## Concepts` block (`--max-concepts`, FR-001..FR-008). Defaults to
    /// [`crate::limits::DEFAULT_MAX_CONCEPTS`] (5). A value of `0` means
    /// "unbounded" and applies no truncation (FR-016).
    pub max_concepts: usize,
    /// Maximum number of findings retained in the report's `## Findings`
    /// block (`--max-findings`, FR-001..FR-008). Defaults to
    /// [`crate::limits::DEFAULT_MAX_FINDINGS`] (20). A value of `0` means
    /// "unbounded" and applies no truncation (FR-016).
    pub max_findings: usize,
}

impl Default for AnalysisConfig {
    /// Built-in analysis defaults, using the shared output limits so both
    /// findings and concepts default to the same caps as a caller that sets
    /// neither flag (FR-002, FR-014).
    fn default() -> Self {
        Self {
            depth: None,
            iterations: None,
            max_synthesis_sources: None,
            summarization_model: None,
            contradiction: None,
            max_concepts: crate::limits::DEFAULT_MAX_CONCEPTS,
            max_findings: crate::limits::DEFAULT_MAX_FINDINGS,
        }
    }
}

/// Resilience, retry, and open-access recovery knobs.
#[derive(Debug, Clone)]
pub struct ResilienceConfig {
    /// Maximum number of retry attempts for a failed sub-query search
    /// (Milestone H-002). Retries use exponential backoff with a base delay of
    /// [`Self::search_retry_base_delay_ms`]. Defaults to
    /// [`crate::web_gatherer::DEFAULT_SEARCH_MAX_RETRIES`] (2). `0` disables
    /// retries entirely.
    pub search_max_retries: u32,
    /// Base delay in milliseconds for the first search-retry backoff
    /// (Milestone H-002). Subsequent retries double this value. Defaults to
    /// [`crate::web_gatherer::DEFAULT_SEARCH_RETRY_BASE_DELAY_MS`] (200 ms).
    pub search_retry_base_delay_ms: u64,
    /// Enable open-access recovery via Unpaywall and Europe PMC for short
    /// scholarly sources (FR-010). Defaults to `false`; T-018 will wire
    /// this from `codemason.json` and CLI flags.
    pub open_access_recovery: bool,
    /// Contact email required by Unpaywall's terms of service (FR-012).
    pub contact_email: Option<String>,
    /// Minimum full-text length (in characters) that triggers OA recovery.
    pub oa_min_full_text_chars: usize,
}

/// Engine selection for a research session.
#[derive(Debug, Clone)]
pub struct RunEngineConfig {
    /// `--tier` research tier (FR-001). Defaults to [`Tier::Full`].
    pub tier: Tier,
    /// `--mode` research execution strategy (FR-001, FR-009 of
    /// specs/opendeepresearch). Defaults to [`ResearchMode::Tiered`].
    pub mode: ResearchMode,
    /// `--chapter-count` (FR-013): how many chapters the dissertation tier's
    /// `chapter_partition` step splits the topic into. Other tiers ignore it.
    pub chapter_count: usize,
    /// `research.supervisor.max_concurrent_research_units` - maximum parallel
    /// researcher agents in supervisor/competitive modes (FR-012).
    pub max_concurrent_research_units: usize,
}

/// Configuration for supervisor/competitive multi-agent modes.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct SupervisorConfig {
    /// Maximum number of researcher agents that may run concurrently.
    pub max_concurrent_research_units: usize,
}

impl Default for SupervisorConfig {
    fn default() -> Self {
        Self {
            max_concurrent_research_units: crate::supervisor::DEFAULT_MAX_CONCURRENT_RESEARCH_UNITS,
        }
    }
}

/// Per-phase model selection for a research session.
///
/// Each field overrides the default model for a specific phase of the
/// research pipeline (FR-013 of specs/opendeepresearch). When a field is
/// `None`, the pipeline falls back to the configured default model.
#[derive(Debug, Clone, Default)]
pub struct ModelConfig {
    /// Model used by research agents / sub-topic workers.
    pub research_model: Option<String>,
    /// Model used to compress or summarize intermediate findings.
    pub compression_model: Option<String>,
    /// Model used to write the final report.
    pub final_report_model: Option<String>,
}

impl SessionConfig {
    /// Resolve the effective [`EngineConfig`] from depth + iterations.
    #[must_use]
    pub fn engine_config(&self) -> EngineConfig {
        let depth = self.analysis.depth.unwrap_or(Depth::Standard);
        depth.engine_config(self.analysis.iterations, depth == Depth::Deep)
    }

    /// How many rounds of searches the iterative engine may run, or `None` when
    /// the run searches in a single pass: neither `--iterations` nor the deep
    /// depth asks for more than one round.
    #[must_use]
    pub fn search_rounds(&self) -> Option<u32> {
        let iterative =
            self.analysis.iterations.is_some() || self.analysis.depth == Some(Depth::Deep);
        let rounds = self.engine_config().max_iterations;
        (iterative && rounds > 1).then_some(rounds)
    }

    /// Resolve the effective supervisor configuration.
    #[must_use]
    pub fn supervisor_config(&self) -> SupervisorConfig {
        SupervisorConfig {
            max_concurrent_research_units: self.engine.max_concurrent_research_units.max(1),
        }
    }

    /// Maximum web sources to capture for the selected depth/iteration combo.
    #[must_use]
    pub fn budget_web_results(&self) -> usize {
        let cfg = self.engine_config();
        (cfg.max_sources_per_question * 3).max(3)
    }

    /// Effective web-source budget for gather passes: an explicit
    /// `--max-web-results` (`max_web_results > 0`) always wins; otherwise the
    /// budget is derived from the selected depth via [`Self::budget_web_results`]
    /// so `--depth shallow` genuinely bounds web volume instead of every
    /// preset collapsing into the 500-source default.
    #[must_use]
    pub fn effective_web_budget(&self) -> usize {
        if self.web.max_web_results > 0 {
            self.web.max_web_results
        } else {
            self.budget_web_results()
        }
    }

    /// Maximum local sources to capture for the selected depth.
    #[must_use]
    pub fn budget_local_sources(&self) -> usize {
        match self.analysis.depth.unwrap_or(Depth::Standard) {
            Depth::Shallow => 5,
            Depth::Standard => 10,
            Depth::Deep => 20,
        }
    }

    /// Effective local-source budget for a gather pass: an explicit
    /// `--max-local-sources` (`max_local_sources > 0`) always wins; otherwise
    /// the budget is derived from the selected depth via
    /// [`Self::budget_local_sources`] (mirroring [`Self::effective_web_budget`]).
    #[must_use]
    pub fn effective_local_budget(&self) -> usize {
        if self.local.max_local_sources > 0 {
            self.local.max_local_sources
        } else {
            self.budget_local_sources()
        }
    }
}

impl Default for OutputConfig {
    fn default() -> Self {
        Self {
            template: None,
            output_format: OutputFormat::Report,
            url_cloak: false,
        }
    }
}

impl Default for WebConfig {
    fn default() -> Self {
        Self {
            // 0 = derive the effective budget from the selected depth (see
            // `SessionConfig::effective_web_budget`) so `--depth` bounds
            // web volume by default; an explicit `--max-web-results` always
            // overrides.
            max_web_results: 0,
            fetch_concurrency: DEFAULT_FETCH_CONCURRENCY,
            fetch_timeout_secs: 30,
            use_low_relevance: false,
            disable_scholarly: false,
            ignore_site_rules: false,
            use_pdf_web_sources: false,
            web_phase_timeout_secs: Some(DEFAULT_WEB_PHASE_TIMEOUT_SECS),
            max_search_calls: None,
            max_queries: crate::web_gatherer::DEFAULT_MAX_QUERIES,
            pages_per_query: None,
            max_age: None,
            domain_filter: crate::domain_filter::DomainFilter::default(),
        }
    }
}

impl Default for LocalConfig {
    fn default() -> Self {
        Self {
            // 0 = derive the effective budget from the selected depth (see
            // `SessionConfig::effective_local_budget`); an explicit
            // `--max-local-sources` always overrides.
            max_local_sources: 0,
            disable_local: false,
            disable_specs: false,
            local_concurrency: crate::local_gatherer::DEFAULT_LOCAL_CONCURRENCY,
            local_phase_timeout_secs: None,
        }
    }
}

impl Default for ResilienceConfig {
    fn default() -> Self {
        Self {
            search_max_retries: crate::web_gatherer::DEFAULT_SEARCH_MAX_RETRIES,
            search_retry_base_delay_ms: crate::web_gatherer::DEFAULT_SEARCH_RETRY_BASE_DELAY_MS,
            open_access_recovery: false,
            contact_email: None,
            oa_min_full_text_chars: crate::open_access::DEFAULT_OA_MIN_FULL_TEXT_CHARS,
        }
    }
}

impl Default for RunEngineConfig {
    fn default() -> Self {
        Self {
            tier: Tier::Full,
            mode: ResearchMode::Tiered,
            chapter_count: crate::chapter::DEFAULT_CHAPTER_COUNT,
            max_concurrent_research_units: crate::supervisor::DEFAULT_MAX_CONCURRENT_RESEARCH_UNITS,
        }
    }
}

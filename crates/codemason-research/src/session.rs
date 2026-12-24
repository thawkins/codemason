//! `ResearchSession` - the gathering orchestration engine.
//!
//! Combines the [`WebGatherer`] (T-014), [`LocalGatherer`] (T-016), and
//! [`LocalGatherer`] cross-referencing (T-018) into a single pass that
//! produces a fully-populated [`ResearchDocument`] ready for
//! [`ResearchManager::write_document`].
//!
//! This is the engine the TUI `/research create` slash command, the CLI
//! `codemason research create` sub-command, and the `POST /research` HTTP
//! endpoint all call (T-019, T-027, T-034, T-036).

use crate::analysis::{AnalysisEngine, AnalysisOutcome, AnalysisResult, LlmAnalysisEngine};
use crate::cite_checker::CitationCheckResult;
use crate::contradiction::ContradictionGraph;
use crate::corpus_critic::GapFetchResult;
use crate::document::{ResearchDocument, mark_in_progress};
use crate::engine::Critic;
use crate::io::ResearchIo;
use crate::item::ResearchItem;
use crate::local_gatherer::LocalGatherer;
use crate::manager::{ReportBefore, ResearchError, ResearchManager, Result};
use crate::patcher::PatchResult;
use crate::planner::Planner;
use crate::readability::{PolishResult, ReadabilityAudit};
use crate::recipe::report::summary_line;
use crate::recipe::run::Card;
use crate::recipe::stages::StageWatch;
use crate::recipe::{RecipeError, RecipeEvent, RecipeGate, RecipeModel, RecipeWork, ResearchKind};
use crate::research_name::ResearchName;
use crate::run_config::{Depth, OutputFormat, ResearchMode};
use crate::run_manifest::RunStep;
use crate::run_request::PROPERTY_FLAG;
use crate::source::Source;
use crate::source_age::AgeWindow;
use crate::source_vault::SourceVault;
use crate::tier_router::{TierRouter, TierRouterObserver, TierRouterToSessionObserver};
use crate::web_gatherer::{
    ExclusionReason, FetchFailureKind, GatherEvent, GatherObserver, RefusedPage, WebGatherer,
};
use chrono::{DateTime, Utc};
use std::path::Path;
#[cfg(test)]
use std::path::PathBuf;
use std::sync::Arc;
use std::time::Instant;
use tracing::info;

/// Forwards [`GatherEvent`]s from the [`WebGatherer`] into [`SessionEvent`]s
/// so the TUI/CLI can display why web sources were not captured.
struct GatherEventForwarder {
    observer: Arc<dyn SessionObserver>,
    /// Whether this pass opens the run's web phase. Gap-fill continues the
    /// phase under the same deadline, so it does not announce it again.
    opens_web_phase: bool,
}

/// Build the width-sweep progress detail: a one-line summary followed by a
/// blank line, a per-engine `considered/captured/excluded` markdown table with
/// the exclusion reasons broken out by column (T-006), and a trailing blank line.
/// The balance `considered == captured + excluded + capped + cancelled` always
/// holds, where `capped` URLs were dropped by the fetch budget; the reason
/// columns always sum back to `excluded`. The `fetch` reason column is
/// additionally broken down by fine-grained fetch-failure cause so the cause of
/// each network-stage drop is visible. `cancelled` counts candidates the
/// phase deadline left unfetched or dropped in flight.
fn format_width_sweep_detail(
    query_count: usize,
    engines: &[String],
    considered: usize,
    captured: usize,
    excluded: usize,
    per_engine: &[crate::web_gatherer::EngineSweepStat],
    excluded_by_reason: &std::collections::BTreeMap<ExclusionReason, usize>,
    failed_by_kind: &std::collections::BTreeMap<FetchFailureKind, usize>,
    capped: usize,
    cancelled: usize,
) -> String {
    let engines = engines.join(", ");
    let mut out = format!(
        "queries={query_count}, engines=[{engines}], considered={considered}, \
         captured={captured}, excluded={excluded}"
    );
    if capped > 0 || cancelled > 0 {
        out.push_str(&format!(", capped={capped}, cancelled={cancelled}"));
    }
    if per_engine.is_empty() {
        return out;
    }
    // Column order for the exclusion-reason breakdown, then the fetch-failure
    // breakdown of the `fetch` column.
    // The `site` column only appears when a site filter dropped something, so
    // a run without `--site` / `--exclude-site` keeps its familiar table.
    let reasons: Vec<ExclusionReason> = ExclusionReason::ALL
        .into_iter()
        .filter(|reason| {
            *reason != ExclusionReason::SiteFiltered
                || excluded_by_reason.get(reason).copied().unwrap_or(0) > 0
        })
        .collect();
    // The same goes for the two columns of pages that site rules closed.
    let kinds: Vec<FetchFailureKind> = FetchFailureKind::ALL
        .into_iter()
        .filter(|kind| {
            !matches!(
                kind,
                FetchFailureKind::SiteRules | FetchFailureKind::SiteRulesUnreadable
            ) || failed_by_kind.contains_key(kind)
        })
        .collect();
    // A GitHub-flavoured markdown table, so the transcript draws it as a table
    // rather than as space-padded columns that only line up in a monospace font.
    // The label column is left-aligned and every count column right-aligned.
    let labels: Vec<&str> = ["engine", "considered", "captured", "excluded"]
        .into_iter()
        .chain(reasons.iter().map(|reason| reason.short_label()))
        .chain(kinds.iter().map(|kind| kind.short_label()))
        .collect();
    let header = format!("| {} |", labels.join(" | "));
    let rule = format!(
        "| --- |{}",
        " ---: |".repeat(labels.len().saturating_sub(1))
    );
    let header = format!("{header}\n{rule}");
    let render_row = |label: &str,
                      considered: usize,
                      captured: usize,
                      counts: &[usize],
                      fail: &[usize]|
     -> String {
        let cells: Vec<String> = [considered, captured, counts.iter().sum::<usize>()]
            .into_iter()
            .chain(counts.iter().copied())
            .chain(fail.iter().copied())
            .map(|count| count.to_string())
            .collect();
        format!("| {label} | {} |", cells.join(" | "))
    };
    // Blank line separating the summary line from the table.
    out.push_str("\n\n");
    out.push_str(&header);
    for stat in per_engine {
        let counts: Vec<usize> = reasons
            .iter()
            .map(|reason| stat.excluded_by_reason.get(reason).copied().unwrap_or(0))
            .collect();
        let fails: Vec<usize> = kinds
            .iter()
            .map(|kind| stat.failed_by_kind.get(kind).copied().unwrap_or(0))
            .collect();
        out.push('\n');
        out.push_str(&render_row(
            &stat.engine,
            stat.considered,
            stat.captured,
            &counts,
            &fails,
        ));
    }
    let totals: Vec<usize> = reasons
        .iter()
        .map(|reason| excluded_by_reason.get(reason).copied().unwrap_or(0))
        .collect();
    // The reason columns must sum back to the authoritative `excluded`; guard
    // the invariant so a future exclusion site that bumps `excluded` without a
    // reason is caught in tests rather than silently mis-reported.
    debug_assert_eq!(
        totals.iter().sum::<usize>(),
        excluded,
        "per-reason exclusion counts must sum to `excluded`"
    );
    let total_fails: Vec<usize> = kinds
        .iter()
        .map(|kind| failed_by_kind.get(kind).copied().unwrap_or(0))
        .collect();
    out.push('\n');
    out.push_str(&render_row(
        "totals",
        considered,
        captured,
        &totals,
        &total_fails,
    ));
    // Blank line separating the table from any trailing diagnostics.
    out.push_str("\n\n");
    if capped > 0 || cancelled > 0 {
        out.push_str(&format!(
            "(unfetched: {capped} fetch-capped, {cancelled} deadline-cancelled)"
        ));
    }
    out
}

impl GatherObserver for GatherEventForwarder {
    fn on_event(&self, event: GatherEvent) {
        match event {
            GatherEvent::SearchFailed { error } => {
                self.observer
                    .on_event(SessionEvent::WebSearchFailed { error });
            }
            GatherEvent::FetchFailed { url, error } => {
                self.observer
                    .on_event(SessionEvent::WebFetchFailed { url, error });
            }
            GatherEvent::PageRefused { url, kind, reason } => {
                self.observer
                    .on_event(SessionEvent::WebPageRefused { url, kind, reason });
            }
            GatherEvent::SourceExcluded { url, reason } => {
                self.observer
                    .on_event(SessionEvent::WebSourceExcluded { url, reason });
            }
            GatherEvent::SearchReturnedNoHits => {
                self.observer.on_event(SessionEvent::WebSearchFailed {
                    error: "web search returned 0 hits".into(),
                });
            }
            GatherEvent::QuerySearched { query } => {
                self.observer
                    .on_event(SessionEvent::WebQuerySearched { query });
            }
            GatherEvent::QueriesDecomposed { queries } => {
                // Forward immediately so the UI can render the decomposed
                // sub-queries as soon as they are generated, before the
                // parallel searches complete.
                self.observer
                    .on_event(SessionEvent::QueriesDecomposed { queries });
            }
            GatherEvent::SourceCaptured {
                url,
                title,
                search_tool,
                search_engine,
                body_preview,
                language,
                oa_recovery,
                media_type,
            } => {
                // Forward inline so the UI shows each successfully retrieved
                // URL as it arrives, rather than only at the end of the
                // gather pass.
                self.observer.on_event(SessionEvent::WebCaptured {
                    url,
                    title,
                    search_tool,
                    search_engine,
                    body_preview,
                    language,
                    oa_recovery,
                    media_type,
                });
            }
            // H-002: retry events are logged so the UI surfaces the
            // transient failure transparently.
            GatherEvent::SearchRetrying {
                query,
                attempt,
                error,
            } => {
                tracing::info!(
                    query = %query,
                    attempt,
                    error = %error,
                    "research: web search retrying (forwarded to UI)"
                );
            }
            GatherEvent::WidthSweepSummary {
                queries,
                engines,
                considered,
                captured,
                excluded,
                per_engine,
                excluded_by_reason,
                failed_by_kind,
                capped,
                cancelled,
            } => {
                let detail = format_width_sweep_detail(
                    queries.len(),
                    &engines,
                    considered,
                    captured,
                    excluded,
                    &per_engine,
                    &excluded_by_reason,
                    &failed_by_kind,
                    capped,
                    cancelled,
                );
                self.observer.on_event(SessionEvent::RunStep {
                    step: crate::run_manifest::RunStep::WidthSweep
                        .as_str()
                        .to_string(),
                    status: crate::run_manifest::StepStatus::InProgress
                        .as_str()
                        .to_string(),
                    detail: Some(detail),
                });
            }
            GatherEvent::VaultSufficient {
                count,
                required,
                tier,
            } => {
                self.observer.on_event(SessionEvent::RunStep {
                    step: "vault_sufficient".to_string(),
                    status: crate::run_manifest::StepStatus::Completed
                        .as_str()
                        .to_string(),
                    detail: Some(format!(
                        "vault has {count} sources (required {required} for {tier} tier); skipping new fetches"
                    )),
                });
            }
            GatherEvent::PhaseStarted { .. } if !self.opens_web_phase => {}
            GatherEvent::PhaseStarted { deadline_secs } => {
                // FR-009: surface the effective web-phase deadline at the
                // start of the gather phase so UI layers can render a live
                // countdown from the stored wall-clock deadline.
                self.observer.on_event(SessionEvent::RunStep {
                    step: "web_phase_start".to_string(),
                    status: crate::run_manifest::StepStatus::InProgress
                        .as_str()
                        .to_string(),
                    detail: Some(format!("web phase deadline: {deadline_secs}s")),
                });
            }
            GatherEvent::PhaseTimedOut {
                deadline_secs,
                captured,
            } => {
                self.observer.on_event(SessionEvent::RunStep {
                    step: "web_deadline".to_string(),
                    status: crate::run_manifest::StepStatus::Skipped.as_str().to_string(),
                    detail: Some(format!(
                        "web phase deadline of {deadline_secs}s reached; proceeding with {captured} captured source(s)"
                    )),
                });
            }
            GatherEvent::SearchBudgetExhausted { used, limit } => {
                let limit_desc =
                    limit.map_or_else(|| "unlimited".to_string(), |l| format!("{l} calls"));
                self.observer.on_event(SessionEvent::RunStep {
                    step: "search_budget".to_string(),
                    status: crate::run_manifest::StepStatus::Skipped.as_str().to_string(),
                    detail: Some(format!(
                        "run search budget of {limit_desc} exhausted after {used}; proceeding with sources gathered so far"
                    )),
                });
            }
            GatherEvent::ProviderCallsSummary { tool_calls } => {
                let detail = if tool_calls.is_empty() {
                    "no search provider calls were issued this run".to_string()
                } else {
                    let per_tool = tool_calls
                        .iter()
                        .map(|(tool, count)| format!("{tool}: {count}"))
                        .collect::<Vec<_>>()
                        .join(", ");
                    let total: usize = tool_calls.iter().map(|(_, c)| c).sum();
                    format!("{total} search request(s) ({per_tool})")
                };
                self.observer.on_event(SessionEvent::RunStep {
                    step: "search_providers".to_string(),
                    status: crate::run_manifest::StepStatus::Completed
                        .as_str()
                        .to_string(),
                    detail: Some(detail),
                });
            }
            GatherEvent::SearchPartiallyFailed {
                failed,
                total,
                error,
            } => {
                // FUNC-030: a partially-failed sweep is not a clean run.
                self.observer.on_event(SessionEvent::RunStep {
                    step: "search_partial_failure".to_string(),
                    status: crate::run_manifest::StepStatus::Skipped
                        .as_str()
                        .to_string(),
                    detail: Some(format!(
                        "{failed} of {total} sub-query searches failed; coverage is incomplete (last error: {error})"
                    )),
                });
            }
            GatherEvent::VaultStoreFailed { url, error } => {
                // FUNC-030: the source is captured but not persisted; surface
                // the divergence instead of counting it silently.
                self.observer.on_event(SessionEvent::RunStep {
                    step: "vault_store_failed".to_string(),
                    status: crate::run_manifest::StepStatus::Skipped
                        .as_str()
                        .to_string(),
                    detail: Some(format!(
                        "failed to persist source to vault ({url}): {error}"
                    )),
                });
            }
        }
    }
}

/// Orchestrates a single research session.
///
/// `ResearchSession` is cheap to clone (internally `Arc`s) so the TUI, CLI,
/// and HTTP layer can hold one instance per request and call
/// [`ResearchSession::run`] concurrently.
#[derive(Clone)]
pub struct ResearchSession {
    manager: ResearchManager,
    web: Option<WebGatherer>,
    local: Option<LocalGatherer>,
    analysis: Arc<dyn AnalysisEngine>,
    planner: Option<Arc<dyn Planner>>,
    critic: Option<Arc<dyn Critic>>,
    /// Optional JSONL run log shared with the web gatherer. Used to persist
    /// synthesis and post-processing events in addition to web URL outcomes.
    gather_log: Option<Arc<std::sync::Mutex<crate::gather_log::GatherLog>>>,
    /// Model used for the analysis, persisted into the `RESEARCH.md`
    /// frontmatter as `Model:` (e.g. `anthropic/claude-sonnet-4`).
    model: Option<String>,
    /// Optional LLM summarizer used to derive a concise topic and clean title
    /// from a `--from-url` page body or `--from-file` document body. When
    /// absent, the session falls back to the local heuristics
    /// (`derive_topic_from_url_body`) that scrapes the first substantive
    /// sentence of the cleaned body.
    summarizer: Option<Arc<LlmAnalysisEngine>>,
    /// Optional LLM engine used by the `/research create` pipeline to extract
    /// the cross-source concept list rendered as the `## Concepts` section
    /// directly above `## Findings` in `RESEARCH.md`. When absent (or when the
    /// extraction call fails), the section is omitted from the document.
    concepts_engine: Option<Arc<LlmAnalysisEngine>>,
    /// Optional provider registry used to construct phase-specific models
    /// (e.g. the page summarizer) without coupling the session to one
    /// global model (FR-013, T-013).
    provider_registry: Option<Arc<codemason_llm::provider::ProviderRegistry>>,
    /// Builds the engine for a per-phase model override
    /// (`research.models.*`, FR-013). When absent, every phase uses
    /// `analysis`.
    engine_factory: Option<AnalysisEngineFactory>,
    /// Stops [`Self::run`] when cancelled (R-20).
    cancel: Option<crate::cancel::RunCancel>,
    /// Reviews the search plan of a `--review-plan` run (gap G5).
    plan_gate: Option<Arc<dyn crate::plan_review::PlanGate>>,
    /// The start time every run takes instead of the clock's.
    run_start: Option<DateTime<Utc>>,
    /// The model comparison and tracker runs ask.
    recipe_model: Option<Arc<dyn crate::ask::AskModel>>,
    /// Reviews the plan of a comparison or tracker run.
    recipe_gate: Option<Arc<dyn RecipeGate>>,
}

/// Split a model reference into `(provider_id, model_id)`.
///
/// Accepts the documented `provider:model` form and `provider/model`, split
/// at the earliest `/` or `:`, so the model id keeps any later separator:
/// `ollama/phi4:latest` keeps its tag and `openrouter:anthropic/claude-sonnet-4`
/// keeps its namespace. Returns `None` when either part is empty or there is
/// no separator.
#[must_use]
pub fn parse_model_ref(model: &str) -> Option<(&str, &str)> {
    let idx = model.find(['/', ':'])?;
    let (provider, model_id) = (&model[..idx], &model[idx + 1..]);
    (!provider.is_empty() && !model_id.is_empty()).then_some((provider, model_id))
}

/// Builds an [`AnalysisEngine`] for a `(provider_id, model_id)` pair.
///
/// The caller (the agent adapter) owns credential and base-URL resolution, so
/// the session asks it for a phase engine instead of building one itself.
pub type AnalysisEngineFactory = Arc<dyn Fn(&str, &str) -> Arc<dyn AnalysisEngine> + Send + Sync>;

impl std::fmt::Debug for ResearchSession {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("ResearchSession")
            .field("research_root", &self.manager.root())
            .field("has_web", &self.web.is_some())
            .field("has_local", &self.local.is_some())
            .field("has_analysis", &!self.analysis_is_noop())
            .finish()
    }
}

/// Map the engine-side [`AnalysisOutcome`] into the user-facing
/// `SynthesizeOutcome` emitted in the `SynthesizeResult` session event.
fn map_analysis_outcome(outcome: AnalysisOutcome) -> SynthesizeOutcome {
    match outcome {
        AnalysisOutcome::Llm | AnalysisOutcome::LlmTruncated => SynthesizeOutcome::Llm,
        AnalysisOutcome::FallbackEmpty => SynthesizeOutcome::FallbackEmpty,
        AnalysisOutcome::FallbackError => SynthesizeOutcome::FallbackError,
    }
}

/// The run-visible note for a synthesis whose answer was cut short, if any.
fn truncation_detail(outcome: AnalysisOutcome) -> Option<String> {
    (outcome == AnalysisOutcome::LlmTruncated).then(|| {
        "the model's answer stopped at its output-token limit; \
         later report sections may be missing"
            .to_string()
    })
}

impl ResearchSession {
    /// Returns `true` when the wired-in [`AnalysisEngine`] is the
    /// [`crate::analysis::NoopAnalysisEngine`] (no LLM analysis available).
    ///
    /// We compare `TypeId::of` of the concrete struct against the type-id
    /// of the value behind the trait object. The standard `Any::type_id`
    /// trick does not work here because `Any::type_id` on a trait object
    /// returns the *trait object's* `TypeId`, which is the same regardless
    /// of the underlying concrete type.
    fn analysis_is_noop(&self) -> bool {
        // `Arc<dyn AnalysisEngine>::as_ref()` gives `&dyn AnalysisEngine`,
        // which we can't directly query for its underlying type. So we use
        // a small discriminator that the constructors attach via a marker
        // method on the trait. `NoopAnalysisEngine` overrides it to return
        // `true`; every other implementation returns `false`.
        self.analysis.is_noop_marker()
    }

    /// Build a session over the given on-disk manager. Both web and local
    /// gatherers are optional; a session with neither is effectively a no-op
    /// (FR-006 graceful degradation).
    pub fn new(
        manager: ResearchManager,
        web: Option<WebGatherer>,
        local: Option<LocalGatherer>,
        analysis: Arc<dyn AnalysisEngine>,
    ) -> Self {
        Self {
            manager,
            web,
            local,
            analysis,
            planner: None,
            critic: None,
            gather_log: None,
            model: None,
            summarizer: None,
            concepts_engine: None,
            provider_registry: None,
            engine_factory: None,
            cancel: None,
            plan_gate: None,
            run_start: None,
            recipe_model: None,
            recipe_gate: None,
        }
    }

    /// Count `--age` back from `now` rather than from the clock, so a test
    /// does not depend on the day it runs.
    #[doc(hidden)]
    #[must_use]
    pub fn with_run_start(mut self, now: DateTime<Utc>) -> Self {
        self.run_start = Some(now);
        self
    }

    /// Let `gate` review the search plan of a run whose configuration sets
    /// `review_plan` (gap G5).
    #[must_use]
    pub fn with_plan_gate(mut self, gate: Arc<dyn crate::plan_review::PlanGate>) -> Self {
        self.plan_gate = Some(gate);
        self
    }

    /// Let comparison and tracker runs ask `model`. Report runs do not use
    /// it: they have their analysis engine.
    ///
    /// Its replies hold a page of items as JSON, so it must allow long ones
    /// (the agent adapter gives it 8,192 output tokens).
    #[must_use]
    pub fn with_recipe_model(mut self, model: Arc<dyn crate::ask::AskModel>) -> Self {
        self.recipe_model = Some(model);
        self
    }

    /// Let `gate` review the plan of a comparison or tracker run. Without one
    /// such a run does not pause.
    #[must_use]
    pub fn with_recipe_gate(mut self, gate: Arc<dyn RecipeGate>) -> Self {
        self.recipe_gate = Some(gate);
        self
    }

    /// Let `cancel` stop this session's runs (R-20).
    ///
    /// A cancelled run returns [`ResearchError::Cancelled`] and puts the item
    /// back to the status it had before the run; sources already written stay
    /// on disk.
    #[must_use]
    pub fn with_cancel(mut self, cancel: crate::cancel::RunCancel) -> Self {
        self.cancel = Some(cancel);
        self
    }

    /// Record the model used for the analysis so it can be written into the
    /// `RESEARCH.md` frontmatter as `Model:`.
    #[must_use]
    pub fn with_model(mut self, model: impl Into<String>) -> Self {
        self.model = Some(model.into());
        self
    }

    /// Attach an LLM summarizer used by the `--from-url` / `--from-file`
    /// pre-steps to derive a concise topic and clean title from the fetched
    /// or extracted body. When unset, those steps fall back to the local
    /// heuristic (`derive_topic_from_url_body`) so behaviour degrades
    /// gracefully without an LLM.
    #[must_use]
    pub fn with_summarizer(mut self, summarizer: Arc<LlmAnalysisEngine>) -> Self {
        self.summarizer = Some(summarizer);
        self
    }
    /// Attach an LLM engine used by the `/research create` pipeline to extract
    /// the cross-source concept list rendered as the `## Concepts` section in
    /// `RESEARCH.md` (spec researchcluster). Callers typically pass the same
    /// [`LlmAnalysisEngine`] Arc wired for synthesis. When unset, the session
    /// skips the concept-extraction step entirely and `RESEARCH.md` renders
    /// without a `## Concepts` section.
    #[must_use]
    pub fn with_concepts_engine(mut self, engine: Arc<LlmAnalysisEngine>) -> Self {
        self.concepts_engine = Some(engine);
        self
    }

    /// Attach the provider registry so the session can build phase-specific
    /// engines (e.g. the page summarizer) from per-phase model overrides
    /// (FR-013, T-013).
    #[must_use]
    pub fn with_provider_registry(
        mut self,
        registry: Arc<codemason_llm::provider::ProviderRegistry>,
    ) -> Self {
        self.provider_registry = Some(registry);
        self
    }

    /// Attach the factory that builds engines for per-phase model overrides
    /// (`research_model`, `compression_model`, `final_report_model`; FR-013).
    #[must_use]
    pub fn with_analysis_engine_factory(mut self, factory: AnalysisEngineFactory) -> Self {
        self.engine_factory = Some(factory);
        self
    }

    /// The engine for a phase whose model override is `model`, written
    /// `provider:model` (the documented flag form) or `provider/model`.
    ///
    /// Falls back to `fallback` when no override is set, no factory is
    /// attached, or the override names no provider.
    fn phase_engine(
        &self,
        model: Option<&str>,
        fallback: &Arc<dyn AnalysisEngine>,
    ) -> Arc<dyn AnalysisEngine> {
        self.phase_override(model)
            .map_or_else(|| fallback.clone(), |(engine, _)| engine)
    }

    /// The final-report engine and the `provider/model` label to record for
    /// it: the `final_report_model` override when it resolves, else the run's
    /// engine and model.
    fn final_report_engine(
        &self,
        final_report_model: Option<&str>,
    ) -> (Arc<dyn AnalysisEngine>, Option<String>) {
        self.phase_override(final_report_model).map_or_else(
            || (self.analysis.clone(), self.model.clone()),
            |(engine, label)| (engine, Some(label)),
        )
    }

    /// Build the engine for a model override, with its `provider/model`
    /// label. `None` when no override is set, no factory is attached, or the
    /// override names no provider (logged).
    fn phase_override(&self, model: Option<&str>) -> Option<(Arc<dyn AnalysisEngine>, String)> {
        let (Some(model), Some(factory)) = (model, self.engine_factory.as_ref()) else {
            return None;
        };
        match parse_model_ref(model) {
            Some((provider, model_id)) => Some((
                factory(provider, model_id),
                format!("{provider}/{model_id}"),
            )),
            None => {
                tracing::warn!(
                    model,
                    "research: phase model override is not `provider:model`; using the run model"
                );
                None
            }
        }
    }
}

/// Inputs to [`ResearchSession::assemble_and_write`].
///
/// Grouped into a struct so the finalize call site stays readable and so new
/// document options do not keep lengthening the parameter list.
pub(crate) struct AssembleInput<'a> {
    /// URL-safe research item name (for the manager's run bookkeeping).
    pub name_str: &'a str,
    /// Parsed research name.
    pub name: &'a ResearchName,
    /// Human-readable title.
    pub title: &'a str,
    /// Research topic.
    pub topic: &'a str,
    /// Base item carrying frontmatter; cloned and augmented before writing.
    pub item: &'a ResearchItem,
    /// Merged sources to reference.
    pub sources: Vec<Source>,
    /// Synthesis result, completed with deterministic fallbacks when empty.
    pub analysis: AnalysisResult,
    /// Provenance of the synthesis result.
    pub synth_outcome: SynthesizeOutcome,
    /// Optional research brief.
    pub brief: Option<&'a str>,
    /// Decomposed web queries.
    pub queries: Vec<String>,
    /// The run's `--age` window, stated in the report.
    pub time_span: Option<AgeWindow>,
    /// Output format for the assembled document.
    pub output_format: OutputFormat,
    /// Optional pre-rendered comparison table.
    pub comparison_table: Option<String>,
    /// Whether to emit the self-evaluation scorecard.
    pub evaluate: bool,
    /// Recorded invocation for frontmatter replay.
    pub invocation: Option<String>,
    /// Whether to defang web source URLs in the output.
    pub url_cloak: bool,
    /// `provider/model` recorded as the report's `Model:` (the final-report
    /// engine's model).
    pub model_label: Option<String>,
    /// Concept section, already extracted alongside synthesis.
    pub concepts_section: Option<String>,
    /// Rendered FR-020 template body, when a template is configured.
    pub template_body: Option<String>,
    /// Whether the run had open-access recovery enabled (persisted on the
    /// item so a later `/research update` replays the same policy).
    pub open_access_recovery: bool,
    /// Finding-list cap.
    pub max_findings: usize,
    /// Progress observer.
    pub observer: Arc<dyn SessionObserver>,
}

impl ResearchSession {
    /// The model of a comparison or tracker run that reports to `observer`;
    /// its asks end when this session's run is cancelled.
    ///
    /// Call it once per run and clone the result: the clones share the "now"
    /// line.
    ///
    /// # Errors
    /// [`RecipeError::NoModel`] when the session has none.
    pub fn recipe_model(
        &self,
        observer: Arc<dyn SessionObserver>,
    ) -> std::result::Result<RecipeModel, RecipeError> {
        let model = self.recipe_model.clone().ok_or(RecipeError::NoModel)?;
        let cancel = self.cancel.clone().unwrap_or_default();
        Ok(RecipeModel::new(model, observer, cancel))
    }

    /// Access the optional plan reviewer of comparison and tracker runs.
    #[must_use]
    pub fn recipe_gate(&self) -> Option<Arc<dyn RecipeGate>> {
        self.recipe_gate.clone()
    }

    /// Access the optional web gatherer.
    #[must_use]
    pub fn web(&self) -> Option<WebGatherer> {
        self.web.clone()
    }

    /// Access the optional local gatherer.
    #[must_use]
    pub fn local(&self) -> Option<LocalGatherer> {
        self.local.clone()
    }

    /// Access the analysis engine.
    #[must_use]
    pub fn analysis(&self) -> Arc<dyn AnalysisEngine> {
        self.analysis.clone()
    }

    /// Access the optional planner.
    #[must_use]
    pub fn planner(&self) -> Option<Arc<dyn Planner>> {
        self.planner.clone()
    }

    /// Access the configured planner, falling back to the heuristic default
    /// when none was wired. Five call sites previously repeated this
    /// `unwrap_or_else` chain inline.
    fn planner_or_default(&self) -> Arc<dyn Planner> {
        self.planner
            .clone()
            .unwrap_or_else(|| Arc::new(crate::planner::HeuristicPlanner::new()))
    }

    /// Access the optional critic.
    #[must_use]
    pub fn critic(&self) -> Option<Arc<dyn Critic>> {
        self.critic.clone()
    }

    /// Access the configured critic, falling back to the simple default when
    /// none was wired.
    fn critic_or_default(&self) -> Arc<dyn Critic> {
        self.critic
            .clone()
            .unwrap_or_else(|| Arc::new(crate::engine::SimpleCritic))
    }

    /// Access the research manager.
    #[must_use]
    pub fn manager(&self) -> &ResearchManager {
        &self.manager
    }

    /// Access the configured model name.
    #[must_use]
    pub fn model(&self) -> Option<&str> {
        self.model.as_deref()
    }

    /// Access the optional provider registry.
    #[must_use]
    pub fn provider_registry(&self) -> Option<Arc<codemason_llm::provider::ProviderRegistry>> {
        self.provider_registry.clone()
    }

    /// Access the optional concepts engine.
    #[must_use]
    pub fn concepts_engine(&self) -> Option<Arc<LlmAnalysisEngine>> {
        self.concepts_engine.clone()
    }

    /// Build the page-summarizer engine for a run.
    ///
    /// An explicit `summarization_model` override is resolved through the
    /// engine factory, which owns the per-provider credential and base-URL
    /// resolution (FR-013): its own provider's endpoint receives its own key,
    /// never the run model's. With no override, the run model's engine is
    /// built from `self.summarizer` (whose key and base URL were resolved for
    /// the active model's provider).
    ///
    /// # Returns
    /// The engine, or `None` when no model can be resolved (page
    /// summarization is then skipped).
    fn page_summarizer_engine(
        &self,
        registry: &Arc<codemason_llm::provider::ProviderRegistry>,
        config: &SessionConfig,
    ) -> Option<Arc<dyn crate::analysis::AnalysisEngine>> {
        if let Some((provider_id, model_id)) = config
            .analysis
            .summarization_model
            .as_deref()
            .and_then(parse_model_ref)
        {
            let Some(factory) = self.engine_factory.as_ref() else {
                tracing::warn!(
                    provider_id,
                    model_id,
                    "research: summarization model override needs an engine factory; page summarization disabled"
                );
                return None;
            };
            return Some(factory(provider_id, model_id));
        }
        let (provider_id, model_id) = self.model.as_deref().and_then(parse_model_ref)?;
        let api_key = self
            .summarizer
            .as_ref()
            .and_then(|s| s.api_key().map(|k| k.to_string()));
        let base_url = self
            .summarizer
            .as_ref()
            .and_then(|s| s.base_url().map(|k| k.to_string()));
        Some(Arc::new(
            crate::analysis::LlmAnalysisEngine::new(registry.clone(), provider_id, model_id)
                .with_api_key(api_key)
                .with_base_url(base_url),
        ))
    }

    /// Access the optional run-scoped per-provider search-request counter.
    /// Cloning the `Arc` shares the same totals; attach it back via
    /// [`WebGatherer::with_provider_stats`] so every gather pass in the run
    /// contributes to one aggregate view.
    #[must_use]
    pub fn provider_stats(&self) -> Option<Arc<crate::provider_stats::ProviderCallStats>> {
        self.web.as_ref().and_then(WebGatherer::provider_stats)
    }

    pub(crate) async fn assemble_and_write(&self, input: AssembleInput<'_>) -> Result<RunOutcome> {
        let AssembleInput {
            name_str,
            name,
            title,
            topic,
            item,
            sources,
            mut analysis,
            synth_outcome,
            brief,
            queries,
            output_format,
            comparison_table,
            evaluate,
            invocation,
            url_cloak,
            concepts_section,
            template_body,
            open_access_recovery,
            max_findings,
            observer,
            model_label,
            time_span,
        } = input;
        let llm_produced = synth_outcome == SynthesizeOutcome::Llm;
        if analysis.summary.is_empty() {
            analysis.summary = crate::session::fallback::default_summary(&sources, topic);
        }
        if analysis.findings.is_empty() {
            analysis.findings = crate::session::fallback::default_findings(&sources, topic);
        }
        if analysis.cross_references.is_empty() {
            analysis.cross_references = crate::session::fallback::cross_references_from(&sources);
        }
        if analysis.open_questions.is_empty() && !llm_produced {
            analysis.open_questions =
                crate::session::fallback::default_open_questions(&sources, topic);
        }
        if analysis.top_implications.is_empty() && !llm_produced {
            analysis.top_implications =
                crate::session::fallback::default_top_implications(&analysis.findings, topic);
        }

        // -- Finding cap (spec researchmax; FR-003, FR-010, FR-020, FR-022) --
        // Order the findings by reverse relevance and truncate to the effective
        // limit before the document is assembled, so the retained count and
        // `Finding N` numbering are contiguous and stable across modes.
        analysis.findings =
            crate::analysis::cap_findings_to_limit(analysis.findings, max_findings, &sources);

        // This path does not look for contradictions.
        let support = self
            .support_inputs(&observer, &sources, &analysis.findings, None)
            .await?;

        let mut item_with_sources = item.clone();
        item_with_sources.set_queries(queries.clone());
        if let Some(model) = model_label {
            item_with_sources.model = Some(model);
        }
        // Populate the References Index inputs: without this the supervisor
        // path ships `sources: 0` frontmatter and a "No sources captured"
        // table even when researchers captured evidence.
        for s in &sources {
            item_with_sources.add_source(s.clone());
        }
        if output_format != OutputFormat::Report {
            item_with_sources.output_format = Some(output_format.as_str().to_string());
        }
        item_with_sources.url_cloak = url_cloak;
        item_with_sources.open_access_recovery = open_access_recovery;
        item_with_sources.invocation = invocation.or_else(|| item.invocation.clone());

        // -- Self-Evaluation Scorecard (FR-008 / T-015) -----------------------
        // Heuristically score the assembled report and either emit the scorecard
        // as a synthesis event and embed it in the document, or leave it `None`
        // when evaluation is disabled.
        let evaluation_scorecard = Self::evaluate_document(
            evaluate,
            &observer,
            topic,
            brief,
            &analysis.summary,
            &analysis.findings,
            &sources,
            &output_format,
        );

        let mut doc = ResearchDocument {
            refused_pages: self.refused_pages(),
            web_notes: self.web_notes(),
            item: item_with_sources,
            summary: analysis.summary,
            findings: analysis.findings,
            top_implications: analysis.top_implications,
            cross_references: analysis.cross_references,
            open_questions: analysis.open_questions,
            contradiction_graph: None,
            loci: None,
            depth_investigation: None,
            evidence_digest: None,
            triple_draft: None,
            cross_locus_reconcile: None,
            source_tensions: None,
            synthesis_audit: None,
            corpus_critic: None,
            gap_fetch: None,
            surgical_patch: None,
            cite_check: None,
            polish: None,
            readability_audit: None,
            concepts: concepts_section,
            template_body,
            brief: brief.map(String::from),
            decomposed_queries: queries,
            output_format,
            comparison_table,
            evaluation_scorecard,
            provider_stats: None,
            time_span: time_span.map(|window| window.describe()),
            support,
        };

        let final_title = if llm_produced && !doc.summary.trim().is_empty() {
            self.derive_report_title(
                topic,
                &doc.summary,
                crate::item::truncate_title(&doc.summary),
                &observer,
            )
            .await
        } else {
            title.to_string()
        };
        doc.item.set_title(&final_title);

        // -- Per-provider search-request summary ----------------------------
        // Report how many search requests each provider received across the
        // whole run (default pipeline, tiered iterations, and every
        // supervisor/competitive researcher combined) and embed the table in
        // the assembled document.
        let provider_tool_calls = self.report_provider_stats(&observer);
        let provider_stats_md =
            crate::document::render_provider_stats_summary(&provider_tool_calls);
        let provider_stats = if provider_stats_md.is_empty() {
            None
        } else {
            Some(provider_stats_md)
        };
        doc.provider_stats = provider_stats;

        let assembled = self.manager.write_document(&doc).await?;
        self.manager.complete_gathering(name_str).await?;

        let counts = MediaCounts::of(&sources);

        observer.on_event(SessionEvent::Done {
            total_sources: sources.len(),
            pdf_count: counts.pdf,
            youtube_count: counts.youtube,
            excluded_count: 0,
        });

        let outcome = RunOutcome {
            research_name: name.to_string(),
            sources,
            document: assembled,
            web_queries: doc.decomposed_queries.clone(),
            pdf_count: counts.pdf,
            youtube_count: counts.youtube,
            excluded_count: 0,
            outside_window: 0,
            provider_tool_calls,
            headline: None,
            work: None,
            recipe_file: None,
        };
        self.show_report(&observer, name, &outcome, doc.findings.len())
            .await;
        Ok(outcome)
    }
}

impl ResearchSession {
    /// Attach a planner for the iterative research branch.
    #[must_use]
    pub fn with_planner(mut self, planner: Arc<dyn Planner>) -> Self {
        self.planner = Some(planner);
        self
    }

    /// Attach a critic for the iterative research branch.
    #[must_use]
    pub fn with_critic(mut self, critic: Arc<dyn Critic>) -> Self {
        self.critic = Some(critic);
        self
    }

    /// Attach a JSONL gather log (`GatherLog`) to the web gatherer so every
    /// candidate URL and its capture/rejection outcome is recorded. Also keep
    /// a shared reference on the session so synthesis/post-processing events
    /// can be persisted to the same file.
    /// No-op when web gathering is not wired.
    #[must_use]
    pub fn with_gather_log(mut self, log: crate::gather_log::GatherLog) -> Self {
        let shared = Arc::new(std::sync::Mutex::new(log.clone()));
        self.gather_log = Some(shared.clone());
        if let Some(web) = self.web.take() {
            self.web = Some(web.with_gather_log(log));
        }
        self
    }
}

mod config;
mod events;
mod fallback;
mod gather;
mod recipe;
mod supervisor;
mod synthesis;
mod topic;

pub use config::{
    AnalysisConfig, DEFAULT_WEB_PHASE_TIMEOUT_SECS, InputConfig, LocalConfig, ModelConfig,
    OutputConfig, ResilienceConfig, RunEngineConfig, SessionConfig, SupervisorConfig, WebConfig,
};
pub use events::{
    AnalysisEvent, NoopObserver, SessionEvent, SessionObserver, SessionPhase, SynthesisEvent,
    SynthesizeOutcome,
};
use gather::apply_run_web_settings;

/// Mutable per-run state threaded through the stages of [`ResearchSession::run`].
///
/// `sources` holds the gathered corpus until the synthesize stage, which
/// replaces it with the (optionally capped) synthesis sources that every later
/// stage and the final [`RunOutcome`] use.
struct RunState {
    /// Validated research item name.
    name: ResearchName,
    /// Resolved research topic.
    topic: String,
    /// Title recorded for the on-disk item.
    item_title: String,
    /// Research brief handed to the synthesis and supervisor engines.
    effective_brief: Option<String>,
    /// Gathered sources (synthesis sources once the synthesize stage ran).
    sources: Vec<Source>,
    /// Web queries issued so far.
    web_queries: Vec<String>,
    /// The queries a plan review approved (gap G5): the single-pass gather
    /// searches exactly these instead of decomposing the topic.
    approved_queries: Option<Vec<String>>,
    /// The item's collection and tags (gap G6), carried to the report the
    /// run writes.
    collection: Option<String>,
    tags: Vec<String>,
    /// Sources excluded by the gather filters.
    excluded_count: usize,
    /// Pages left out by `--age`, undated ones included.
    outside_window: usize,
    /// The run's one `--age` window, fixed when the run starts; a resumed
    /// run takes its checkpoint's.
    age_window: Option<AgeWindow>,
    /// How many of `web_queries` are `--from-url` / `--from-file` seeds
    /// rather than searches.
    seed_entries: usize,
    /// PDF sources counted by the gather phase.
    pdf_count: usize,
    /// YouTube sources counted by the gather phase.
    youtube_count: usize,
    /// The run's web deadline (`--web-time`), fixed when its first web pass
    /// starts and shared by every later one; `None` until then, or when the
    /// deadline is disabled.
    web_deadline: Option<Instant>,
    /// The run's one `--max-search-calls` pool, created by the first web
    /// pass that asks for it and shared by every later one; `None` until
    /// then, or when no limit is set.
    search_budget: Option<Arc<crate::search_budget::SearchBudget>>,
}

impl RunState {
    /// The run's web deadline: fixed by the first call, which starts the
    /// run's web time, and returned unchanged by every later call, so each
    /// web pass of the run (the main gather, iterative rounds, gap-fill)
    /// stops at the same instant.
    ///
    /// # Arguments
    /// * `config` - supplies `web.web_phase_timeout_secs`.
    ///
    /// # Returns
    /// The deadline, or `None` when `--web-time` is 0.
    fn web_deadline(&mut self, config: &SessionConfig) -> Option<Instant> {
        if self.web_deadline.is_none() {
            self.web_deadline = web_phase_deadline(config);
        }
        self.web_deadline
    }

    /// The run's `--max-search-calls` pool: created by the first call and
    /// returned unchanged by every later one, so each web pass of the run
    /// (the main gather, the chapter pass, gap-fill) draws from one count.
    ///
    /// # Arguments
    /// * `config` - supplies `web.max_search_calls`.
    ///
    /// # Returns
    /// The shared budget, or `None` when no limit is set.
    fn search_budget(
        &mut self,
        config: &SessionConfig,
    ) -> Option<Arc<crate::search_budget::SearchBudget>> {
        if self.search_budget.is_none() {
            self.search_budget = config
                .web
                .max_search_calls
                .map(|limit| Arc::new(crate::search_budget::SearchBudget::new(Some(limit))));
        }
        self.search_budget.clone()
    }
}

/// A web deadline `web.web_phase_timeout_secs` from now, or `None` when the
/// timeout is 0 (disabled).
///
/// # Arguments
/// * `config` - the run configuration.
///
/// # Returns
/// The instant the run's web phase must end by.
pub(crate) fn web_phase_deadline(config: &SessionConfig) -> Option<Instant> {
    config
        .web
        .web_phase_timeout_secs
        .filter(|secs| *secs > 0)
        .map(|secs| Instant::now() + std::time::Duration::from_secs(secs))
}

/// Ends what the gatherer of a run started, when it is dropped.
struct EndOfRun<'a>(Option<&'a WebGatherer>);

impl Drop for EndOfRun<'_> {
    fn drop(&mut self) {
        if let Some(web) = self.0 {
            web.end_run();
        }
    }
}

/// Forwards session events until its run is cancelled, then drops them
/// (R-20): a blocking analysis task outlives the dropped pipeline and would
/// otherwise keep updating a cancelled run's card, or a newer run's under the
/// same name.
struct CancelGatedObserver {
    inner: Arc<dyn SessionObserver>,
    cancel: crate::cancel::RunCancel,
}

impl SessionObserver for CancelGatedObserver {
    fn on_event(&self, event: SessionEvent) {
        if !self.cancel.is_cancelled() {
            self.inner.on_event(event);
        }
    }
}

/// Results of the deterministic analysis steps that run between gathering and
/// synthesis in [`ResearchSession::run`].
struct AnalysisArtifacts {
    contradiction_graph: Option<ContradictionGraph>,
    loci: crate::locus::LocusSet,
    depth_investigation: Vec<crate::locus::DepthInvestigation>,
    cross_locus_reconcile: crate::reconcile::CrossLocusReconcile,
    source_tensions: crate::reconcile::SourceTensions,
    evidence_digest: crate::digest::EvidenceDigest,
    corpus_critic: crate::corpus_critic::CorpusCriticReport,
    gap_fetch: GapFetchResult,
    triple_draft: crate::digest::TripleDraft,
}

/// The synthesized narrative plus the audit, patch, cite-check, polish and
/// readability results produced from it in [`ResearchSession::run`].
struct SynthesisArtifacts {
    analysis: AnalysisResult,
    synth_outcome: SynthesizeOutcome,
    final_model_label: Option<String>,
    synthesis_audit: crate::synthesis::SynthesisAudit,
    patch_result: PatchResult,
    cite_check: CitationCheckResult,
    polish_result: PolishResult,
    readability_audit: ReadabilityAudit,
}

impl ResearchSession {
    /// Append a structured event to the JSONL run log, when one is attached.
    /// Failures are best-effort: they are reported via `tracing::warn` and never
    /// abort the research session.
    fn log_run_event(&self, event: &str, payload: serde_json::Value) {
        let Some(log) = &self.gather_log else {
            return;
        };
        let record = serde_json::json!({
            "timestamp": chrono::Utc::now().to_rfc3339(),
            "event": event,
            "payload": payload,
        });
        let lock = log.lock().unwrap_or_else(|p| p.into_inner());
        if let Err(e) = lock.log_event(&record) {
            tracing::warn!(error = %e, event, "research: run log write failed");
        }
        // PERF-049: per-record appends are buffered; flush run-log markers so
        // post-mortem tooling sees a completed run without waiting for the
        // buffer to fill or the process to exit.
        if let Err(e) = lock.flush() {
            tracing::warn!(error = %e, event, "research: run log flush failed");
        }
    }

    /// Say in the run's events and log which options of the report and which
    /// collection settings were dropped.
    fn note_ignored_settings(&self, config: &SessionConfig, observer: &Arc<dyn SessionObserver>) {
        let (settled, dropped): (Vec<&str>, Vec<&str>) = config
            .dropped_options
            .iter()
            .map(String::as_str)
            .partition(|flag| *flag == PROPERTY_FLAG);
        if !settled.is_empty() {
            self.log_run_event(
                "settled_options_dropped",
                serde_json::json!({ "flags": settled }),
            );
            observer.on_event(SessionEvent::RunStep {
                step: "tracker options".to_string(),
                status: "dropped".to_string(),
                detail: Some(format!(
                    "{PROPERTY_FLAG} is not used: the tracker keeps the list it has"
                )),
            });
        }
        if !dropped.is_empty() {
            let flags = dropped.join(", ");
            self.log_run_event(
                "report_options_dropped",
                serde_json::json!({ "flags": dropped }),
            );
            observer.on_event(SessionEvent::RunStep {
                step: "report options".to_string(),
                status: "dropped".to_string(),
                detail: Some(format!("options only a report takes: {flags}")),
            });
        }
        if config.ignored_settings.is_empty() {
            return;
        }
        let detail = format!(
            "collection settings only a report takes: {}",
            config.ignored_settings.join(", ")
        );
        self.log_run_event(
            "collection_settings_ignored",
            serde_json::json!({ "flags": config.ignored_settings }),
        );
        observer.on_event(SessionEvent::RunStep {
            step: "collection settings".to_string(),
            status: "ignored".to_string(),
            detail: Some(detail),
        });
    }

    /// Run a complete research session end-to-end. The flow is:
    ///
    /// 1. Validate name + emit the setup phase.
    /// 2. If `--from-url` is provided, fetch the primary page *before* creating
    ///    the on-disk item; derive the topic from the page body when no explicit
    ///    topic was supplied. A fetch failure here aborts the session and leaves
    ///    no research folder or `RESEARCH.md` behind.
    /// 3. Create the on-disk item (if absent) using the resolved topic.
    /// 4. Mark the item `InProgress` and load the optional template.
    /// 5. Run web-gathering (T-014, T-015).
    /// 6. Run local-gathering (T-016, T-017, T-018).
    /// 7. Cross-reference prior specs (T-018).
    /// 8. Assemble `RESEARCH.md` (T-020, T-021, T-022).
    /// 9. Persist + mark `Complete` (T-012, T-013).
    pub async fn run(
        &self,
        name_str: &str,
        title: &str,
        config: &SessionConfig,
        observer: Arc<dyn SessionObserver>,
    ) -> Result<RunOutcome> {
        // The status to go back to when the run stops without a report: an
        // `update` of a finished item stays finished, a new item returns to
        // draft.
        let prior_status = self
            .manager
            .show(name_str)
            .await
            .ok()
            .map(|item| item.status);
        // Ends the run's browser however the run ends, also when it is dropped.
        let end = EndOfRun(self.web.as_ref());
        // Outside the cancel gate below, so the stage a cancel stopped can
        // still be reported as failed.
        let card = Card::new(observer.clone());
        let stages = StageWatch::new(config.recipe.kind, observer);
        let observer = stages.observer();
        let outcome = match self.cancel.clone() {
            None => self.run_pipeline(name_str, title, config, observer).await,
            Some(cancel) if cancel.is_cancelled() => Err(ResearchError::Cancelled),
            Some(cancel) => {
                // Work handed to a blocking thread keeps running after the
                // pipeline is dropped; its events must not reach the card
                // once the run has been cancelled.
                let observer: Arc<dyn SessionObserver> = Arc::new(CancelGatedObserver {
                    inner: observer,
                    cancel: cancel.clone(),
                });
                tokio::select! {
                    outcome = self.run_pipeline(name_str, title, config, observer) => outcome,
                    () = cancel.cancelled() => Err(ResearchError::Cancelled),
                }
            }
        };
        drop(end);
        let failure = outcome.as_ref().err().map(ToString::to_string);
        stages.end(failure.as_deref());
        // A cancelled run, one paused on a clarifying question and a recipe that
        // failed, for whatever reason, is not in progress: the item must not be
        // left `InProgress` meanwhile.
        let stopped = matches!(
            outcome,
            Err(ResearchError::Cancelled | ResearchError::NeedsClarification { .. })
        );
        let is_recipe = config.recipe.kind != ResearchKind::Report;
        if stopped || (is_recipe && outcome.is_err()) {
            self.restore_status_after_cancel(name_str, prior_status, is_recipe)
                .await;
        }
        // Not before now: until the item is settled there is nothing to answer.
        if matches!(outcome, Err(ResearchError::NeedsClarification { .. })) {
            card.send(RecipeEvent::Question);
        }
        outcome
    }

    /// Put a stopped run's item back to `prior` (draft when it had none).
    ///
    /// `keep_counts` leaves the rest of the report alone. Otherwise its
    /// frontmatter is written anew, without the number of its sources.
    async fn restore_status_after_cancel(
        &self,
        name: &str,
        prior: Option<crate::status::ResearchStatus>,
        keep_counts: bool,
    ) {
        // A run that turns a report into a tracker may still be putting its files
        // back.
        if let Ok(name) = ResearchName::try_new(name) {
            drop(self.manager.item_write_lock(&name).lock().await);
        }
        let status = prior
            .filter(|s| *s != crate::status::ResearchStatus::InProgress)
            .unwrap_or(crate::status::ResearchStatus::Draft);
        // Only move an item that is still InProgress: a newer run for the same
        // name may already have advanced it, and the cancelled run's restore
        // must not overwrite that newer state.
        match self.manager.show(name).await {
            Ok(item) if item.status == crate::status::ResearchStatus::InProgress => {}
            Ok(_) | Err(ResearchError::NotFound(..)) => return,
            Err(e) => {
                tracing::warn!(name, error = %e, "research: could not read a cancelled run's status");
                return;
            }
        }
        let restored = if keep_counts {
            self.manager.replace_status(name, status).await
        } else {
            self.manager.transition_status(name, status).await
        };
        match restored {
            Ok(()) | Err(ResearchError::NotFound(..)) => {}
            Err(e) => {
                tracing::warn!(name, error = %e, "research: could not reset a cancelled run's status");
            }
        }
    }

    /// The pipeline behind [`Self::run`], without cancellation.
    async fn run_pipeline(
        &self,
        name_str: &str,
        title: &str,
        config: &SessionConfig,
        observer: Arc<dyn SessionObserver>,
    ) -> Result<RunOutcome> {
        let name = ResearchName::try_new(name_str).map_err(ResearchError::InvalidName)?;
        let project_root = project_root_for(self.manager.root()).to_path_buf();

        Self::emit_setup_events(config, &observer);
        self.note_ignored_settings(config, &observer);
        let now = self.run_start.unwrap_or_else(Utc::now);
        let mut state = Self::new_run_state(name, title, config, now);
        if let Some(web) = &self.web {
            web.start_run();
        }
        if config.recipe.kind != ResearchKind::Report {
            return self
                .run_recipe_type(name_str, config, state, now, observer)
                .await;
        }
        self.ensure_provider_available()?;
        self.collect_seed_inputs(config, &observer, &mut state)
            .await?;
        state.seed_entries = state.web_queries.len();
        let (item, stored_invocation, _) =
            self.open_research_item(name_str, config, &state).await?;
        state.collection.clone_from(&item.collection);
        state.tags.clone_from(&item.tags);
        let (mut router, router_observer) = Self::init_router(name_str, config, &state, &observer);
        let template_body =
            load_template(self.manager.root(), config.output.template.as_deref()).await;
        Self::apply_item_topic_fallback(config, &mut state, &item);
        Self::check_scope_clarification(config, &observer, &state.topic)?;

        // -- Supervisor / competitive multi-agent graph (FR-001, FR-009) ---
        // For supervisor/competitive modes, delegate to the multi-agent graph
        // instead of the tiered pipeline. The graph reuses the same synthesis
        // and document-assembly helpers.
        if config.engine.mode == ResearchMode::Supervisor
            || config.engine.mode == ResearchMode::Competitive
        {
            return self
                .run_supervisor(
                    name_str,
                    &state.item_title,
                    &state.topic,
                    &item,
                    config,
                    state.effective_brief.as_deref(),
                    template_body,
                    state.sources,
                    state.web_queries,
                    state.age_window,
                    observer.clone(),
                    &mut router,
                    &router_observer,
                )
                .await;
        }

        if self
            .resume_from_checkpoint(config, &observer, &mut state)
            .await
        {
            // The resumed run skips gathering, so the gather steps the router
            // would have started are skipped here; otherwise `next_step()`
            // stays on Decompose and every later `run_step_if` is a no-op.
            // GapFetch is another fetching pass, so resume skips it too (a
            // continued run must not fetch after its gather checkpoint).
            for step in [
                RunStep::ChapterPartition,
                RunStep::Decompose,
                RunStep::GapFetch,
            ] {
                router.skip_step(
                    step,
                    Some("resumed from checkpoint".to_string()),
                    &router_observer,
                );
            }
        } else {
            self.review_plan(name_str, config, &mut state).await?;
            self.gather_sources(
                &project_root,
                config,
                &observer,
                &mut state,
                &mut router,
                &router_observer,
            )
            .await;
            self.write_gather_checkpoint(&state).await;
        }
        let artifacts = self
            .run_analysis(config, &observer, &mut state, &mut router, &router_observer)
            .await;
        // Concept extraction reads only the gathered sources, so it runs
        // alongside synthesis instead of after it (R-15): the two LLM round
        // trips overlap rather than add up.
        let (mut synth, concepts_section) = tokio::join!(
            self.run_synthesize_step(
                config,
                &observer,
                &state,
                &artifacts,
                &mut router,
                &router_observer,
            ),
            self.extract_concepts_section(
                &state.name,
                &state.sources,
                &observer,
                config.analysis.max_concepts,
            ),
        );
        Self::critique_and_patch(
            &observer,
            &state.topic,
            &artifacts.corpus_critic,
            &mut synth,
            &mut router,
            &router_observer,
        );
        Self::verify_and_polish(
            config,
            &observer,
            &state.sources,
            &mut synth,
            &mut router,
            &router_observer,
        );

        // -- Concepts (spec researchcluster) ------------------------------
        // `concepts_section` was extracted alongside synthesis from the same
        // gathered corpus. It renders directly above `## Findings` in
        // `RESEARCH.md`; when no concepts engine is wired (or the extraction
        // fails), the section is omitted entirely.

        // -- Assemble -----------------------------------------------------
        observer.on_event(SessionEvent::Phase {
            phase: SessionPhase::Assemble,
        });
        let synth_outcome = synth.synth_outcome;
        let mut doc = Self::build_document(
            config,
            &state,
            artifacts,
            synth,
            concepts_section,
            template_body,
            stored_invocation,
        );
        // Now that the findings are final: the most cited sites are asked about
        // first.
        let contradictions = doc
            .contradiction_graph
            .is_some()
            .then(|| config.analysis.contradiction.clone().unwrap_or_default());
        doc.refused_pages = self.refused_pages();
        doc.web_notes = self.web_notes();
        doc.support = self
            .support_inputs(&observer, &state.sources, &doc.findings, contradictions)
            .await?;
        // FR-008: the tiered pipeline honours `--evaluate` too, using the same
        // scorecard block the supervisor/competitive path applies.
        doc.evaluation_scorecard = Self::evaluate_document(
            config.evaluate,
            &observer,
            &state.topic,
            state.effective_brief.as_deref(),
            &doc.summary,
            &doc.findings,
            &state.sources,
            &doc.output_format,
        );
        let final_title = self
            .choose_final_title(&observer, &mut state, synth_outcome, &doc)
            .await;
        doc.item.set_title(&final_title);
        let provider_tool_calls = self.attach_provider_stats(&observer, &mut doc);
        let assembled = self.manager.write_document(&doc).await?;
        crate::checkpoint::remove_checkpoint(self.manager.root(), &state.name).await;
        Self::close_router(&observer, &router, &router_observer);
        let (name, findings) = (state.name.clone(), doc.findings.len());
        let outcome = self
            .finish_run(name_str, &observer, state, assembled, provider_tool_calls)
            .await?;
        self.show_report(&observer, &name, &outcome, findings).await;
        Ok(outcome)
    }

    /// Load the gathered sources from a fresh checkpoint for this topic when
    /// the run is a resume (R-21). Returns `true` when gathering is skipped.
    async fn resume_from_checkpoint(
        &self,
        config: &SessionConfig,
        observer: &Arc<dyn SessionObserver>,
        state: &mut RunState,
    ) -> bool {
        if !config.resume {
            return false;
        }
        let Some(checkpoint) =
            crate::checkpoint::read_checkpoint(self.manager.root(), &state.name).await
        else {
            return false;
        };
        if !checkpoint.resumes(&state.topic, chrono::Utc::now()) || checkpoint.supervisor.is_some()
        {
            return false;
        }
        observer.on_event(SessionEvent::RunStep {
            step: "gather".to_string(),
            status: "resumed".to_string(),
            detail: Some(format!(
                "{} source(s) from the checkpoint of {}",
                checkpoint.sources.len(),
                checkpoint.created_at.format("%Y-%m-%d %H:%M UTC")
            )),
        });
        state.sources = checkpoint.sources;
        state.web_queries = checkpoint.web_queries;
        state.excluded_count = checkpoint.excluded_count;
        state.outside_window = checkpoint.outside_window;
        state.age_window = resumed_window(config, checkpoint.window_now);
        self.resume_web_notes(checkpoint.web_notes);
        self.resume_refused_pages(checkpoint.refused_pages, observer);
        state.pdf_count = checkpoint.pdf_count;
        state.youtube_count = checkpoint.youtube_count;
        true
    }

    /// The pages the run did not read because their sites do not allow it.
    fn refused_pages(&self) -> Vec<RefusedPage> {
        let web = self.web.as_ref();
        web.map_or_else(Vec::new, |web| web.refused_pages().list())
    }

    /// Sentences on how the run's pages were read.
    fn web_notes(&self) -> Vec<String> {
        let web = self.web.as_ref();
        web.map_or_else(Vec::new, WebGatherer::run_notes)
    }

    /// Add the notes from before the run stopped.
    fn resume_web_notes(&self, notes: Vec<String>) {
        if let Some(web) = &self.web {
            web.resume_notes(notes);
        }
    }

    /// Add the pages that were refused before the run stopped to those of its
    /// seeds, which a resumed run reads again.
    fn resume_refused_pages(&self, pages: Vec<RefusedPage>, observer: &Arc<dyn SessionObserver>) {
        let Some(web) = &self.web else { return };
        for page in pages {
            observer.on_event(SessionEvent::WebPageRefused {
                url: page.url.clone(),
                kind: page.kind,
                reason: page.reason.clone(),
            });
            web.refused_pages().add(page);
        }
    }

    /// Record what the gather produced so a stopped run can resume after it
    /// (R-21). A failed write is logged: it only costs a later re-gather.
    async fn write_gather_checkpoint(&self, state: &RunState) {
        let checkpoint = crate::checkpoint::GatherCheckpoint {
            web_queries: state.web_queries.clone(),
            excluded_count: state.excluded_count,
            outside_window: state.outside_window,
            window_now: state.age_window.map(|window| window.now),
            refused_pages: self.refused_pages(),
            web_notes: self.web_notes(),
            pdf_count: state.pdf_count,
            youtube_count: state.youtube_count,
            ..crate::checkpoint::GatherCheckpoint::new(&state.topic, state.sources.clone())
        };
        if let Err(e) =
            crate::checkpoint::write_checkpoint(self.manager.root(), &state.name, &checkpoint).await
        {
            tracing::warn!(name = %state.name, error = %e, "research: checkpoint not written");
        }
    }

    /// Emit the setup phase and the resolved-options snapshot.
    ///
    /// # Arguments
    /// * `config` - the run configuration being snapshotted.
    /// * `observer` - receives the `Phase::Setup` and `ConfigSnapshot` events.
    fn emit_setup_events(config: &SessionConfig, observer: &Arc<dyn SessionObserver>) {
        observer.on_event(SessionEvent::Phase {
            phase: SessionPhase::Setup,
        });

        // Confirm resolved options up front so callers can verify the expected
        // output format and other flags before any expensive work runs.
        observer.on_event(SessionEvent::ConfigSnapshot {
            mode: config.engine.mode.as_str().to_string(),
            output_format: config.output.output_format.as_str().to_string(),
            depth: config.analysis.depth.map(|d| d.as_str().to_string()),
            iterations: config.analysis.iterations,
            tier: Some(config.engine.tier.as_str().to_string()),
            from_urls: config.input.from_urls.clone(),
            from_files: config
                .input
                .from_files
                .iter()
                .map(|p| p.display().to_string())
                .collect(),
        });
    }

    /// Build the initial [`RunState`] and resolve the effective research brief.
    ///
    /// # Arguments
    /// * `name` - the validated research name.
    /// * `title` - the caller-supplied item title.
    /// * `config` - the run configuration (topic, brief, mode, format).
    ///
    /// # Returns
    /// A state with empty sources, queries and counters.
    fn new_run_state(
        name: ResearchName,
        title: &str,
        config: &SessionConfig,
        now: DateTime<Utc>,
    ) -> RunState {
        let topic = config.input.topic.clone();
        // -- Resolve effective research brief (FR-004 / T-004) -------------
        // Use an explicit brief when supplied; otherwise auto-generate one for
        // supervisor/competitive modes so downstream agents have a concrete
        // mission statement.
        let effective_brief = config.brief.clone().or_else(|| {
            if config.engine.mode == ResearchMode::Tiered {
                return None;
            }
            Some(crate::generate_research_brief(
                &topic,
                Some(config.engine.mode),
                Some(config.output.output_format),
            ))
        });
        RunState {
            name,
            topic,
            item_title: title.to_string(),
            effective_brief,
            sources: Vec::new(),
            web_queries: Vec::new(),
            approved_queries: None,
            collection: None,
            tags: Vec::new(),
            excluded_count: 0,
            outside_window: 0,
            age_window: config.web.max_age.map(|span| AgeWindow { span, now }),
            seed_entries: 0,
            pdf_count: 0,
            youtube_count: 0,
            web_deadline: None,
            search_budget: None,
        }
    }

    /// Fail fast when an LLM engine is wired but its provider is unavailable.
    ///
    /// # Returns
    /// `Err(ResearchError::ProviderNotAvailable)` when validation fails.
    fn ensure_provider_available(&self) -> Result<()> {
        // Fail fast when an LLM engine is wired but its provider is not
        // registered. Without this check the run gathers sources for ~40s
        // before the synthesis step silently falls back to the mechanical
        // digest (FR-005 follow-up).
        if !self.analysis_is_noop() {
            if let Err(e) = self.analysis.validate_provider() {
                return Err(ResearchError::ProviderNotAvailable(e.to_string()));
            }
        }
        Ok(())
    }

    /// Run the `--from-url` and `--from-file` seed pre-steps, in that order.
    ///
    /// # Arguments
    /// * `config` - the run configuration listing the seed URLs and files.
    /// * `observer` - receives the seed progress events.
    /// * `state` - topic, sources, queries and title updated by the seeds.
    ///
    /// # Returns
    /// The first seed error, which aborts the run.
    async fn collect_seed_inputs(
        &self,
        config: &SessionConfig,
        observer: &Arc<dyn SessionObserver>,
        state: &mut RunState,
    ) -> Result<()> {
        // -- --from-url pre-step ------------------------------------------
        self.fetch_from_url_seeds(
            config,
            observer,
            &mut state.topic,
            &mut state.sources,
            &mut state.web_queries,
            &mut state.item_title,
        )
        .await?;

        // -- --from-file pre-step -----------------------------------------
        self.extract_from_file_seeds(
            config,
            observer,
            &mut state.topic,
            &mut state.sources,
            &mut state.web_queries,
            &mut state.item_title,
        )
        .await
    }

    /// Create or load the on-disk item, mark it in progress and start gathering.
    ///
    /// # Arguments
    /// * `name_str` - the raw research name.
    /// * `config` - supplies the output format for a newly created item.
    /// * `state` - supplies the resolved title and topic.
    ///
    /// # Returns
    /// The item, the invocation stored in its frontmatter before this run, and
    /// the report as it was when this changed it.
    async fn open_research_item(
        &self,
        name_str: &str,
        config: &SessionConfig,
        state: &RunState,
    ) -> Result<(ResearchItem, Option<String>, Option<ReportBefore>)> {
        // -- Create / load the on-disk item ------------------------------
        let item_exists = ResearchIo::item_exists(self.manager.root(), &state.name).await;
        let mut item = if item_exists {
            self.manager.show(name_str).await?
        } else {
            self.manager
                .create_with_format(
                    name_str,
                    &state.item_title,
                    &state.topic,
                    config.output.output_format,
                )
                .await?
        };
        // Preserve the invocation recorded in an existing item's frontmatter
        // so `continue`/re-runs keep the original command when the front-end
        // does not supply a fresh one.
        let stored_invocation = item.invocation.clone();
        // A run that names a collection or tags records them; one that names
        // none keeps what the item has (gap G6).
        if let Some(collection) = &config.collection {
            item.collection = Some(collection.clone());
        }
        if !config.tags.is_empty() {
            item.tags.clone_from(&config.tags);
        }
        item.kind = config.recipe.kind;
        mark_in_progress(&mut item);
        // A report records its invocation with the finished document. A recipe
        // run records it now: its list is saved early, so a stopped one can
        // already be updated.
        let invocation = match config.recipe.kind {
            ResearchKind::Report => None,
            ResearchKind::Compare | ResearchKind::Track => config.invocation.as_deref(),
        };
        let before = self
            .manager
            .start_run(name_str, config.recipe.kind, invocation)
            .await?;
        Ok((item, stored_invocation, before))
    }

    /// Create the mode-aware tier router and its session-event bridge.
    ///
    /// # Arguments
    /// * `name_str` - the raw research name (also seeds the run tag).
    /// * `config` - supplies the tier and mode.
    /// * `state` - supplies the topic.
    /// * `observer` - wrapped so router step events reach the session observer.
    ///
    /// # Returns
    /// The router and the observer to pass to its step methods.
    fn init_router(
        name_str: &str,
        config: &SessionConfig,
        state: &RunState,
        observer: &Arc<dyn SessionObserver>,
    ) -> (TierRouter, TierRouterToSessionObserver) {
        // -- Initialize tier router (T-005) -------------------------------
        let run_tag = crate::tier_router::default_run_tag(name_str);
        // For supervisor/competitive modes, create a mode-aware router so the
        // run manifest records the graph steps instead of the tiered pipeline.
        // The router is passed into  and driven there.
        let router = TierRouter::new_with_mode(
            &run_tag,
            name_str,
            &state.topic,
            config.engine.tier,
            config.engine.mode,
        );
        let router_observer = TierRouterToSessionObserver::new(observer.clone());
        (router, router_observer)
    }

    /// Fall back to the stored item topic when no topic or seed was supplied.
    ///
    /// # Arguments
    /// * `config` - supplies the seed URL and file lists.
    /// * `state` - its topic is replaced when empty.
    /// * `item` - the on-disk item whose topic is the fallback.
    fn apply_item_topic_fallback(
        config: &SessionConfig,
        state: &mut RunState,
        item: &ResearchItem,
    ) {
        // If we didn't have an explicit topic and no from-url/from-file was
        // supplied, fall back to whatever topic is stored on the pre-existing
        // item.

        if state.topic.trim().is_empty()
            && config.input.from_urls.is_empty()
            && config.input.from_files.is_empty()
        {
            state.topic = item.topic.clone();
        }
    }

    /// Ask a clarifying question when the topic is ambiguous and clarify is on.
    ///
    /// # Arguments
    /// * `config` - supplies the `clarify` flag.
    /// * `observer` - receives the `NeedsClarification` event.
    /// * `topic` - the resolved topic.
    ///
    /// # Returns
    /// `Err(ResearchError::NeedsClarification)` when the run must stop.
    fn check_scope_clarification(
        config: &SessionConfig,
        observer: &Arc<dyn SessionObserver>,
        topic: &str,
    ) -> Result<()> {
        // -- Scope clarification (FR-005, FR-017) -------------------------
        // Ask a single clarifying question before performing any web searches
        // when the topic is ambiguous and clarification is enabled. This check
        // deliberately runs after seed pre-steps so derived topics are also
        // considered, but before any web-search phase begins.
        if config.clarify {
            if let Some(question) = crate::needs_clarification(topic) {
                observer.on_event(SessionEvent::NeedsClarification {
                    question: question.clone(),
                });
                return Err(ResearchError::NeedsClarification { question });
            }
        }
        Ok(())
    }

    /// Whether the gather phase uses the iterative engine rather than one
    /// overlapped pass.
    fn uses_iterative(config: &SessionConfig) -> bool {
        (config.analysis.iterations.is_some() || config.analysis.depth == Some(Depth::Deep))
            && config.engine_config().max_iterations > 1
    }

    /// Hand the run's search plan to the plan gate and wait for its decision
    /// (gap G5).
    ///
    /// Runs only when `config.review_plan` is set, the session has a gate and
    /// the run gathers in one pass. The plan is the web gatherer's
    /// decomposition of the topic (the topic itself without a decomposer);
    /// the approved queries go to `state.approved_queries`.
    ///
    /// # Arguments
    /// * `name` - the research item's name.
    /// * `config` - supplies `review_plan` and its timeout.
    /// * `state` - its topic is planned; the approved queries are stored.
    ///
    /// # Returns
    /// `Err(ResearchError::Cancelled)` when the reviewer cancels the run.
    async fn review_plan(
        &self,
        name: &str,
        config: &SessionConfig,
        state: &mut RunState,
    ) -> Result<()> {
        let Some(gate) = &self.plan_gate else {
            return Ok(());
        };
        if !config.review_plan || Self::uses_iterative(config) || self.web.is_none() {
            return Ok(());
        }
        let queries = match self.web.as_ref().and_then(WebGatherer::decomposer) {
            Some(decomposer) => match decomposer.decompose(&state.topic).await {
                Ok(queries) if !queries.is_empty() => {
                    let limit = decomposer.query_limit().unwrap_or(usize::MAX);
                    queries.into_iter().take(limit.max(1)).collect()
                }
                Ok(_) => vec![state.topic.clone()],
                Err(e) => {
                    tracing::warn!(error = %e, "research: plan decomposition failed; planning the topic");
                    vec![state.topic.clone()]
                }
            },
            None => vec![state.topic.clone()],
        };
        let proposal = crate::plan_review::PlanProposal {
            name: name.to_string(),
            topic: state.topic.clone(),
            queries,
        };
        let timeout = std::time::Duration::from_secs(config.review_plan_timeout_secs);
        match crate::plan_review::decide(gate.as_ref(), proposal, timeout).await {
            Some(approved) => {
                state.approved_queries = Some(approved);
                Ok(())
            }
            None => Err(ResearchError::Cancelled),
        }
    }

    /// Report the per-provider search-request counts and embed the summary
    /// table in the document.
    ///
    /// # Arguments
    /// * `observer` - receives the provider-stats event.
    /// * `doc` - its `provider_stats` section is set when non-empty.
    ///
    /// # Returns
    /// The per-provider request counts.
    fn attach_provider_stats(
        &self,
        observer: &Arc<dyn SessionObserver>,
        doc: &mut ResearchDocument,
    ) -> Vec<(String, usize)> {
        // -- Per-provider search-request summary ----------------------------
        // Report how many search requests each provider received across the
        // whole run (default pipeline, tiered iterations, and every
        // supervisor/competitive researcher combined) and embed the table in
        // the assembled document.
        let provider_tool_calls = self.report_provider_stats(observer);
        let provider_stats_md =
            crate::document::render_provider_stats_summary(&provider_tool_calls);
        doc.provider_stats = if provider_stats_md.is_empty() {
            None
        } else {
            Some(provider_stats_md)
        };
        provider_tool_calls
    }

    /// Emit the finalize phase and close the router manifest.
    ///
    /// # Arguments
    /// * `observer` - receives the `Phase::Finalize` event.
    /// * `router` / `router_observer` - the tier router and its event bridge.
    fn close_router(
        observer: &Arc<dyn SessionObserver>,
        router: &TierRouter,
        router_observer: &TierRouterToSessionObserver,
    ) {
        // -- Finalize -----------------------------------------------------
        observer.on_event(SessionEvent::Phase {
            phase: SessionPhase::Finalize,
        });
        // Finalize phase: any remaining pipeline steps are already completed
        // (Polish/ReadabilityAudit ran before assembly); this just closes the
        // manifest so resumability records the correct terminal state.
        let (completed, skipped, failed) = router.counts();
        router_observer.on_done(completed, skipped, failed);
    }

    /// Tell the card what the finished report holds and which file it is.
    ///
    /// # Arguments
    /// * `observer` - receives the event, the last of the run.
    /// * `name` - the item.
    /// * `outcome` - the finished run.
    /// * `findings` - the findings that the report lists.
    async fn show_report(
        &self,
        observer: &Arc<dyn SessionObserver>,
        name: &ResearchName,
        outcome: &RunOutcome,
        findings: usize,
    ) {
        // The report is finished: without its file name the card still says so.
        let file = match ResearchIo::find_research_md(self.manager.root(), name).await {
            Ok(path) => path.file_name().map(|f| f.to_string_lossy().into_owned()),
            Err(e) => {
                tracing::warn!(error = %e, "research: could not name a finished report's file");
                None
            }
        };
        Card::new(observer.clone()).send(RecipeEvent::Result {
            headline: summary_line(findings, outcome.sources.len()),
            open: file,
        });
    }

    /// Mark the item complete, emit `Done`, and build the run outcome.
    ///
    /// # Arguments
    /// * `name_str` - the raw research name.
    /// * `observer` - receives the `Done` event.
    /// * `state` - supplies the name, synthesis sources, queries and counters.
    /// * `assembled` - the document written to disk.
    /// * `provider_tool_calls` - the per-provider request counts.
    ///
    /// # Returns
    /// The run outcome, or the error from completing the item.
    async fn finish_run(
        &self,
        name_str: &str,
        observer: &Arc<dyn SessionObserver>,
        state: RunState,
        assembled: crate::document::AssembledDocument,
        provider_tool_calls: Vec<(String, usize)>,
    ) -> Result<RunOutcome> {
        self.manager.complete_gathering(name_str).await?;
        let total_sources = state.sources.len();
        let finalize_counts = MediaCounts::of(&state.sources);
        let pdf_count = state.pdf_count.max(finalize_counts.pdf);
        let youtube_count = state.youtube_count.max(finalize_counts.youtube);
        let excluded_count = state.excluded_count;
        let outside_window = state.outside_window;
        observer.on_event(SessionEvent::Done {
            total_sources,
            pdf_count,
            youtube_count,
            excluded_count,
        });

        info!(
            name = %state.name,
            total = total_sources,
            pdf_count,
            youtube_count,
            excluded_count,
            "research: session complete"
        );

        Ok(RunOutcome {
            research_name: state.name.to_string(),
            sources: state.sources,
            document: assembled,
            web_queries: state.web_queries,
            pdf_count,
            youtube_count,
            excluded_count,
            outside_window,
            provider_tool_calls,
            headline: None,
            work: None,
            recipe_file: None,
        })
    }
}

impl ResearchSession {
    /// Emit the end-of-run per-provider search-request summary.
    ///
    /// Sends one `search_providers` [`SessionEvent::RunStep`] carrying the
    /// per-tool totals gathered across the whole run (default pipeline,
    /// tiered iterations, and every supervisor/competitive researcher
    /// combined) and returns the `(tool, count)` snapshot for the
    /// [`RunOutcome`]. Emits nothing when no provider-stats counter is
    /// attached or no search calls were issued.
    fn report_provider_stats(&self, observer: &Arc<dyn SessionObserver>) -> Vec<(String, usize)> {
        let Some(stats) = self.provider_stats() else {
            return Vec::new();
        };
        let tool_calls = stats.by_tool();
        if tool_calls.is_empty() {
            return tool_calls;
        }
        let per_tool = tool_calls
            .iter()
            .map(|(tool, count)| format!("{tool}: {count}"))
            .collect::<Vec<_>>()
            .join(", ");
        let total: usize = tool_calls.iter().map(|(_, count)| count).sum();
        observer.on_event(SessionEvent::RunStep {
            step: "search_providers".to_string(),
            status: crate::run_manifest::StepStatus::Completed
                .as_str()
                .to_string(),
            detail: Some(format!("{total} search request(s) ({per_tool})")),
        });
        tool_calls
    }
}

/// What [`ResearchSession::run`] returns to the caller.
#[derive(Debug, Clone)]
pub struct RunOutcome {
    /// The validated research name.
    pub research_name: String,
    /// Every captured source (web + local + spec).
    pub sources: Vec<Source>,
    /// The fully assembled document that was written to disk.
    pub document: crate::document::AssembledDocument,
    /// Sub-queries used by the web-gathering phase. Empty when web gathering
    /// was disabled or no decomposer was configured.
    pub web_queries: Vec<String>,
    /// Number of recovered PDF documents.
    pub pdf_count: usize,
    /// Number of recovered YouTube transcripts / video URLs.
    pub youtube_count: usize,
    /// Number of web sources fetched but excluded for low relevance.
    pub excluded_count: usize,
    /// Number of fetched pages left out by `--age`, undated ones included,
    /// over every web pass.
    pub outside_window: usize,
    /// Per-provider search-request totals for the run as
    /// `(search tool, call count)` pairs, sorted by tool name. Empty when the
    /// run gathered no sources via the web pipeline or no provider-stats
    /// counter was attached.
    pub provider_tool_calls: Vec<(String, usize)>,
    /// What a comparison or tracker run found, in one plain sentence. `None`
    /// for a report.
    pub headline: Option<String>,
    /// The work of a comparison or tracker run. `None` for a report.
    pub work: Option<RecipeWork>,
    /// The file this run wrote that tells what changed since the last one:
    /// `COMPARISON-<date>.json`, or a tracker's `UPDATE-<edition>.md`. `None`
    /// for a report and for the first run of a tracker.
    pub recipe_file: Option<std::path::PathBuf>,
}

impl RunOutcome {
    /// What a comparison or tracker run did and found, to add to a one-line
    /// summary: `"; 9 model requests, 12 searches, 20 pages read. <headline>"`.
    /// Empty for a report.
    #[must_use]
    pub fn recipe_suffix(&self) -> String {
        let count =
            |n: usize, one: &str, many: &str| format!("{n} {}", if n == 1 { one } else { many });
        let mut suffix = String::new();
        if let Some(work) = self.work {
            suffix = format!(
                "; {}, {}, {} read.",
                count(work.asks, "model request", "model requests"),
                count(work.searches, "search", "searches"),
                count(work.pages, "page", "pages"),
            );
        }
        if let Some(headline) = &self.headline {
            suffix.push(' ');
            suffix.push_str(headline);
        }
        suffix
    }
}

// -- Free helpers ---------------------------------------------------------

/// The window a resumed run states: its `--age` span counted back from when
/// the checkpoint's run started. `None` when the checkpoint kept no start, as
/// the sources' span is then unknown.
fn resumed_window(config: &SessionConfig, gathered: Option<DateTime<Utc>>) -> Option<AgeWindow> {
    let span = config.web.max_age?;
    gathered.map(|now| AgeWindow { span, now })
}

/// The run settings every supervisor researcher's gatherer starts from.
///
/// The tier's vault threshold is set here as on the tiered path: without it
/// the gatherer's default of one source let a single weak vault match stand
/// in for a sub-question's whole search (R-17).
fn researcher_web_settings(
    web: WebGatherer,
    config: &SessionConfig,
    age_window: Option<AgeWindow>,
) -> WebGatherer {
    apply_run_web_settings(web, config, age_window)
        .with_sufficient_sources(config.engine.tier.sufficient_sources())
}

/// Open the project's shared source vault (R-17), or `None` with a warning
/// when it cannot be opened: the run then searches the web as usual.
///
/// Opening is a SQLite open, a migration and a prune of old files, all
/// blocking I/O, so it runs on the blocking pool rather than the async
/// worker (R-19).
pub(crate) async fn open_project_vault(project_root: &std::path::Path) -> Option<Arc<SourceVault>> {
    let project_root = project_root.to_path_buf();
    let opened = tokio::task::spawn_blocking(move || SourceVault::open_project(&project_root))
        .await
        .map_err(|e| anyhow::anyhow!("vault open task failed: {e}"))
        .and_then(|opened| opened.map_err(anyhow::Error::from));
    match opened {
        Ok(vault) => Some(Arc::new(vault)),
        Err(e) => {
            tracing::warn!(
                error = %e,
                "research: failed to open the source vault; continuing without it"
            );
            None
        }
    }
}

/// Configure `web` to search exactly `gap_queries`: the corpus critic's
/// queries are already specific, so they skip the query decomposer, which
/// would cost an LLM call and blur them.
///
/// # Arguments
/// * `web` - the run's gatherer, with its web settings applied.
/// * `gap_queries` - the queries to search.
///
/// # Returns
/// The gatherer to run the gap-fill pass with.
fn gap_fill_gatherer(web: WebGatherer, gap_queries: &[String]) -> WebGatherer {
    web.with_decomposer(Arc::new(crate::web_gatherer::FixedQueries::new(
        gap_queries.to_vec(),
    )))
}

/// Map web supporting-file numbers (`sources/web-NN.md`) to the combined
/// 1-based References Index position of each web source in `sources`, so
/// filename-style citations (`web-NN`) emitted by the concept-extraction LLM
/// can be rewritten to `[#N]` markers that resolve against `RESEARCH.md`.
///
/// The file number is the source's position among the web sources, the same
/// numbering `ResearchManager::write_document` uses for the files it writes.
/// The gatherer's own `body_path` is not used: each gather pass (gap fill,
/// iterative, supervisor) numbers from `web-01`, so those paths collide.
fn build_web_index_map(sources: &[Source]) -> rustc_hash::FxHashMap<usize, usize> {
    sources
        .iter()
        .enumerate()
        .filter(|(_, src)| matches!(src, Source::Web { .. }))
        .enumerate()
        .map(|(web_no, (i, _))| (web_no + 1, i + 1))
        .collect()
}

/// Resolve the captured body text for one source, shared by the synthesis and
/// concept-extraction steps: prefer the inline `body` field (always populated
/// for fresh sessions), fall back to the on-disk supporting file for items
/// loaded from disk that predate the body field, and use the spec relevance
/// note for `Source::Spec` entries.
pub(crate) fn read_source_body(
    research_root: &std::path::Path,
    name: &ResearchName,
    src: &Source,
) -> Option<String> {
    if let Some(inline) = src.body()
        && !inline.is_empty()
    {
        return Some(inline.to_string());
    }
    match src {
        Source::Web { body_path, .. }
        | Source::Local { body_path, .. }
        | Source::Other { body_path, .. } => {
            let item_dir = ResearchIo::item_dir(research_root, name);
            // A checkpoint loaded from repo content can name any `body_path`;
            // `Path::join` discards the base for an absolute path and `..`
            // escapes it, so refuse a path outside the item directory
            // (arbitrary file read).
            if let Some(bad) = out_of_root_from_file(body_path, &item_dir) {
                tracing::warn!(
                    path = %bad.display(),
                    "research: source body path escapes the item directory; ignored"
                );
                return None;
            }
            let path = item_dir.join(body_path);
            match std::fs::read_to_string(&path) {
                Ok(body) => Some(body),
                Err(e) => {
                    tracing::warn!(
                        path = %path.display(),
                        error = %e,
                        "research: could not read supporting file for synthesis"
                    );
                    None
                }
            }
        }
        Source::Spec { relevance, .. } => Some(relevance.clone()),
    }
}

/// Single-pass media-type tallies over a source list.
///
/// The run pipeline previously re-scanned `sources` with two separate
/// `matches!` filters (pdf, youtube) at three different sites (gather-complete
/// logging, finalize, document assembly); this struct computes all counts in
/// one pass and is shared by those sites.
#[derive(Debug, Default, Clone, Copy)]
pub(crate) struct MediaCounts {
    pub(crate) pdf: usize,
    pub(crate) youtube: usize,
}

impl MediaCounts {
    /// Count the web media types in `sources` in a single pass.
    pub(crate) fn of(sources: &[Source]) -> Self {
        let mut counts = Self::default();
        for source in sources {
            if let Source::Web { media_type, .. } = source {
                match media_type.as_str() {
                    "pdf" => counts.pdf += 1,
                    "youtube" => counts.youtube += 1,
                    _ => {}
                }
            }
        }
        counts
    }
}

/// Select the top `cap` sources by relevance rank (Milestone E-003).
///
/// Sources are sorted by [`Source::relevance_rank`] descending. Ties are
/// broken by original order (stable sort) so the caller's source ordering
/// is preserved among equal-rank sources. Local and spec sources (which
/// default to rank 5) are not unfairly excluded relative to medium-relevance
/// web sources.
fn select_top_relevance_sources(sources: &[Source], cap: usize) -> Vec<Source> {
    // Create (index, source) pairs, sort by (rank desc, index asc), take cap.
    let mut indexed: Vec<(usize, &Source)> = sources.iter().enumerate().collect();
    indexed.sort_by(|a, b| {
        b.1.relevance_rank()
            .cmp(&a.1.relevance_rank())
            .then(a.0.cmp(&b.0))
    });
    let mut selected: Vec<(usize, Source)> = indexed
        .into_iter()
        .take(cap)
        .map(|(i, s)| (i, s.clone()))
        .collect();
    // Restore original order so source indices remain stable for citations.
    selected.sort_by_key(|(i, _)| *i);
    selected.into_iter().map(|(_, s)| s).collect()
}

/// Compute the project root from the `research/` root (its parent).
pub(crate) fn project_root_for(research_root: &Path) -> &Path {
    research_root.parent().unwrap_or(research_root)
}

/// Canonicalise the longest existing prefix of `resolved` and report whether it
/// still resolves inside `canonical_root` (SEC-064).
///
/// The previous fallback compared `resolved.starts_with(&canonical_root)` where
/// `resolved` was built as `canonical_root.join(candidate)`, a tautology for a
/// relative candidate. Walking to the longest existing prefix and canonicalising
/// *that* catches a symlinked intermediate directory that would otherwise let a
/// not-yet-existing target escape the root.
fn longest_existing_prefix_within(resolved: &Path, canonical_root: &Path) -> bool {
    let mut prefix = resolved;
    loop {
        match prefix.canonicalize() {
            Ok(real) => return real.starts_with(canonical_root),
            Err(_) => match prefix.parent() {
                Some(parent) => prefix = parent,
                None => return false,
            },
        }
    }
}

/// Return the resolved path when `candidate` escapes `root`, else `None`.
///
/// SEC-codemason-research-005 (SECTASKS T-016): shared by the `from_files` seed
/// reader. An existing path is canonicalised (so a symlink out of the tree is
/// caught); a not-yet-existing path falls back to a lexical check that rejects
/// any parent-directory component and any absolute path outside the root.
fn out_of_root_from_file(candidate: &Path, root: &Path) -> Option<std::path::PathBuf> {
    let canonical_root = root.canonicalize().unwrap_or_else(|_| root.to_path_buf());
    let resolved = if candidate.is_absolute() {
        candidate.to_path_buf()
    } else {
        canonical_root.join(candidate)
    };
    let contained = match resolved.canonicalize() {
        Ok(real) => real.starts_with(&canonical_root),
        Err(_) => {
            !resolved
                .components()
                .any(|c| c == std::path::Component::ParentDir)
                && resolved.starts_with(&canonical_root)
                && longest_existing_prefix_within(&resolved, &canonical_root)
        }
    };
    if contained { None } else { Some(resolved) }
}

/// Load a FR-020 template body from `_templates/<name>.md` if it exists.
/// Returns `None` when no template was requested, or when the file does
/// not exist.
async fn load_template(research_root: &Path, template: Option<&str>) -> Option<String> {
    let name = template?;
    // SEC-codemason-research-001 (SECTASKS T-014): `template_path` returns `None`
    // for a traversal/absolute/separator name, so a rejected template simply
    // falls back to the built-in document shape.
    let path = ResearchIo::template_path(research_root, name)?;
    match tokio::fs::read_to_string(&path).await {
        Ok(body) => Some(body),
        Err(e) => {
            tracing::warn!(
                template = %name,
                path = %path.display(),
                error = %e,
                "research: template not loaded"
            );
            None
        }
    }
}

use fallback::{
    cross_references_from, default_findings, default_open_questions, default_summary,
    default_top_implications,
};
use topic::{clean_site_title, derive_topic_from_url_body};

#[cfg(test)]
#[path = "../tests/inline/session_tests.rs"]
mod tests;

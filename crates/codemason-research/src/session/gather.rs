//! Source gathering: seed inputs, the web and local passes, iterative and
//! gap-fill searches, and the web settings every pass shares.

use super::{
    AnalysisArtifacts, AnalysisEvent, GatherEventForwarder, ResearchSession, RunState,
    SessionConfig, SessionEvent, SessionObserver, SessionPhase, clean_site_title,
    derive_topic_from_url_body, gap_fill_gatherer, open_project_vault, out_of_root_from_file,
    project_root_for,
};
use crate::corpus_critic::{GapFetchResult, derive_gap_queries};
use crate::engine::IterativeEngine;
use crate::local_gatherer::LocalGatherConfig;
use crate::manager::{ResearchError, Result};
use crate::run_config::Depth;
use crate::run_manifest::RunStep;
use crate::source::Source;
use crate::source_age::AgeWindow;
use crate::tier_router::{TierRouter, TierRouterToSessionObserver};
use crate::web_gatherer::{RefusalKind, WebGatherer};
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::time::Instant;
use tracing::Instrument;

/// Character budget for the `--from-url` / `--from-file` seed body preview.
///
/// The preview is surfaced in the `FromUrlBodyPreview` / `FromFileBodyPreview`
/// session events. Named here rather than inline so the cap is visible and
/// shared by the seed helpers (ANTIPAT F-22).
const BODY_PREVIEW_CHARS: usize = 200;

/// Apply the run's per-search and per-fetch settings to a web gatherer.
///
/// Every gather path (single pass, iterative, supervisor researchers, gap
/// fill) goes through this so `--age`, `--papers`, `--use-low-relevance`,
/// the fetch timeout and concurrency, search retries and open-access recovery
/// mean the same thing whichever path a run takes. Path-specific settings
/// (vault, summariser, budgets, deadlines) stay with each caller.
///
/// # Arguments
/// * `web` - the gatherer to configure.
/// * `config` - the run configuration.
/// * `age_window` - the run's one `--age` window.
/// * `allow_pdf_web_sources` - whether web PDF sources are gathered.
///
/// # Returns
/// The configured gatherer.
pub(super) fn apply_run_web_settings(
    web: WebGatherer,
    config: &SessionConfig,
    age_window: Option<AgeWindow>,
    allow_pdf_web_sources: bool,
) -> WebGatherer {
    web.with_fetch_concurrency(config.web.fetch_concurrency)
        .with_fetch_timeout(std::time::Duration::from_secs(
            config.web.fetch_timeout_secs,
        ))
        .with_keep_low_relevance(config.web.use_low_relevance)
        .with_disable_scholarly(config.web.disable_scholarly)
        .with_age_window(age_window)
        .with_volume_cap(config.web.pages_per_query)
        .with_domain_filter(config.web.domain_filter.clone())
        .with_named_pages(&config.input.from_urls)
        .with_allow_pdf_web_sources(allow_pdf_web_sources)
        .with_search_max_retries(config.resilience.search_max_retries)
        .with_search_retry_base_delay_ms(config.resilience.search_retry_base_delay_ms)
        .with_open_access_recovery(
            config.resilience.open_access_recovery,
            config.resilience.contact_email.clone(),
        )
        .with_oa_min_full_text_chars(config.resilience.oa_min_full_text_chars)
}

/// How many more searches a follow-up pass may run: a run with a page cap
/// per search (a shallow report) also holds every pass to `max_queries`
/// searches in total (`0` means unbounded). A typed `--iterations` is not held
/// to that limit: the iterative engine searches as its rounds ask.
fn queries_left(config: &SessionConfig, searched: usize) -> usize {
    match config.web.pages_per_query {
        Some(_) if config.web.max_queries > 0 => config.web.max_queries.saturating_sub(searched),
        Some(_) | None => usize::MAX,
    }
}

/// The searches the run has made: its recorded queries without the seeds.
fn searches_made(state: &RunState) -> usize {
    state.web_queries.len().saturating_sub(state.seed_entries)
}

/// Pages per query for a follow-up pass that keeps at most `budget` sources,
/// never more than the run's own cap.
fn pages_each(config: &SessionConfig, budget: usize, queries: usize) -> usize {
    let share = budget.div_ceil(queries.max(1)).max(1);
    config
        .web
        .pages_per_query
        .map_or(share, |cap| share.min(cap))
}

impl ResearchSession {
    /// Run the gather phase: the router's decompose step, then either the
    /// iterative engine or the overlapped web + local gather.
    ///
    /// # Arguments
    /// * `project_root` - root searched by the local gatherer.
    /// * `config` - selects the engine and the PDF web-source policy.
    /// * `observer` - receives the gather progress events.
    /// * `state` - gathered sources, queries and counters are added here.
    /// * `router` / `router_observer` - the tier router and its event bridge.
    pub(super) async fn gather_sources(
        &self,
        project_root: &Path,
        config: &SessionConfig,
        observer: &Arc<dyn SessionObserver>,
        state: &mut RunState,
        router: &mut TierRouter,
        router_observer: &TierRouterToSessionObserver,
    ) {
        // -- Decide single-pass vs. iterative engine ---------------------
        let engine_cfg = config.engine_config();
        let use_iterative =
            config.analysis.iterations.is_some() || config.analysis.depth == Some(Depth::Deep);
        // PDF files supplied via --from-file automatically enable PDF web sources
        // for the gather phase.
        let allow_pdf_web_sources = config.allow_pdf_web_sources();
        let gather_start = Instant::now();

        // Dissertation runs partition the topic into chapters first (FR-013);
        // the chapter queries are searched once the main gather is done.
        let chapter_plan = router.run_step_if(RunStep::ChapterPartition, router_observer, || {
            crate::chapter::partition_topic(&state.topic, config.engine.chapter_count)
        });

        // Decompose is the first step for every tier except dissertation.
        router.run_step_if(RunStep::Decompose, router_observer, || {});

        // One deadline for the run's whole web phase, starting now.
        let web_deadline = state.web_deadline(config);
        // One `--max-search-calls` pool for every web pass of the run, so
        // the chapter pass and gap-fill draw from what the main pass left.
        let search_budget = state.search_budget(config);
        if use_iterative && engine_cfg.max_iterations > 1 {
            self.gather_iterative(
                config,
                observer,
                state,
                web_deadline,
                search_budget.as_ref(),
            )
            .await;
        } else {
            // -- Overlapped gather step (Milestone D-001) -----------------
            //
            // Web gathering and local/spec gathering do not depend on each
            // other and can run concurrently up to the synthesis step. Both
            // phases still emit their own diagnostic events so the UI shows
            // progress separately. The combined result is the union of web,
            // local, and spec sources.
            self.gather_overlapped(
                project_root,
                config,
                allow_pdf_web_sources,
                observer,
                state,
                web_deadline,
                search_budget.as_ref(),
            )
            .await;
        }
        if let Some(plan) = chapter_plan {
            self.gather_chapter_queries(
                config,
                observer,
                state,
                &plan,
                web_deadline,
                search_budget.as_ref(),
            )
            .await;
        }
        tracing::info!(
            phase = "gather",
            elapsed_ms = gather_start.elapsed().as_millis(),
            web_sources = state
                .sources
                .iter()
                .filter(|s| matches!(s, Source::Web { .. }))
                .count(),
            local_sources = state
                .sources
                .iter()
                .filter(|s| matches!(s, Source::Local { .. }))
                .count(),
            spec_sources = state
                .sources
                .iter()
                .filter(|s| matches!(s, Source::Spec { .. }))
                .count(),
            "research: gather phase complete"
        );
    }

    /// Gather with the iterative engine; a failure is reported and the run
    /// continues with the sources already held.
    ///
    /// # Arguments
    /// * `config` - the run configuration.
    /// * `observer` - receives the web phase and any `WebSearchFailed` event.
    /// * `state` - iterative sources, queries and exclusions are added here.
    /// * `web_deadline` - the run's web deadline, shared by every iteration.
    /// * `search_budget` - the run's `--max-search-calls` pool.
    async fn gather_iterative(
        &self,
        config: &SessionConfig,
        observer: &Arc<dyn SessionObserver>,
        state: &mut RunState,
        web_deadline: Option<Instant>,
        search_budget: Option<&Arc<crate::search_budget::SearchBudget>>,
    ) {
        observer.on_event(SessionEvent::Phase {
            phase: SessionPhase::Web,
        });
        match self
            .run_iterative_pass(
                &state.topic,
                config,
                observer.clone(),
                state.age_window,
                web_deadline,
                search_budget,
            )
            .instrument(tracing::info_span!("research_phase", phase = "web"))
            .await
        {
            Ok((iter_sources, iter_queries, iterations, iter_excluded, iter_outside)) => {
                state.outside_window += iter_outside;
                state.web_queries.extend(iter_queries);
                state.excluded_count += iter_excluded;
                state.sources.extend(iter_sources);
                tracing::info!(
                    name = %state.name,
                    iterations = iterations,
                    sources = state.sources.len(),
                    excluded_count = iter_excluded,
                    "research: iterative pass complete"
                );
            }
            Err(e) => {
                observer.on_event(SessionEvent::WebSearchFailed {
                    error: e.to_string(),
                });
                tracing::warn!(error = %e, "research: iterative pass failed; continuing with remaining sources");
            }
        }
    }

    /// Run the concurrent web + local gather and merge both results.
    ///
    /// # Arguments
    /// * `project_root` - root searched by the local gatherer.
    /// * `config` - the run configuration.
    /// * `allow_pdf_web_sources` - whether PDF web sources are gathered.
    /// * `observer` - receives the local/spec capture events.
    /// * `state` - web and local sources, queries and counters are added here.
    /// * `web_deadline` - the run's web deadline.
    /// * `search_budget` - the run's `--max-search-calls` pool.
    async fn gather_overlapped(
        &self,
        project_root: &Path,
        config: &SessionConfig,
        allow_pdf_web_sources: bool,
        observer: &Arc<dyn SessionObserver>,
        state: &mut RunState,
        web_deadline: Option<Instant>,
        search_budget: Option<&Arc<crate::search_budget::SearchBudget>>,
    ) {
        let (web_r, local_r) = self
            .overlapped_gather(
                project_root,
                &state.topic,
                config,
                allow_pdf_web_sources,
                observer,
                state.age_window,
                web_deadline,
                state.approved_queries.as_deref(),
                search_budget,
            )
            .await;
        if let Ok(result) = web_r {
            state.web_queries.extend(result.queries);
            state.excluded_count += result.excluded_count;
            state.outside_window += result.outside_window;
            state.pdf_count += result.pdf_count;
            state.youtube_count += result.youtube_count;
            state.sources.extend(result.sources);
        }

        if let Ok(local_sources) = local_r {
            for src in &local_sources {
                if let Source::Local {
                    path, relevance, ..
                } = src
                {
                    let score = relevance
                        .split_whitespace()
                        .next()
                        .and_then(|n| n.parse::<usize>().ok())
                        .unwrap_or(1);
                    observer.on_event(SessionEvent::LocalCaptured {
                        path: path.clone(),
                        score,
                    });
                }
            }
            observer.on_event(SessionEvent::Phase {
                phase: SessionPhase::Specs,
            });
            for src in &local_sources {
                if let Source::Spec { spec_id, .. } = src {
                    observer.on_event(SessionEvent::SpecCaptured {
                        spec_id: spec_id.clone(),
                    });
                }
            }
            state.sources.extend(local_sources);
        } else if let Err(e) = local_r {
            tracing::warn!(error = %e, "research: local phase failed; continuing");
        }
    }

    /// Search each dissertation chapter's queries after the main gather, so
    /// every chapter has evidence of its own rather than whatever the
    /// whole-topic decomposition happened to cover (FR-013).
    ///
    /// The queries are searched as they are (no decomposer call), inside the
    /// run's one web deadline. Pages the main pass already captured are not
    /// added twice, and at most the run's web budget of new pages is kept.
    ///
    /// # Arguments
    /// * `config` - supplies the web budget and per-run web settings.
    /// * `observer` - receives the pass's gather events.
    /// * `state` - new sources and the chapter queries are appended here.
    /// * `plan` - the chapter plan the `chapter_partition` step produced.
    /// * `web_deadline` - the run's web-phase deadline.
    /// * `search_budget` - the run's `--max-search-calls` pool, shared with
    ///   the main gather pass.
    async fn gather_chapter_queries(
        &self,
        config: &SessionConfig,
        observer: &Arc<dyn SessionObserver>,
        state: &mut RunState,
        plan: &crate::chapter::ChapterPlan,
        web_deadline: Option<Instant>,
        search_budget: Option<&Arc<crate::search_budget::SearchBudget>>,
    ) {
        tracing::info!(chapters = ?plan.titles(), "research: dissertation chapter plan");
        let mut queries: Vec<String> = plan
            .queries_by_chapter()
            .into_iter()
            .flatten()
            .filter(|q| !state.web_queries.contains(q))
            .collect();
        let Some(web) = &self.web else { return };
        queries.truncate(queries_left(config, searches_made(state)));
        if queries.is_empty() {
            return;
        }
        let budget = config.effective_web_budget();
        let forwarder = GatherEventForwarder {
            observer: observer.clone(),
            opens_web_phase: false,
        };
        let mut web = gap_fill_gatherer(
            apply_run_web_settings(
                web.clone(),
                config,
                state.age_window,
                config.allow_pdf_web_sources(),
            ),
            &queries,
        )
        // Fetch no more pages than the pass may keep: uncapped, the gatherer
        // fetches every candidate and spends the shared web deadline on
        // pages `new_gap_sources` then drops. The cap is per query (the fetch
        // budget is cap x queries), so split `budget` across the queries.
        .with_volume_cap(Some(pages_each(config, budget, queries.len())))
        .with_phase_deadline(web_deadline);
        if let Some(budget) = search_budget {
            web = web.with_search_budget(budget.clone());
        }
        match web
            .gather_with_observer(&queries.join(" | "), budget, Some(&forwarder))
            .await
        {
            Ok(result) => {
                state.excluded_count += result.excluded_count;
                state.outside_window += result.outside_window;
                // The queries as searched: `--age` appends `after:` to each.
                state.web_queries.extend(result.queries);
                let found = Self::new_gap_sources(&state.sources, result.sources, budget);
                state.sources.extend(found);
            }
            Err(e) => {
                tracing::warn!(error = %e, "research: chapter query pass failed; continuing");
            }
        }
    }

    /// Run the gap-fill fetch step when it is the router's next step.
    ///
    /// # Arguments
    /// * `config` - supplies the web budget.
    /// * `observer` - receives the `GapFetch` event and forwarded gather events.
    /// * `state` - fetched sources are appended to its sources.
    /// * `artifacts` - supplies the corpus-critic report and loci.
    /// * `router` / `router_observer` - the tier router and its event bridge.
    ///
    /// # Returns
    /// The gap-fetch result (empty when the step does not run).
    pub(super) async fn run_gap_fetch(
        &self,
        config: &SessionConfig,
        observer: &Arc<dyn SessionObserver>,
        state: &mut RunState,
        artifacts: &AnalysisArtifacts,
        router: &mut TierRouter,
        router_observer: &TierRouterToSessionObserver,
    ) -> GapFetchResult {
        // Gap-Fill Fetch (T-010)
        let mut gap_fetch = GapFetchResult::empty();
        if let Some(step) = router.next_step()
            && step == RunStep::GapFetch
        {
            router.start_step(RunStep::GapFetch, router_observer);
            let mut gap_queries =
                derive_gap_queries(&artifacts.corpus_critic, &artifacts.loci, &state.topic);
            let wanted = gap_queries.len();
            gap_queries.truncate(queries_left(config, searches_made(state)));
            if wanted > 0 && gap_queries.is_empty() {
                gap_fetch.note =
                    "the run's search limit is reached; gap-fill fetch skipped".to_string();
            }
            if !gap_queries.is_empty() {
                if let Some(web) = &self.web {
                    let budget = config.effective_web_budget().clamp(3, 10);
                    let forwarder = GatherEventForwarder {
                        observer: observer.clone(),
                        opens_web_phase: false,
                    };
                    // The combined string only labels the pass (logs, vault
                    // lookup); the gap queries themselves are searched as
                    // they are, with no decomposer call (R-12b).
                    let combined_query = gap_queries.join(" | ");
                    // Gap-fill is part of the run's web phase: it shares the
                    // run's one web deadline, so a run whose web time is
                    // spent searches and fetches nothing more here.
                    let mut web = gap_fill_gatherer(
                        apply_run_web_settings(
                            web.clone(),
                            config,
                            state.age_window,
                            config.allow_pdf_web_sources(),
                        ),
                        &gap_queries,
                    )
                    // As for the chapter pass: fetch no more pages than
                    // gap-fill may keep, split across its queries.
                    .with_volume_cap(Some(pages_each(config, budget, gap_queries.len())))
                    .with_phase_deadline(state.web_deadline(config));
                    if let Some(search_budget) = state.search_budget(config) {
                        web = web.with_search_budget(search_budget);
                    }
                    match web
                        .gather_with_observer(&combined_query, budget, Some(&forwarder))
                        .await
                    {
                        Ok(result) => {
                            // Gap-fill can re-find pages the main pass
                            // already captured; keep only new ones, and at
                            // most `budget` of them: the gatherer bounds its
                            // fetches by its volume cap, not by `budget`, and
                            // the synthesis cap has already been applied.
                            // Appending keeps earlier source indices valid.
                            state.excluded_count += result.excluded_count;
                            state.outside_window += result.outside_window;
                            let before = state.sources.len();
                            state.sources.extend(Self::new_gap_sources(
                                &state.sources,
                                result.sources,
                                budget,
                            ));
                            gap_fetch.new_sources = state.sources.len() - before;
                            gap_fetch.queries = gap_queries.clone();
                            gap_fetch.attempted = true;
                        }
                        Err(e) => {
                            gap_fetch.failed_queries = gap_queries.len();
                            gap_fetch.note = format!("gap-fill fetch failed: {e}");
                        }
                    }
                } else {
                    gap_fetch.note =
                        "no web gatherer configured; gap-fill fetch skipped".to_string();
                }
            }
            observer.on_event(SessionEvent::Analysis(AnalysisEvent::GapFetch {
                result: gap_fetch.clone(),
            }));
            router.finish_step(RunStep::GapFetch, router_observer);
        }
        gap_fetch
    }

    /// Pick the gap-fill sources to append: those not already held, in
    /// order, up to `budget`.
    ///
    /// # Arguments
    /// * `existing` - the sources the run already holds.
    /// * `found` - the sources the gap-fill pass captured.
    /// * `budget` - the most sources gap-fill may add.
    ///
    /// # Returns
    /// The sources to append.
    pub(super) fn new_gap_sources(
        existing: &[Source],
        found: Vec<Source>,
        budget: usize,
    ) -> Vec<Source> {
        let mut added: Vec<Source> = Vec::new();
        for source in found {
            if added.len() >= budget {
                break;
            }
            let held = existing
                .iter()
                .chain(added.iter())
                .any(|s| crate::supervisor::same_source(s, &source));
            if !held {
                added.push(source);
            }
        }
        added
    }
}

impl ResearchSession {
    /// True when `title` is still an unset/URL/path placeholder that should be
    /// replaced by a derived title. The URL and file seed paths share this
    /// predicate so the two seed helpers stay consistent; the file path is a
    /// subset of the URL checks (`path_str` can never start with a scheme).
    fn is_placeholder_title(title: &str, seed: &str) -> bool {
        title.is_empty() || title == seed || codemason_types::strutil::is_http_url(title)
    }

    /// Strip fenced code blocks and take the first [`BODY_PREVIEW_CHARS`]
    /// characters as a preview. Shared by the `--from-url` and `--from-file`
    /// seed helpers.
    ///
    /// Accumulates lazily and stops once the byte budget is reached, so a
    /// large body is never fully copied: `str::len()` is a lower bound on the
    /// character count, so `out.len() >= BODY_PREVIEW_CHARS` guarantees the
    /// character budget is already met.
    fn body_preview(body: &str) -> String {
        let mut out = String::new();
        for line in body.lines().filter(|l| !l.trim_start().starts_with("```")) {
            if out.len() >= BODY_PREVIEW_CHARS {
                break;
            }
            if !out.is_empty() {
                out.push('\n');
            }
            out.push_str(line);
        }
        out.chars().take(BODY_PREVIEW_CHARS).collect()
    }

    /// Fetch each `--from-url` seed page and capture it as a web source.
    ///
    /// When no explicit topic was provided, the topic and item title are
    /// derived from the body content of the first page read. A fetch failure
    /// aborts the session without leaving an empty research folder behind.
    ///
    /// A page that the rules of its site close is left out, and the report says so.
    /// It ends the session only when nothing else gives it a topic.
    pub(super) async fn fetch_from_url_seeds(
        &self,
        config: &SessionConfig,
        observer: &Arc<dyn SessionObserver>,
        topic: &mut String,
        sources: &mut Vec<Source>,
        web_queries: &mut Vec<String>,
        item_title: &mut String,
    ) -> Result<()> {
        let web = self.web.clone();
        let web = web.map(|web| web.with_named_pages(&config.input.from_urls));
        let mut refused = None;
        for url in &config.input.from_urls {
            let Some(web) = &web else {
                return Err(ResearchError::FromUrlFetchFailed {
                    url: url.to_string(),
                    message: "web gathering is disabled; cannot fetch --from-url".to_string(),
                });
            };
            match web.fetch_url_as_source(url).await {
                Ok((src, page)) => {
                    // Borrow instead of cloning: the body can be hundreds of
                    // KB and is only read (preview, topic derivation, LLM
                    // summariser) before `src` is pushed.
                    let (src_url, src_title, src_body): (&str, &str, &str) = match &src {
                        Source::Web {
                            url, title, body, ..
                        } => (url.as_str(), title.as_str(), body.as_str()),
                        _ => (url.as_str(), "", ""),
                    };
                    let src_language = page
                        .language
                        .as_deref()
                        .map(str::to_uppercase)
                        .unwrap_or_else(|| "UNKNOWN".to_string());
                    let src_media_type = src.media_type();
                    let body_preview = Self::body_preview(src_body);
                    observer.on_event(SessionEvent::FromUrlBodyPreview {
                        url: src_url.to_string(),
                        body_preview,
                    });
                    observer.on_event(SessionEvent::WebCaptured {
                        url: src_url.to_string(),
                        title: src_title.to_string(),
                        search_tool: String::new(),
                        search_engine: String::new(),
                        body_preview: String::new(),
                        language: src_language,
                        oa_recovery: None,
                        media_type: src_media_type.to_string(),
                    });
                    // Topic derivation only runs on the first page read
                    // when no explicit topic was provided. Subsequent URLs are
                    // purely additive seed sources.
                    if topic.trim().is_empty() {
                        let mut llm_title: Option<String> = None;
                        if let Some(sum) = &self.summarizer {
                            if let Some((t, ttl)) = sum.summarize_subject(src_body).await {
                                *topic = t;
                                llm_title = Some(ttl);
                                tracing::info!(
                                    url = %src_url,
                                    derived_topic = %topic,
                                    "research: --from-url derived topic/title via LLM summarizer"
                                );
                            } else {
                                tracing::warn!(
                                    url = %src_url,
                                    "research: --from-url LLM summarizer unavailable; falling back to heuristic topic"
                                );
                            }
                        }
                        if topic.trim().is_empty() {
                            if let Some(derived) =
                                derive_topic_from_url_body(src_body, src_title, src_url)
                            {
                                *topic = derived;
                                tracing::info!(
                                    url = %src_url,
                                    derived_topic = %topic,
                                    "research: --from-url derived topic from fetched page body"
                                );
                            } else {
                                let message = format!(
                                    "fetched page body for '{src_url}' contained no usable article text to derive a topic"
                                );
                                observer.on_event(SessionEvent::WebFetchFailed {
                                    url: src_url.to_string(),
                                    error: message,
                                });
                                return Err(ResearchError::FromUrlNoUsableBody {
                                    url: src_url.to_string(),
                                });
                            }
                        }
                        if let Some(new_title) = llm_title
                            && Self::is_placeholder_title(item_title, src_url)
                        {
                            *item_title = crate::item::truncate_title(&new_title);
                        }
                    }
                    if Self::is_placeholder_title(item_title, src_url)
                        && let Some(clean_title) = clean_site_title(src_title)
                    {
                        *item_title = clean_title;
                    }
                    sources.push(src);
                    web_queries.push(url.to_string());
                }
                Err(e) => {
                    if let Some(kind) = RefusalKind::of(&e) {
                        let (url, reason) = (url.to_string(), e.to_string());
                        observer.on_event(SessionEvent::WebPageRefused {
                            url: url.clone(),
                            kind,
                            reason: reason.clone(),
                        });
                        refused = Some((url, reason));
                        continue;
                    }
                    observer.on_event(SessionEvent::WebFetchFailed {
                        url: url.to_string(),
                        error: e.to_string(),
                    });
                    return Err(ResearchError::FromUrlFetchFailed {
                        url: url.to_string(),
                        message: e.to_string(),
                    });
                }
            }
        }
        match refused {
            Some((url, message))
                if topic.trim().is_empty() && config.input.from_files.is_empty() =>
            {
                Err(ResearchError::FromUrlFetchFailed { url, message })
            }
            Some(_) | None => Ok(()),
        }
    }

    /// Extract each `--from-file` document and capture it as a `Source::Other`
    /// seed.
    ///
    /// When no explicit topic was provided, the topic and item title are
    /// derived from the first file's extracted text. An extraction failure
    /// aborts the session without leaving an empty research folder behind.
    pub(super) async fn extract_from_file_seeds(
        &self,
        config: &SessionConfig,
        observer: &Arc<dyn SessionObserver>,
        topic: &mut String,
        sources: &mut Vec<Source>,
        web_queries: &mut Vec<String>,
        item_title: &mut String,
    ) -> Result<()> {
        for (idx, file_path) in config.input.from_files.iter().enumerate() {
            let path_str = file_path.display().to_string();
            // SEC-codemason-research-005 (SECTASKS T-016): a `from_files` entry
            // must resolve inside the project root. The extracted body is
            // streamed back to the caller and embedded as a research source,
            // so an uncontained entry is an arbitrary file read.
            let project_root = project_root_for(self.manager.root());
            if let Some(bad) = out_of_root_from_file(file_path, project_root) {
                return Err(ResearchError::FromFileExtractFailed {
                    path: path_str.clone(),
                    message: format!("path resolves outside the project root '{}'", bad.display()),
                });
            }
            // Read the file the check judged: a relative entry resolves under
            // the project root, not the process cwd, which differs once a
            // session in another directory is focused.
            let path = if file_path.is_absolute() {
                file_path.clone()
            } else {
                project_root.join(file_path)
            };
            let extracted = tokio::task::spawn_blocking({
                move || codemason_tools_extended::document_extract::extract_file_as_markdown(&path)
            })
            .await
            .map_err(|e| ResearchError::FromFileExtractFailed {
                path: path_str.clone(),
                message: format!("blocking task failed: {e}"),
            })
            .and_then(|res| {
                res.map_err(|e| ResearchError::FromFileExtractFailed {
                    path: path_str.clone(),
                    message: e.to_string(),
                })
            })?;
            let src_body = extracted.content;
            let src_title = file_path
                .file_stem()
                .and_then(|s| s.to_str())
                .unwrap_or("document")
                .to_string();

            let body_preview = Self::body_preview(&src_body);
            observer.on_event(SessionEvent::FromFileBodyPreview {
                path: path_str.clone(),
                body_preview,
            });

            if idx == 0 && topic.trim().is_empty() {
                let mut llm_title: Option<String> = None;
                if let Some(sum) = &self.summarizer {
                    if let Some((t, ttl)) = sum.summarize_subject(&src_body).await {
                        *topic = t;
                        llm_title = Some(ttl);
                        tracing::info!(
                            path = %path_str,
                            derived_topic = %topic,
                            "research: --from-file derived topic/title via LLM summarizer"
                        );
                    } else {
                        tracing::warn!(
                            path = %path_str,
                            "research: --from-file LLM summarizer unavailable; falling back to heuristic topic"
                        );
                    }
                }
                if topic.trim().is_empty() {
                    if let Some(derived) =
                        derive_topic_from_url_body(&src_body, &src_title, &path_str)
                    {
                        *topic = derived;
                        tracing::info!(
                            path = %path_str,
                            derived_topic = %topic,
                            "research: --from-file derived topic from extracted document body"
                        );
                    } else {
                        let message = format!(
                            "extracted document '{path_str}' contained no usable text to derive a topic"
                        );
                        observer.on_event(SessionEvent::WebFetchFailed {
                            url: path_str.clone(),
                            error: message,
                        });
                        return Err(ResearchError::FromFileNoUsableBody { path: path_str });
                    }
                }
                if let Some(new_title) = llm_title
                    && Self::is_placeholder_title(item_title, &path_str)
                {
                    *item_title = crate::item::truncate_title(&new_title);
                }
            }

            if Self::is_placeholder_title(item_title, &path_str) {
                *item_title = src_title;
            }

            sources.push(Source::Other {
                label: path_str.clone(),
                captured_at: chrono::Utc::now(),
                body_path: PathBuf::new(),
                body: src_body,
            });
            web_queries.push(path_str);
        }
        Ok(())
    }

    /// Run web and local gathering concurrently (Milestone D-001).
    ///
    /// Web gathering and local/spec gathering do not depend on each other and
    /// can run concurrently up to the synthesis step. Both phases still emit
    /// their own diagnostic events so the UI shows progress separately. The
    /// combined result is the union of web, local, and spec sources.
    async fn overlapped_gather(
        &self,
        project_root: &Path,
        topic: &str,
        config: &SessionConfig,
        allow_pdf_web_sources: bool,
        observer: &Arc<dyn SessionObserver>,
        age_window: Option<AgeWindow>,
        web_deadline: Option<Instant>,
        approved_queries: Option<&[String]>,
        search_budget: Option<&Arc<crate::search_budget::SearchBudget>>,
    ) -> (
        std::result::Result<crate::web_gatherer::GatherResult, crate::web_gatherer::WebGatherError>,
        std::result::Result<Vec<Source>, crate::local_gatherer::LocalGatherError>,
    ) {
        observer.on_event(SessionEvent::Phase {
            phase: SessionPhase::Web,
        });
        observer.on_event(SessionEvent::Phase {
            phase: SessionPhase::Local,
        });
        let web_fut = async {
            if let Some(web) = &self.web {
                let web_budget = config.effective_web_budget();
                // H-001 / --web-time: the run's web deadline is a hard limit.
                // When it passes the pass returns with the sources captured
                // so far (plus a `web_deadline` RunStep diagnostic).
                // `--web-time 0` disables it.
                let vault = open_project_vault(project_root).await;
                let summarizer: Option<Arc<dyn crate::page_summarizer::PageSummarizer>> =
                    self.provider_registry.as_ref().and_then(|registry| {
                        let engine = self.page_summarizer_engine(registry, config)?;
                        Some(
                            Arc::new(crate::page_summarizer::LlmPageSummarizer::new(engine))
                                as Arc<dyn crate::page_summarizer::PageSummarizer>,
                        )
                    });
                let mut web =
                    apply_run_web_settings(web.clone(), config, age_window, allow_pdf_web_sources)
                        .with_sufficient_sources(config.engine.tier.sufficient_sources())
                        .with_phase_deadline(web_deadline);
                // A reviewed plan is searched as approved (gap G5).
                if let Some(queries) = approved_queries {
                    web = web.with_decomposer(Arc::new(crate::web_gatherer::FixedQueries::new(
                        queries.to_vec(),
                    )));
                }
                if let Some(vault) = vault {
                    web = web.with_vault(vault);
                }
                if let Some(sum) = summarizer {
                    web = web.with_summarizer(sum);
                }
                // Run-scoped search budget (`--max-search-calls`): bounds
                // the paid search calls issued by the main gather pass.
                if let Some(budget) = search_budget {
                    web = web.with_search_budget(budget.clone());
                }
                // Run-scoped per-provider search-request counter so the main
                // gather pass contributes to the end-of-run provider totals.
                if let Some(stats) = self.provider_stats() {
                    web = web.with_provider_stats(stats);
                }
                let forwarder = GatherEventForwarder {
                    observer: observer.clone(),
                    opens_web_phase: true,
                };
                let result = web
                    .gather_with_observer(topic, web_budget, Some(&forwarder))
                    .instrument(tracing::info_span!("research_phase", phase = "web"))
                    .await;
                match result {
                    Ok(result) => Ok(result),
                    Err(e) => {
                        observer.on_event(SessionEvent::WebSearchFailed {
                            error: e.to_string(),
                        });
                        tracing::warn!(error = %e, "research: web phase failed; continuing");
                        Err(e)
                    }
                }
            } else {
                Ok(crate::web_gatherer::GatherResult::empty())
            }
        };

        let local_fut = async {
            if config.local.disable_local {
                tracing::info!("research: local phase skipped (--no-local)");
                return Ok::<Vec<Source>, crate::local_gatherer::LocalGatherError>(Vec::new());
            }
            let Some(local) = &self.local else {
                return Ok::<Vec<Source>, crate::local_gatherer::LocalGatherError>(Vec::new());
            };
            let local_budget = config.effective_local_budget();
            let cfg = LocalGatherConfig {
                max_local_sources: local_budget,
                skip_specs: config.local.disable_specs,
                local_concurrency: config.local.local_concurrency.max(1),
                ..LocalGatherConfig::default()
            };
            let gather = local
                .gather(
                    project_root,
                    topic,
                    config.input.sources_dir.as_deref(),
                    &cfg,
                )
                .instrument(tracing::info_span!("research_phase", phase = "local"));
            // H-001: wrap the entire local phase in an optional timeout.
            if let Some(secs) = config.local.local_phase_timeout_secs {
                match tokio::time::timeout(std::time::Duration::from_secs(secs), gather).await {
                    Ok(r) => r,
                    Err(_) => {
                        tracing::warn!(
                            timeout_secs = secs,
                            "research: local phase timed out; continuing with no local sources"
                        );
                        Ok(Vec::new())
                    }
                }
            } else {
                gather.await
            }
        };

        tokio::join!(web_fut, local_fut)
    }

    /// Run the iterative research engine for multi-iteration passes.
    ///
    /// Returns the gathered sources, the sub-questions/queries that drove the
    /// engine, and the number of iterations completed.
    pub(super) async fn run_iterative_pass(
        &self,
        topic: &str,
        config: &SessionConfig,
        observer: Arc<dyn SessionObserver>,
        age_window: Option<AgeWindow>,
        web_deadline: Option<Instant>,
        search_budget: Option<&Arc<crate::search_budget::SearchBudget>>,
    ) -> Result<(Vec<Source>, Vec<String>, u32, usize, usize)> {
        let planner = self.planner_or_default();
        let critic = self.critic_or_default();
        // Run-scoped search budget (`--max-search-calls`): every engine
        // iteration draws from the same per-run pool.
        let engine_web = self.web.clone().map(|w| {
            let w = apply_run_web_settings(w, config, age_window, config.allow_pdf_web_sources());
            let w = match search_budget {
                Some(budget) => w.with_search_budget(budget.clone()),
                None => w,
            };
            // Run-scoped per-provider search-request counter so iterative
            // passes contribute to the end-of-run provider totals.
            match self.provider_stats() {
                Some(stats) => w.with_provider_stats(stats),
                None => w,
            }
        });
        let engine = IterativeEngine::new(
            planner,
            engine_web,
            // FR-013: the iterative research loop runs on `research_model`.
            self.phase_engine(config.models.research_model.as_deref(), &self.analysis),
            critic,
            config.engine_config(),
        )
        // FR-006: every iteration shares the run's one web deadline.
        .with_phase_deadline(web_deadline);
        let state = engine
            .run(topic, observer)
            .await
            .map_err(|e| ResearchError::EngineRunFailed(e.to_string()))?;
        let queries: Vec<String> = state
            .plan
            .sub_questions
            .iter()
            .map(|s| s.question.clone())
            .collect();
        Ok((
            state.sources,
            queries,
            state.iteration_count,
            0,
            state.outside_window,
        ))
    }
}

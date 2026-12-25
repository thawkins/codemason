//! Shared research run request and [`SessionConfig`] builder.
//!
//! This module provides [`ResearchRunRequest`], a front-end-agnostic value type
//! that captures every input the research pipeline accepts from the CLI, TUI,
//! and HTTP API. The [`build_session_config`] function is the single place
//! where front-end requests are turned into a fully populated
//! [`SessionConfig`], applying `codemason.json` `research.*` defaults where the
//! caller did not supply an explicit override.
//!
//! Centralising the builder eliminates the three independent `SessionConfig`
//! literals that previously drifted out of sync (RESEARCHPLAN.md R-001).

use std::path::{Path, PathBuf};

use thiserror::Error;

use crate::cli::{TrackFrom, quote_recorded_value};
use crate::item::ResearchItem;
use crate::recipe::{
    RecipeOptions, ResearchKind, compare_plan, given_report_flags, report_plan, track_plan,
    type_change_refusal,
};
use crate::run_config::{Depth, OutputFormat, ResearchMode, Tier};
use crate::session::{
    AnalysisConfig, InputConfig, LocalConfig, ModelConfig, OutputConfig, ResilienceConfig,
    RunEngineConfig, SessionConfig, WebConfig,
};
use crate::source_age::AgeSpan;
use crate::status::ResearchStatus;
use crate::web_gatherer::{
    DEFAULT_FETCH_CONCURRENCY, DEFAULT_FETCH_TIMEOUT, DEFAULT_SEARCH_MAX_RETRIES,
    DEFAULT_SEARCH_RETRY_BASE_DELAY_MS,
};
use crate::{
    DEFAULT_LOCAL_CONCURRENCY, DEFAULT_OA_MIN_FULL_TEXT_CHARS, DEFAULT_WEB_PHASE_TIMEOUT_SECS,
};

/// Front-end-agnostic inputs for a single research run.
///
/// `ResearchRunRequest` deliberately stores stringly-typed enumerations
/// (`depth`, `tier`, `output_format`) so that loosely-typed sources such as
/// CLI flags and JSON bodies can be fed in without each front-end reimplementing
/// parsing. [`build_session_config`] converts these into the crate's strongly
/// typed value types and applies defaults.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct ResearchRunRequest {
    /// Research item name (URL-safe identifier).
    pub name: String,
    /// Free-form research topic. Optional when `from_urls` or `from_files` are
    /// supplied; in that case the topic is derived from the fetched/extracted
    /// content.
    pub topic: String,
    /// Optional human-readable title override. When `None`, callers should
    /// derive the title from `topic`/`from_urls`/`from_files`.
    pub title: Option<String>,
    /// URLs to fetch and use as primary research subjects.
    pub from_urls: Vec<String>,
    /// Local file paths to extract and use as primary research subjects.
    pub from_files: Vec<String>,
    /// Optional extra sources directory (FR-019).
    pub sources_dir: Option<String>,
    /// Optional template name (FR-020).
    pub template: Option<String>,
    /// `--depth shallow|standard|deep`.
    pub depth: Option<String>,
    /// `--tier light|full|dissertation`.
    pub tier: Option<String>,
    /// `--chapter-count N`: chapters a dissertation run partitions into.
    pub chapter_count: Option<usize>,
    /// `--iterations N` override.
    pub iterations: Option<u32>,
    /// `--format report|executive-summary|comparison-table|source-bibliography|imrad|newsletter`.
    /// When `None` and `--mode competitive` is set the builder defaults this to
    /// `comparison-table`; any explicit value wins.
    pub output_format: Option<String>,
    /// `--use-local` - enable the local-file scanning phase.
    pub use_local: bool,
    /// `--use-specs` - enable the prior-spec cross-reference phase.
    pub use_specs: bool,
    /// `--use-low-relevance` - keep low-relevance web sources.
    pub use_low_relevance: bool,
    /// `--papers` - include scholarly search engines. Scholarly engines are
    /// excluded from the web-gathering phase by default; the flag opts them
    /// back in.
    pub papers: bool,
    /// `--use-pdf` - does nothing: PDFs are always read.
    pub use_pdf: bool,
    /// `--oa-enable` / `--no-oa` - per-run open-access recovery override.
    ///
    /// `Some(true)` forces OA recovery on, `Some(false)` forces it off, and
    /// `None` defers to `research.open_access_recovery` in the loaded
    /// configuration (which itself defaults to off).
    pub open_access_recovery: Option<bool>,
    /// `--fetch-concurrency N` - max parallel page fetches.
    pub fetch_concurrency: Option<usize>,
    /// `--local-concurrently N` - max parallel local scoring/spec-scan tasks.
    pub local_concurrency: Option<usize>,
    /// `--fetch-timeout-secs N` - per-page fetch timeout.
    pub fetch_timeout_secs: Option<u64>,
    /// `--web-phase-timeout-secs N` - wall-clock timeout for the web phase.
    pub web_phase_timeout_secs: Option<u64>,
    /// `--local-phase-timeout-secs N` - wall-clock timeout for the local phase.
    pub local_phase_timeout_secs: Option<u64>,
    /// `--search-max-retries N` - max retry attempts for failed sub-query search.
    pub search_max_retries: Option<u32>,
    /// `--search-retry-base-delay-ms N` - first retry backoff base delay.
    pub search_retry_base_delay_ms: Option<u64>,
    /// Override the maximum number of web sources to capture.
    pub max_web_results: Option<usize>,
    /// `--max-search-calls N` - hard cap on total web-search calls for the
    /// run, shared across all supervisor/competitive researchers and gather
    /// passes. When `None`, no cap is applied.
    pub max_search_calls: Option<usize>,
    /// `--max-queries N` - cap on the number of search queries produced by the
    /// topic-decomposition step. When `None` the configured
    /// `research.max_queries` value is used, falling back to the built-in
    /// default (20). `0` means "unbounded" (FR-012, FR-014, FR-016).
    pub max_queries: Option<usize>,
    /// Override the maximum number of in-project local sources to capture.
    pub max_local_sources: Option<usize>,
    /// Override the maximum number of sources sent to the LLM synthesis engine.
    pub max_synthesis_sources: Option<usize>,
    /// `--max-concepts N` - maximum number of concepts rendered in the report's
    /// `## Concepts` block. When `None`, the configured `research.max_concepts`
    /// value is used, falling back to the built-in default (5). `0` means
    /// "unbounded" (FR-012, FR-014, FR-016).
    pub max_concepts: Option<usize>,
    /// `--max-findings N` - maximum number of findings rendered in the report's
    /// `## Findings` block. When `None`, the configured `research.max_findings`
    /// value is used, falling back to the built-in default (20). `0` means
    /// "unbounded" (FR-012, FR-014, FR-016).
    pub max_findings: Option<usize>,
    /// `--summarization-model <provider:model>` override.
    pub summarization_model: Option<String>,
    /// `--mode tiered|supervisor|competitive` research execution strategy.
    pub mode: Option<String>,
    /// `--max-concurrent-research-units N` for supervisor/competitive modes.
    pub max_concurrent_research_units: Option<usize>,
    /// `--clarify` / `--no-clarify` control the single clarifying question
    /// asked before web searches when the topic looks ambiguous. When `None`
    /// the builder defaults it to `false` (no clarification); pass `Some(true)`
    /// via `--clarify` to enable it.
    pub clarify: Option<bool>,
    /// `--brief <TEXT>` explicit research brief.
    pub brief: Option<String>,
    /// `--research-model <provider:model>` per-phase model override.
    pub research_model: Option<String>,
    /// `--compression-model <provider:model>` per-phase model override.
    pub compression_model: Option<String>,
    /// `--final-report-model <provider:model>` per-phase model override.
    pub final_report_model: Option<String>,
    /// `--evaluate` enables deterministic self-evaluation scorecard.
    pub evaluate: Option<bool>,
    /// `--review-plan` (gap G5): approve the search plan before searching.
    pub review_plan: bool,
    /// `--collection <name>` (gap G6): the collection the item belongs to.
    pub collection: Option<String>,
    /// `--tag <tag>` (gap G6): labels recorded on the item.
    pub tags: Vec<String>,
    /// `--url-cloak` - defang web URLs in the `Sources` bullets and the
    /// `References Index` / `Sources Reference` tables of the generated
    /// `RESEARCH.md` and `CORPA.md` so automated URL scanners do not treat
    /// them as live, clickable links. Defaults to off.
    pub url_cloak: bool,
    /// `--ignore-site-rules` - read pages without fetching or applying the
    /// `robots.txt` and `agents.txt` of their sites. Off by default.
    pub ignore_site_rules: bool,
    /// `--age <span>` - reject web sources published longer ago than this span
    /// (`30d`, `6m`, `2y`). When `Some`, a web source that carries no
    /// publication date is rejected as well. When `None` (the default)
    /// publication age is not filtered and undated sources are kept.
    ///
    /// Already parsed: every entry point (CLI, `/research create`, `POST
    /// /research`, frontmatter replay) rejects a malformed span before building
    /// the request, so a request that exists always carries a usable cut-off.
    pub max_age: Option<AgeSpan>,
    /// `--site` / `--exclude-site` / `--prefer-sites` - the site filter for
    /// web search hits. The default (empty) filter admits every site.
    pub domain_filter: crate::domain_filter::DomainFilter,
    /// Verbatim front-end invocation (e.g. `codemason research create --name x
    /// "topic" --tier full`) recorded in `RESEARCH.md` frontmatter so a future
    /// `/research update` command can replay the run.
    pub invocation: Option<String>,
    /// `--type` and what the user fixed for it.
    pub recipe: RecipeOptions,
    /// Collection settings dropped because only a report takes them, by flag
    /// name; filled by [`crate::collection::apply_to_request`].
    pub ignored_settings: Vec<String>,
    /// Options that an update does not use, by flag name; filled by
    /// [`Self::for_update`]. Those of a report that becomes a tracker, or
    /// `--property` when the item is a tracker already and keeps its list.
    pub dropped_options: Vec<String>,
}

impl ResearchRunRequest {
    /// Create a request with just a name and topic.
    #[must_use]
    pub fn new(name: impl Into<String>, topic: impl Into<String>) -> Self {
        Self {
            name: name.into(),
            topic: topic.into(),
            ..Self::default()
        }
    }

    /// The request that continues item `name` (`/research continue`, R-48
    /// review).
    ///
    /// The run keeps the options it was started with: the recorded
    /// `invocation`, when there is one and it parses, supplies the mode,
    /// depth, format and every other option, so a supervisor or competitive
    /// run resumes as one (and finds its own checkpoint) instead of as a
    /// default tiered run. The plan's `topic`, which carries any follow-up,
    /// replaces the recorded topic; `name` and `title` are the item's.
    ///
    /// Clarification is always off: the CLI and HTTP continue paths have no
    /// way to ask the question, and the resumed topic is the one the item
    /// already ran on, so a recorded `--clarify` or `research.clarify` must
    /// not stop the run with `NeedsClarification`.
    ///
    /// The recorded `--from-url` / `--from-file` seeds are dropped: seeds are
    /// read before the checkpoint, so replaying them would fetch every URL
    /// and re-extract every file on each continue, and a page now gone or a
    /// path relative to another directory would abort a run that can resume.
    ///
    /// # Arguments
    ///
    /// * `name` - the item name.
    /// * `title` - the item title.
    /// * `topic` - the resumed plan's topic.
    /// * `recorded` - the item's recorded invocation, if any.
    #[must_use]
    pub fn for_continue(name: &str, title: &str, topic: &str, recorded: Option<&str>) -> Self {
        let mut req = recorded
            .and_then(|line| match Self::from_invocation(line) {
                Ok(req) => Some(req),
                Err(e) => {
                    // The run still continues, with default options; say why.
                    tracing::warn!(
                        item = name,
                        error = %e,
                        "recorded invocation does not parse; continuing with defaults"
                    );
                    None
                }
            })
            .unwrap_or_default();
        req.name = name.to_string();
        req.clarify = Some(false);
        req.from_urls.clear();
        req.from_files.clear();
        // Membership lives in the item's frontmatter, which a move changes;
        // `None` keeps whatever collection the item is in now instead of the
        // one it was created with.
        req.collection = None;
        req.title = Some(title.to_string());
        req.topic = topic.to_string();
        req
    }

    /// The run that `/research update` starts for `item`: its recorded command, or
    /// that command as a tracker with `--type track`.
    ///
    /// Call it with the item as it is on disk while its run claim is held. A
    /// tracker is updated as usual, whatever `track` holds: its list is settled, so
    /// properties given for it are only named in [`Self::dropped_options`].
    ///
    /// # Arguments
    /// * `root` - the research root.
    /// * `item` - the item. Its name, title and collection are used in place of
    ///   the recorded ones.
    /// * `track` - what `--type track` came with, when it was given.
    ///
    /// # Errors
    /// Why the item cannot be updated: it has no recorded command or one that
    /// cannot be read, or `track` is given and it is not a finished report.
    pub fn for_update(
        root: &Path,
        item: &ResearchItem,
        track: Option<&TrackFrom>,
    ) -> std::result::Result<Self, UpdateRefusal> {
        let name = item.name.as_str();
        let unused = track
            .is_some_and(|track| item.kind == ResearchKind::Track && !track.properties.is_empty());
        // An update of a tracker, with nothing to turn into one.
        let track = track.filter(|_| item.kind != ResearchKind::Track);
        if track.is_some() {
            if let Some(refusal) = type_change_refusal(item.kind, ResearchKind::Track, name) {
                return Err(UpdateRefusal::TypeStays(refusal));
            }
            match item.status {
                ResearchStatus::Complete | ResearchStatus::Archived => {}
                ResearchStatus::Draft | ResearchStatus::InProgress => {
                    return Err(UpdateRefusal::NotFinished(name.to_string()));
                }
            }
        }
        let recorded = item
            .invocation
            .as_deref()
            .ok_or_else(|| UpdateRefusal::NoCommand(name.to_string()))?;
        let mut req =
            Self::from_invocation(recorded).map_err(|source| UpdateRefusal::Unreadable {
                name: name.to_string(),
                source,
            })?;
        if unused {
            req.dropped_options = vec![PROPERTY_FLAG.to_string()];
        }
        req.name = name.to_string();
        req.title = Some(item.title.clone());
        if let Some(track) = track {
            // A report made from a page or a file can have recorded no topic.
            if req.topic.trim().is_empty() {
                req.topic.clone_from(&item.topic);
            }
            let (tracker, dropped) = req.into_tracker(track);
            req = tracker;
            req.dropped_options = dropped;
        }
        // After the type is settled: a tracker takes less from a collection.
        crate::collection::apply_current(root, item.collection.as_deref(), &mut req);
        Ok(req)
    }

    /// The flags of the options given that only a report takes, which are those
    /// that `--type compare` and `--type track` refuse (spec section 11).
    #[must_use]
    pub fn report_only_flags(&self) -> Vec<&'static str> {
        given_report_flags([
            self.mode.is_some(),
            self.tier.is_some(),
            self.output_format.is_some(),
            self.iterations.is_some(),
            self.chapter_count.is_some(),
            self.template.is_some(),
            self.brief.is_some(),
            self.review_plan,
            self.clarify == Some(true),
            self.max_queries.is_some(),
            self.max_findings.is_some(),
            !self.from_urls.is_empty(),
            !self.from_files.is_empty(),
            self.use_local,
            self.use_specs,
            self.sources_dir.is_some(),
            self.max_local_sources.is_some(),
            self.local_concurrency.is_some(),
            self.local_phase_timeout_secs.is_some(),
        ])
    }

    /// This report's request as one for a tracker on the same topic, with a
    /// recorded command that replays it.
    ///
    /// # Arguments
    /// * `from` - what to watch, and whether to review that.
    ///
    /// # Returns
    /// The request, and the flags of the options it does not take, which are
    /// those that `--type track` refuses.
    #[must_use]
    pub fn into_tracker(self, from: &TrackFrom) -> (Self, Vec<String>) {
        let dropped = self.report_only_flags();
        let dropped = dropped.into_iter().map(str::to_string).collect();
        // Taken apart in full, so that a new option must be put on one side: those
        // that are `_` here are in `report_only_flags`.
        let Self {
            name,
            topic,
            title,
            from_urls: _,
            from_files: _,
            sources_dir: _,
            template: _,
            depth,
            tier: _,
            chapter_count: _,
            iterations: _,
            output_format: _,
            use_local: _,
            use_specs: _,
            use_low_relevance,
            papers,
            use_pdf,
            open_access_recovery,
            fetch_concurrency,
            local_concurrency: _,
            fetch_timeout_secs,
            web_phase_timeout_secs,
            local_phase_timeout_secs: _,
            search_max_retries,
            search_retry_base_delay_ms,
            max_web_results,
            max_search_calls,
            max_queries: _,
            max_local_sources: _,
            max_synthesis_sources,
            max_concepts,
            max_findings: _,
            summarization_model,
            mode: _,
            max_concurrent_research_units,
            clarify,
            brief: _,
            research_model,
            compression_model,
            final_report_model,
            evaluate,
            review_plan: _,
            collection,
            tags,
            url_cloak,
            ignore_site_rules,
            max_age,
            domain_filter,
            invocation: _,
            recipe: _,
            ignored_settings,
            dropped_options: _,
        } = self;
        let mut tracker = Self {
            name,
            topic,
            title,
            depth,
            use_low_relevance,
            papers,
            use_pdf,
            open_access_recovery,
            fetch_concurrency,
            fetch_timeout_secs,
            web_phase_timeout_secs,
            search_max_retries,
            search_retry_base_delay_ms,
            max_web_results,
            max_search_calls,
            max_synthesis_sources,
            max_concepts,
            summarization_model,
            max_concurrent_research_units,
            clarify: clarify.filter(|asks| !asks),
            research_model,
            compression_model,
            final_report_model,
            evaluate,
            collection,
            tags,
            url_cloak,
            ignore_site_rules,
            max_age,
            domain_filter,
            recipe: RecipeOptions {
                kind: ResearchKind::Track,
                alternatives: Vec::new(),
                properties: from.properties.clone(),
                no_review: from.no_review,
            },
            ignored_settings,
            ..Self::default()
        };
        tracker.invocation = Some(tracker.tracker_command());
        (tracker, dropped)
    }

    /// The `/research create` line that [`Self::from_invocation`] reads this
    /// tracker's request from again. The options a tracker does not take are not
    /// in it.
    fn tracker_command(&self) -> String {
        let name = &self.name;
        let topic = quote_recorded_value(&self.topic);
        let mut line = format!("/research create {name} {topic} --type track");
        let mut switch = |flag: &str, on: bool| {
            if on {
                line.push(' ');
                line.push_str(flag);
            }
        };
        switch("--no-review", self.recipe.no_review);
        switch("--use-low-relevance", self.use_low_relevance);
        switch("--papers", self.papers);
        switch("--use-pdf", self.use_pdf);
        switch("--oa-enable", self.open_access_recovery == Some(true));
        switch("--no-oa", self.open_access_recovery == Some(false));
        switch("--no-clarify", self.clarify == Some(false));
        switch("--evaluate", self.evaluate == Some(true));
        switch("--url-cloak", self.url_cloak);
        switch("--ignore-site-rules", self.ignore_site_rules);
        switch("--prefer-sites", self.domain_filter.prefer);

        let mut value = |flag: &str, value: Option<String>| {
            if let Some(value) = value {
                line.push_str(&format!(" {flag} {}", quote_recorded_value(&value)));
            }
        };
        for property in &self.recipe.properties {
            value("--property", Some(property.clone()));
        }
        value("--depth", self.depth.clone());
        value("--age", self.max_age.map(|span| span.to_string()));
        for site in &self.domain_filter.include {
            value("--site", Some(site.clone()));
        }
        for site in &self.domain_filter.exclude {
            value("--exclude-site", Some(site.clone()));
        }
        value("--collection", self.collection.clone());
        for tag in &self.tags {
            value("--tag", Some(tag.clone()));
        }
        value("--summarization-model", self.summarization_model.clone());
        value("--research-model", self.research_model.clone());
        value("--compression-model", self.compression_model.clone());
        value("--final-report-model", self.final_report_model.clone());
        for (flag, number) in [
            ("--fetch-concurrency", self.fetch_concurrency),
            ("--max-web-results", self.max_web_results),
            ("--max-search-calls", self.max_search_calls),
            ("--max-synthesis-sources", self.max_synthesis_sources),
            ("--max-concepts", self.max_concepts),
            (
                "--max-concurrent-research-units",
                self.max_concurrent_research_units,
            ),
        ] {
            value(flag, number.map(|number| number.to_string()));
        }
        for (flag, number) in [
            ("--fetch-timeout-secs", self.fetch_timeout_secs),
            ("--web-phase-timeout-secs", self.web_phase_timeout_secs),
            (
                "--search-max-retries",
                self.search_max_retries.map(u64::from),
            ),
            (
                "--search-retry-base-delay-ms",
                self.search_retry_base_delay_ms,
            ),
        ] {
            value(flag, number.map(|number| number.to_string()));
        }
        line
    }

    /// Rebuild a [`ResearchRunRequest`] from a recorded front-end invocation
    /// string so `/research update` can replay the original run.
    ///
    /// Three invocation grammars are recognized (see the `invocation` field
    /// documentation):
    ///
    /// - CLI argv (recorded verbatim): `<binary> research create <name> ...`
    /// - TUI slash command: `/research create <name> ...`
    /// - HTTP summary: `POST /research <name> "topic" --flag ...` (the `create`
    ///   verb is implied and inserted).
    ///
    /// The returned request keeps `invocation` set to the recorded command so
    /// a replayed run re-stamps the original invocation rather than the
    /// `update` command that triggered it. `title` is intentionally left
    /// `None`; callers derive it from the stored item.
    ///
    /// # Errors
    ///
    /// Returns [`InvocationParseError`] when the string is empty, does not
    /// describe a `create` run, or lacks an item name.
    pub fn from_invocation(invocation: &str) -> std::result::Result<Self, InvocationParseError> {
        let trimmed = invocation.trim();
        if trimmed.is_empty() {
            return Err(InvocationParseError::Empty);
        }
        let command = normalize_invocation(trimmed);
        let parsed = crate::cli::ResearchCliCommand::parse_recorded(&command);
        let recipe = parsed
            .recipe_options()
            .map_err(InvocationParseError::InvalidArgument)?;
        match parsed {
            crate::cli::ResearchCliCommand::Create {
                name,
                topic,
                from_urls,
                from_files,
                iterations,
                depth,
                tier,
                chapter_count,
                mode,
                summarization_model,
                research_model,
                compression_model,
                final_report_model,
                max_concurrent_research_units,
                clarify,
                format,
                sources_dir,
                template,
                fetch_concurrency,
                use_local,
                use_specs,
                use_low_relevance,
                papers,
                use_pdf,
                oa_recovery,
                fetch_timeout_secs,
                local_concurrency,
                web_phase_timeout_secs,
                local_phase_timeout_secs,
                search_max_retries,
                search_retry_base_delay_ms,
                max_web_results,
                max_search_calls,
                max_queries,
                max_local_sources,
                max_synthesis_sources,
                max_concepts,
                max_findings,
                brief,
                evaluate,
                review_plan,
                collection,
                tags,
                url_cloak,
                ignore_site_rules,
                max_age,
                domain_filter,
                research_type: _,
                alternatives: _,
                properties: _,
                no_review: _,
            } => {
                if name.is_empty() {
                    return Err(InvocationParseError::MissingName);
                }
                Ok(Self {
                    name,
                    topic,
                    title: None,
                    from_urls,
                    from_files,
                    sources_dir,
                    template,
                    depth,
                    tier,
                    chapter_count,
                    iterations,
                    output_format: format,
                    use_local,
                    use_specs,
                    use_low_relevance,
                    papers,
                    use_pdf,
                    open_access_recovery: oa_recovery,
                    fetch_concurrency,
                    local_concurrency,
                    fetch_timeout_secs,
                    web_phase_timeout_secs,
                    local_phase_timeout_secs,
                    search_max_retries,
                    search_retry_base_delay_ms,
                    max_web_results,
                    max_search_calls,
                    max_queries,
                    max_local_sources,
                    max_synthesis_sources,
                    max_concepts,
                    max_findings,
                    summarization_model,
                    mode,
                    max_concurrent_research_units,
                    clarify,
                    brief,
                    research_model,
                    compression_model,
                    final_report_model,
                    // Omitted -> None, so `research.evaluate.enabled` applies.
                    evaluate: evaluate.then_some(true),
                    review_plan,
                    collection,
                    tags,
                    url_cloak,
                    ignore_site_rules,
                    max_age,
                    domain_filter,
                    // Keep the recorded command verbatim so the replayed run
                    // re-stamps the original invocation in frontmatter.
                    invocation: Some(trimmed.to_string()),
                    recipe,
                    ignored_settings: Vec::new(),
                    dropped_options: Vec::new(),
                })
            }
            crate::cli::ResearchCliCommand::Invalid(diagnostic)
                if diagnostic == crate::cli::CREATE_MISSING_NAME =>
            {
                Err(InvocationParseError::MissingName)
            }
            crate::cli::ResearchCliCommand::Invalid(diagnostic) => {
                Err(InvocationParseError::InvalidArgument(diagnostic))
            }
            crate::cli::ResearchCliCommand::Unknown(verb) => {
                Err(InvocationParseError::NotCreate(verb))
            }
            _ => Err(InvocationParseError::NotCreate(
                "a non-create research command".to_string(),
            )),
        }
    }
}

/// The option that a tracker, whose list is settled, does not use.
pub(crate) const PROPERTY_FLAG: &str = "--property";

/// Why [`ResearchRunRequest::for_update`] refuses an item, in the words of the
/// typed command. Another front end can match on it to use its own.
#[derive(Debug, Error)]
pub enum UpdateRefusal {
    /// The item cannot get the type asked for.
    #[error("{0}")]
    TypeStays(String),
    /// The report of the item named is not finished, so it cannot become a tracker.
    #[error(
        "the report of research/{0} is not finished: run `/research update {0}` first, and \
         then turn it into a tracker"
    )]
    NotFinished(String),
    /// The item named has no recorded command.
    #[error(
        "research/{0} has no invocation recorded in its frontmatter; only runs created with \
         an invocation-aware front-end can be replayed"
    )]
    NoCommand(String),
    /// The recorded command cannot be read.
    #[error("cannot replay research/{name}: {source}")]
    Unreadable {
        /// The item.
        name: String,
        /// Why.
        source: InvocationParseError,
    },
}

impl From<UpdateRefusal> for String {
    fn from(refusal: UpdateRefusal) -> Self {
        refusal.to_string()
    }
}

/// Errors surfaced when replaying a recorded invocation string
/// ([`ResearchRunRequest::from_invocation`]).
#[derive(Debug, Error)]
pub enum InvocationParseError {
    /// The recorded invocation was empty.
    #[error("recorded invocation is empty; nothing to replay")]
    Empty,
    /// The recorded invocation is not a `create` run (only create runs can
    /// be replayed).
    #[error(
        "recorded invocation is {0}, not a research create command; \
         only create runs can be replayed"
    )]
    NotCreate(String),
    /// The recorded create command carried no research item name.
    #[error("recorded invocation has no research item name")]
    MissingName,
    /// The recorded create command carried an argument value that does not
    /// parse (for example a malformed `--age` span or a non-numeric limit).
    #[error("recorded invocation has an invalid argument: {0}")]
    InvalidArgument(String),
}

/// Normalize a recorded invocation to the shared `create ...` grammar used by
/// [`crate::cli::ResearchCliCommand::parse`].
///
/// - TUI slash form `/research create ...` keeps its verb and drops the prefix.
/// - HTTP summary form `POST /research <name> ...` has the `create` verb
///   inserted.
/// - CLI argv form `<binary> research create ...` skips every leading token up
///   to and including the `research` subcommand token, so any binary path
///   (including paths containing spaces) is handled.
fn normalize_invocation(invocation: &str) -> String {
    let trimmed = invocation.trim();
    if let Some(rest) = trimmed.strip_prefix("/research ") {
        return rest.to_string();
    }
    if let Some(rest) = trimmed.strip_prefix("POST /research ") {
        return format!("create {rest}");
    }
    let first_token = trimmed.split(' ').next().unwrap_or_default();
    if first_token == "create" {
        // Already in the shared parser grammar.
        return trimmed.to_string();
    }
    // CLI argv form: skip leading tokens until the `research` subcommand.
    let mut rest = trimmed;
    while let Some((head, tail)) = rest.split_once(' ') {
        if head == "research" {
            return tail.to_string();
        }
        rest = tail;
    }
    // Unrecognized form; return as-is so the shared parser reports it.
    rest.to_string()
}

/// The `research` settings a run with no per-run flags uses: `config`'s
/// `research` block with every tuning knob and `clarify` filled in from the
/// built-in defaults where `codemason.json` leaves it unset.
///
/// `/research config` prints this, so an unset knob shows the value a run
/// takes instead of being left out. Knobs with no built-in value (no cap)
/// stay unset. The values come from [`build_session_config`], so the two
/// cannot disagree.
///
/// # Arguments
/// * `config` - the loaded `codemason.json` configuration.
///
/// # Returns
/// The effective settings.
#[must_use]
pub fn effective_research_settings(
    config: &codemason_config::Config,
) -> codemason_config::ResearchConfig {
    let session = build_session_config(&ResearchRunRequest::default(), Some(config));
    let mut research = config.research.clone();
    let limits = &mut research.limits;
    limits.fetch_concurrency = Some(session.web.fetch_concurrency);
    limits.fetch_timeout_secs = Some(session.web.fetch_timeout_secs);
    limits.web_phase_timeout_secs = session.web.web_phase_timeout_secs;
    limits.max_search_calls = session.web.max_search_calls;
    limits.local_concurrency = Some(session.local.local_concurrency);
    limits.local_phase_timeout_secs = session.local.local_phase_timeout_secs;
    limits.max_local_sources = Some(session.effective_local_budget());
    limits.max_synthesis_sources = session.analysis.max_synthesis_sources;
    limits.search_max_retries = Some(session.resilience.search_max_retries);
    limits.search_retry_base_delay_ms = Some(session.resilience.search_retry_base_delay_ms);
    research.clarify = Some(session.clarify);
    research
}

/// Build a fully populated [`SessionConfig`] from a front-end request.
///
/// Explicit fields in `req` take precedence. When a field is `None`/`false`, the
/// configured `codemason.json` `research.*` value is used (open-access
/// recovery, `clarify`, `models.*`, and the `limits.*` concurrency, timeout,
/// retry and source-cap knobs), and otherwise the crate-wide default.
///
/// Mode-aware defaults: a `competitive` run without an explicit
/// `--format` defaults to `comparison-table`.
///
/// `app_config` is the loaded `codemason.json` configuration, when available.
/// When `None`, open-access recovery defaults to disabled and the default OA
/// minimum length is used.
#[must_use]
pub fn build_session_config(
    req: &ResearchRunRequest,
    app_config: Option<&codemason_config::Config>,
) -> SessionConfig {
    let cfg_research = app_config.map(|c| &c.research);

    // Concept and finding limits: an explicit per-run flag wins; otherwise the
    // configured `research.max_concepts` / `research.max_findings`; otherwise
    // the built-in default (FR-012, FR-014, FR-017).
    let max_concepts = req.max_concepts.unwrap_or_else(|| {
        cfg_research
            .map(|r| r.max_concepts)
            .unwrap_or(crate::limits::DEFAULT_MAX_CONCEPTS)
    });
    let max_findings = req.max_findings.unwrap_or_else(|| {
        cfg_research
            .map(|r| r.max_findings)
            .unwrap_or(crate::limits::DEFAULT_MAX_FINDINGS)
    });
    let max_queries = req.max_queries.unwrap_or_else(|| {
        cfg_research
            .map(|r| r.max_queries)
            .unwrap_or(crate::web_gatherer::DEFAULT_MAX_QUERIES)
    });

    // R-47: a per-run flag wins; otherwise `research.limits.*`; otherwise
    // the built-in default.
    let limits = cfg_research.map(|r| r.limits.clone()).unwrap_or_default();

    let tier = req
        .tier
        .as_deref()
        .and_then(Tier::parse)
        .unwrap_or(Tier::Full);

    let mode = req
        .mode
        .as_deref()
        .and_then(ResearchMode::parse)
        .unwrap_or(ResearchMode::Tiered);

    // `--mode competitive` implies `--format comparison-table` unless the
    // caller supplied an explicit `--format` (which always wins).
    let output_format = match req.output_format.as_deref() {
        Some(s) => OutputFormat::parse(s).unwrap_or(OutputFormat::Report),
        None if mode == ResearchMode::Competitive => OutputFormat::ComparisonTable,
        None => OutputFormat::Report,
    };

    let mut session = SessionConfig {
        input: InputConfig {
            topic: req.topic.clone(),
            from_urls: req.from_urls.clone(),
            from_files: req.from_files.iter().map(PathBuf::from).collect(),
            sources_dir: req.sources_dir.as_ref().map(PathBuf::from),
        },
        output: OutputConfig {
            template: req.template.clone(),
            output_format,
            url_cloak: req.url_cloak,
        },
        web: WebConfig {
            // 0 = derive the effective budget from the selected depth (see
            // `SessionConfig::effective_web_budget`); an explicit
            // `--max-web-results` always wins.
            max_web_results: req.max_web_results.or(limits.max_web_results).unwrap_or(0),
            fetch_concurrency: req
                .fetch_concurrency
                .or(limits.fetch_concurrency)
                .unwrap_or(DEFAULT_FETCH_CONCURRENCY),
            fetch_timeout_secs: req
                .fetch_timeout_secs
                .or(limits.fetch_timeout_secs)
                .unwrap_or(DEFAULT_FETCH_TIMEOUT.as_secs()),
            use_low_relevance: req.use_low_relevance,
            // Precedence: scholarly engines are excluded unless the per-run
            // `--papers` flag opts them back in. The `research.
            // exclude_academic_engines` config setting only records the
            // exclusion; scholarly engines are already off by default, so the
            // setting has no additional effect on a run.
            disable_scholarly: !req.papers,
            ignore_site_rules: req.ignore_site_rules,
            use_pdf_web_sources: req.use_pdf,
            web_phase_timeout_secs: req
                .web_phase_timeout_secs
                .or(limits.web_phase_timeout_secs)
                .or(Some(DEFAULT_WEB_PHASE_TIMEOUT_SECS)),
            max_search_calls: req.max_search_calls.or(limits.max_search_calls),
            max_queries,
            pages_per_query: None,
            max_age: req.max_age,
            domain_filter: req.domain_filter.clone(),
        },
        local: LocalConfig {
            // A configured 0 reads as unset: it would keep no local source
            // (the gatherer refuses a zero limit) rather than lift the cap.
            // 0 = derive the effective budget from the selected depth (see
            // `SessionConfig::effective_local_budget`); an explicit
            // `--max-local-sources` always wins.
            max_local_sources: req
                .max_local_sources
                .or(limits.max_local_sources.filter(|n| *n > 0))
                .unwrap_or(0),
            disable_local: !req.use_local,
            disable_specs: !req.use_specs,
            local_concurrency: req
                .local_concurrency
                .or(limits.local_concurrency)
                .unwrap_or(DEFAULT_LOCAL_CONCURRENCY),
            local_phase_timeout_secs: req
                .local_phase_timeout_secs
                .or(limits.local_phase_timeout_secs),
        },
        analysis: AnalysisConfig {
            depth: req.depth.as_deref().and_then(Depth::parse),
            iterations: req.iterations,
            // As above: a configured 0 would send synthesis no sources.
            max_synthesis_sources: req
                .max_synthesis_sources
                .or(limits.max_synthesis_sources.filter(|n| *n > 0)),
            max_concepts,
            max_findings,
            summarization_model: req
                .summarization_model
                .clone()
                .or_else(|| cfg_research.and_then(|r| r.models.summarization_model.clone())),
            contradiction: None,
        },
        resilience: ResilienceConfig {
            search_max_retries: req
                .search_max_retries
                .or(limits.search_max_retries)
                .unwrap_or(DEFAULT_SEARCH_MAX_RETRIES),
            search_retry_base_delay_ms: req
                .search_retry_base_delay_ms
                .or(limits.search_retry_base_delay_ms)
                .unwrap_or(DEFAULT_SEARCH_RETRY_BASE_DELAY_MS),
            // Precedence: explicit `--oa-enable` / `--no-oa` wins; otherwise
            // the configured `research.open_access_recovery`; otherwise off.
            open_access_recovery: req.open_access_recovery.unwrap_or_else(|| {
                cfg_research
                    .map(|r| r.open_access_recovery)
                    .unwrap_or(false)
            }),
            contact_email: cfg_research.and_then(|r| r.contact_email.clone()),
            oa_min_full_text_chars: cfg_research
                .map(|r| r.oa_min_full_text_chars)
                .unwrap_or(DEFAULT_OA_MIN_FULL_TEXT_CHARS),
        },
        engine: RunEngineConfig {
            tier,
            mode,
            chapter_count: req
                .chapter_count
                .unwrap_or(crate::chapter::DEFAULT_CHAPTER_COUNT),
            // Precedence: `--max-concurrent-research-units`, then the configured
            // `research.supervisor.max_concurrent_research_units`, then the
            // built-in default.
            max_concurrent_research_units: req.max_concurrent_research_units.unwrap_or_else(|| {
                cfg_research
                    .map(|r| r.supervisor.max_concurrent_research_units)
                    .unwrap_or(crate::supervisor::DEFAULT_MAX_CONCURRENT_RESEARCH_UNITS)
            }),
        },
        clarify: req
            .clarify
            .or_else(|| cfg_research.and_then(|r| r.clarify))
            .unwrap_or(false),
        brief: req.brief.clone(),
        invocation: req.invocation.clone(),
        // A per-run `--*-model` flag wins over the configured
        // `research.models.*` override for the same phase.
        models: ModelConfig {
            research_model: req
                .research_model
                .clone()
                .or_else(|| cfg_research.and_then(|r| r.models.research_model.clone())),
            compression_model: req
                .compression_model
                .clone()
                .or_else(|| cfg_research.and_then(|r| r.models.compression_model.clone())),
            final_report_model: req
                .final_report_model
                .clone()
                .or_else(|| cfg_research.and_then(|r| r.models.final_report_model.clone())),
        },
        // An explicit per-run setting wins; otherwise `research.evaluate.enabled`.
        evaluate: req
            .evaluate
            .unwrap_or_else(|| cfg_research.is_some_and(|r| r.evaluate.enabled)),
        // A fresh run gathers; `continue` opts in to the checkpoint (R-21).
        resume: false,
        recipe: req.recipe.clone(),
        ignored_settings: req.ignored_settings.clone(),
        dropped_options: req.dropped_options.clone(),
        review_plan: req.review_plan,
        review_plan_timeout_secs: 0,
        collection: req.collection.clone(),
        tags: req.tags.clone(),
    };
    apply_depth_plan(&mut session, req, &limits);
    session
}

/// Set a report's limits from the depth table ([`report_plan`]), and the web
/// time of a comparison or a tracker from its own ([`compare_plan`],
/// [`track_plan`]).
///
/// Each number is the typed flag, else the `research.limits` value, else the
/// table's. `config` already holds the first two, or today's default. Standard
/// is that default, and a run without `--depth` is standard, so only shallow
/// and deep change anything. Supervisor and competitive runs, and the other
/// research types, do not use the report's table.
fn apply_depth_plan(
    config: &mut SessionConfig,
    req: &ResearchRunRequest,
    limits: &codemason_config::ResearchLimitsConfig,
) {
    let depth = config.analysis.depth.unwrap_or(Depth::Standard);
    let recipe_web_secs = match config.recipe.kind {
        ResearchKind::Report => None,
        ResearchKind::Compare => Some(compare_plan(depth).web_secs),
        ResearchKind::Track => Some(track_plan(depth).web_secs),
    };
    if let Some(web_secs) = recipe_web_secs {
        // The other limits of a recipe are read from its table as it runs.
        config.web.web_phase_timeout_secs = req
            .web_phase_timeout_secs
            .or(limits.web_phase_timeout_secs)
            .or(Some(web_secs));
        return;
    }
    if config.engine.mode != ResearchMode::Tiered {
        return;
    }
    let Some(depth) = config.analysis.depth else {
        return;
    };
    let plan = report_plan(depth);
    if req.tier.as_deref().and_then(Tier::parse).is_none() {
        config.engine.tier = plan.tier;
    }
    config.web.web_phase_timeout_secs = req
        .web_phase_timeout_secs
        .or(limits.web_phase_timeout_secs)
        .or(Some(plan.web_secs));
    match depth {
        Depth::Shallow => {
            config.web.pages_per_query = plan.pages_per_query;
            // `research.max_queries` and `research.max_findings` always hold a
            // value, so the smaller of it and the table applies; 0 (unbounded)
            // is the larger. A typed flag wins outright.
            let smaller = |configured: usize, table: usize| match configured {
                0 => table,
                n => n.min(table),
            };
            if req.max_queries.is_none() {
                config.web.max_queries = smaller(config.web.max_queries, plan.max_queries);
            }
            if req.max_findings.is_none() {
                config.analysis.max_findings =
                    smaller(config.analysis.max_findings, plan.max_findings);
            }
        }
        Depth::Standard | Depth::Deep => {}
    }
}

#[cfg(test)]
#[path = "../tests/inline/run_request_tests.rs"]
mod tests;

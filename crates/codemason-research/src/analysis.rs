//! Source analysis engine - turns gathered evidence into a structured
//! `AnalysisResult` using an LLM.
//!
//! The default [`LlmAnalysisEngine`] sends a single synthesis prompt to the
//! configured provider/model. The prompt asks for five sections that map
//! directly to the `RESEARCH.md` structure:
//!
//! - Executive Summary
//! - Top 10 Implications
//! - Findings
//! - In-Project Cross-References
//! - Open Questions
//!
//! A [`NoopAnalysisEngine`] is provided so callers can disable synthesis or use
//! the legacy mechanical fallback.

use crate::document::CrossReference;
use crate::item::strip_control_chars;
use crate::run_config::OutputFormat;
use crate::source::Source;
use chrono::{DateTime, Utc};
use codemason_llm::llm::{ChatContent, ChatMessage, ChatRequest, StreamEvent};
use codemason_llm::provider::ProviderRegistry;
use futures::StreamExt;
use regex::Regex;
use std::collections::HashMap;
use std::sync::Arc;
use std::sync::OnceLock;

mod numbering;
mod parser;
mod prompt;

pub(crate) use numbering::FindingNumbers;
use parser::parse_analysis_response_with_outcome;
use prompt::SynthesisPromptBuilder;

/// One captured source plus its body text, ready to be fed into the synthesis
/// prompt. Web bodies are the fetched page text; local bodies are excerpts;
/// spec bodies are the spec title.
#[derive(Debug, Clone)]
pub struct SourceBody {
    /// Reference number matching the position in the source list (1-based).
    pub index: usize,
    /// Type string: `web`, `local`, `spec`, `other`.
    pub kind: String,
    /// Title or label for the source.
    pub title: String,
    /// URL or project-relative path.
    pub path_or_url: String,
    /// Relevance note (for local/spec sources).
    pub relevance: String,
    /// Body text of the source, already truncated/fenced by the gatherers.
    pub body: String,
    /// Publication date parsed from the source's embedded metadata, when
    /// available. Populated by [`build_source_bodies`] from
    /// [`Source::published_at`]. `None` for local/spec sources and for web
    /// sources that did not expose a parseable publication date. Surfaced in
    /// the synthesis prompt (T-003) so the model can produce the
    /// **Sources Cited / Date Spread** paragraph.
    pub published_at: Option<DateTime<Utc>>,
    /// Author name extracted from the source's embedded metadata, when
    /// available. Populated by [`build_source_bodies`] from
    /// [`Source::author`]. `None` for local/spec sources and for web sources
    /// that did not expose parseable author information. Surfaced in the
    /// synthesis prompt so the model can credit authors in citations.
    pub author: Option<String>,
}

/// Structured result returned by an analysis engine.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct AnalysisResult {
    /// One-paragraph synthesis of the gathered evidence.
    pub summary: String,
    /// Numbered findings. Each entry is the markdown body of one finding.
    pub findings: Vec<String>,
    /// Top-ranked practical implications derived from the findings. The LLM
    /// is asked to produce exactly five numbered entries; fewer may be present
    /// when the model output is malformed or the mechanical fallback is used.
    pub top_implications: Vec<String>,
    /// In-project files that are relevant, with one-line notes.
    pub cross_references: Vec<CrossReference>,
    /// Bulleted open questions for further investigation.
    pub open_questions: Vec<String>,
}

/// Abstraction over analysis implementations.
#[async_trait::async_trait]
pub trait AnalysisEngine: Send + Sync {
    /// Analyze the provided sources and topic, returning structured content.
    async fn analyze(&self, topic: &str, sources: &[SourceBody]) -> anyhow::Result<AnalysisResult>;

    /// Marker used by [`crate::session::ResearchSession`] to distinguish the
    /// no-op engine from real LLM engines without resorting to fragile
    /// `Any` downcasting tricks. Defaults to `false`; only
    /// [`NoopAnalysisEngine`] overrides it to `true`.
    fn is_noop_marker(&self) -> bool {
        false
    }

    /// Validate that the engine's configured provider/model is available
    /// before the expensive gathering phase runs. The default implementation
    /// succeeds; LLM-backed engines override this to check the provider
    /// registry.
    fn validate_provider(&self) -> anyhow::Result<()> {
        Ok(())
    }

    /// Return an engine instance configured with the supplied research brief.
    ///
    /// Implementations must override this; the trait provides no default
    /// because a silently-ignored brief (the previous no-op default) broke
    /// mock-engine tests that expected the brief to reach
    /// [`analyze_with_outcome`][Self::analyze_with_outcome]. Requiring the
    /// method makes the compiler enforce what the old `unimplemented!()`
    /// panic enforced at runtime.
    fn with_brief(&self, brief: Option<String>) -> Arc<dyn AnalysisEngine>;

    /// Analyze the provided sources and topic, returning structured content
    /// plus an [`AnalysisOutcome`] that tells the caller whether the result
    /// came from a clean LLM parse or from the deterministic fallback path
    /// (FR-005 / T-005).
    ///
    /// The default implementation delegates to `analyze` and
    /// tags the result [`AnalysisOutcome::Llm`]. Engines that perform their
    /// own malformed-output detection (e.g. [`LlmAnalysisEngine`]) override
    /// this to surface [`AnalysisOutcome::FallbackEmpty`] when the model
    /// output cannot be parsed into the required structure.
    async fn analyze_with_outcome(
        &self,
        topic: &str,
        sources: &[SourceBody],
    ) -> anyhow::Result<(AnalysisResult, AnalysisOutcome)> {
        let result = self.analyze(topic, sources).await?;
        Ok((result, AnalysisOutcome::Llm))
    }

    /// Condense one fetched page body for the page summarizer.
    ///
    /// The default implementation reports that the engine cannot summarize
    /// pages; [`LlmAnalysisEngine`] overrides it. Having this on the trait
    /// lets a per-provider engine built by the session's
    /// [`AnalysisEngineFactory`](crate::AnalysisEngineFactory) be summarised
    /// with its own provider's credentials.
    async fn summarize_page(
        &self,
        _url: &str,
        _body: &str,
        _max_tokens: u32,
    ) -> anyhow::Result<String> {
        anyhow::bail!("this analysis engine cannot summarize pages")
    }
}

/// Outcome of an analysis pass, surfaced by
/// [`AnalysisEngine::analyze_with_outcome`]. Mirrors the user-facing
/// `crate::session::SynthesizeOutcome` but lives in `analysis.rs` so the
/// engine can return it without a circular dependency on `session.rs`.
/// `session.rs` maps this to `SynthesizeOutcome` when emitting the
/// `SynthesizeResult` event.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum AnalysisOutcome {
    /// The model produced a structured [`AnalysisResult`] that parsed cleanly.
    Llm,
    /// The model output was empty or could not be parsed into the required
    /// structure; the deterministic mechanical fallback supplied the
    /// summary/findings (FR-005).
    FallbackEmpty,
    /// The LLM-backed engine returned an error (no key, network failure, ...)
    /// and the mechanical fallback supplied the summary/findings. Surfaced by
    /// `session.rs` mapping an `Err` from `AnalysisEngine::analyze` to
    /// `SynthesizeOutcome::FallbackError`; engines that override
    /// [`AnalysisEngine::analyze_with_outcome`] generally return
    /// [`AnalysisOutcome::FallbackEmpty`] instead.
    FallbackError,
    /// The model's structured answer parsed cleanly but was cut off (by its
    /// token limit, a full context window or a content filter), so its later
    /// sections may be missing. Reported as
    /// an LLM synthesis with a warning rather than silently (R-16).
    LlmTruncated,
}

/// Analysis engine that returns empty/default content, preserving the legacy
/// mechanical summary/finding behavior.
#[derive(Debug, Default, Clone, Copy)]
pub struct NoopAnalysisEngine;

#[async_trait::async_trait]
impl AnalysisEngine for NoopAnalysisEngine {
    async fn analyze(
        &self,
        _topic: &str,
        _sources: &[SourceBody],
    ) -> anyhow::Result<AnalysisResult> {
        Ok(AnalysisResult::default())
    }

    fn with_brief(&self, _brief: Option<String>) -> Arc<dyn AnalysisEngine> {
        // No-op engines cannot use a brief; return a new Arc wrapping the
        // same value so the trait contract is satisfied without mutating state.
        Arc::new(*self)
    }

    fn is_noop_marker(&self) -> bool {
        true
    }

    fn validate_provider(&self) -> anyhow::Result<()> {
        Ok(())
    }
}

/// LLM-backed analysis engine.
#[derive(Clone)]
pub struct LlmAnalysisEngine {
    provider_registry: Arc<ProviderRegistry>,
    api_key: Option<String>,
    provider_id: String,
    model_id: String,
    base_url: Option<String>,
    /// Optional override for the `system` message persona (FR-009 / T-008).
    /// When `None`, the engine uses its default "careful research analyst"
    /// system prompt. When `Some`, the supplied string replaces the default
    /// system message verbatim, letting callers tailor voice, audience, and
    /// domain framing (e.g. `"You are a senior security research analyst for
    /// a venture-capital audience."`).
    persona: Option<String>,
    /// Optional output format requested via `--format`.
    output_format: Option<OutputFormat>,
    /// Per-source character budget for the heuristic summarizer
    /// (Milestone E-001). When `Some(n)`, each source body is collapsed to
    /// at most `n` characters before entering the synthesis prompt. When
    /// `None`, the default `truncate_body` limit (4000 chars) in
    /// [`render_sources_block`] is the only truncation applied.
    source_summary_budget: Option<usize>,
    /// Total source-body character threshold that triggers chunked LLM
    /// synthesis (Milestone E-002). When the sum of all source body
    /// characters exceeds this value, sources are split into chunks and
    /// sent in separate LLM calls; partial results are merged via
    /// [`merge_chunk_results`]. When `None`, chunking is disabled and the
    /// engine sends a single call regardless of corpus size.
    synthesis_chunk_threshold: Option<usize>,
    /// Optional research brief used as the mission statement in the synthesis
    /// prompt (FR-004 / T-004). When `Some`, the prompt preamble includes the
    /// brief and instructs the model to treat it as the guiding mission.
    brief: Option<String>,
    /// Provider client, built on the first call and reused by every later
    /// one (and by every clone of this engine), instead of one per call.
    client: Arc<tokio::sync::OnceCell<Arc<dyn codemason_llm::llm::LlmClient>>>,
    /// Token usage of every call made through this engine and its clones.
    usage: Arc<LlmUsage>,
    /// Delay before the first retry of a transient provider error; doubled
    /// for each further retry.
    retry_backoff: std::time::Duration,
}

/// Token usage accumulated across an engine's calls.
#[derive(Debug, Default)]
pub struct LlmUsage {
    calls: std::sync::atomic::AtomicU64,
    input_tokens: std::sync::atomic::AtomicU64,
    output_tokens: std::sync::atomic::AtomicU64,
}

/// A snapshot of [`LlmUsage`].
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct LlmUsageTotals {
    /// Completed calls (each retry counts once).
    pub calls: u64,
    /// Prompt tokens the provider reported.
    pub input_tokens: u64,
    /// Answer tokens the provider reported.
    pub output_tokens: u64,
}

impl LlmUsage {
    fn snapshot(&self) -> LlmUsageTotals {
        use std::sync::atomic::Ordering::Relaxed;
        LlmUsageTotals {
            calls: self.calls.load(Relaxed),
            input_tokens: self.input_tokens.load(Relaxed),
            output_tokens: self.output_tokens.load(Relaxed),
        }
    }
}

/// The text of one completion and whether the provider cut it short.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Completion {
    /// The answer text.
    pub text: String,
    /// `true` when the answer was cut off before it was complete.
    pub truncated: bool,
}

/// Downgrade a clean parse to [`AnalysisOutcome::LlmTruncated`] when the
/// answer behind it was cut off.
fn mark_truncated(outcome: AnalysisOutcome, truncated: bool) -> AnalysisOutcome {
    match outcome {
        AnalysisOutcome::Llm if truncated => AnalysisOutcome::LlmTruncated,
        AnalysisOutcome::Llm
        | AnalysisOutcome::LlmTruncated
        | AnalysisOutcome::FallbackEmpty
        | AnalysisOutcome::FallbackError => outcome,
    }
}

/// Most attempts at one completion: the first call plus two retries.
const LLM_MAX_ATTEMPTS: u32 = 3;

/// Delay before the first retry of a transient provider error.
const LLM_RETRY_BACKOFF: std::time::Duration = std::time::Duration::from_secs(2);

/// Whether a provider error is worth retrying: a rate limit, an overload, a
/// timeout or a dropped connection, as opposed to a bad key, an unknown
/// model or a rejected request.
fn is_transient_llm_error(message: &str) -> bool {
    let lower = message.to_lowercase();
    let status_transient = lower
        .split(|c: char| !c.is_ascii_digit())
        .filter(|t| t.len() == 3)
        .filter_map(|t| t.parse::<u16>().ok())
        .any(|code| code == 408 || code == 429 || (500..=599).contains(&code));
    status_transient
        || [
            "rate limit",
            "rate_limit",
            "too many requests",
            "overloaded",
            "temporarily unavailable",
            "timed out",
            "timeout",
            "stall",
            "connection reset",
            "connection closed",
            "broken pipe",
            "unexpected eof",
            "stream ended unexpectedly",
        ]
        .iter()
        .any(|needle| lower.contains(needle))
}

impl std::fmt::Debug for LlmAnalysisEngine {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("LlmAnalysisEngine")
            .field("provider_id", &self.provider_id)
            .field("model_id", &self.model_id)
            .field("base_url", &self.base_url)
            .field("has_api_key", &self.api_key.is_some())
            .field("has_persona", &self.persona.is_some())
            .finish_non_exhaustive()
    }
}

impl LlmAnalysisEngine {
    /// Build a new engine. If the provider/model is unknown, creation succeeds
    /// but `analyze` will return an error when called.
    pub fn new(
        provider_registry: Arc<ProviderRegistry>,
        provider_id: impl Into<String>,
        model_id: impl Into<String>,
    ) -> Self {
        Self {
            provider_registry,
            api_key: None,
            provider_id: provider_id.into(),
            model_id: model_id.into(),
            base_url: None,
            persona: None,
            output_format: None,
            source_summary_budget: None,
            synthesis_chunk_threshold: None,
            client: Arc::new(tokio::sync::OnceCell::new()),
            usage: Arc::new(LlmUsage::default()),
            retry_backoff: LLM_RETRY_BACKOFF,
            brief: None,
        }
    }
    /// Provide an API key for the provider.
    #[must_use]
    pub fn with_api_key(mut self, api_key: Option<String>) -> Self {
        self.api_key = api_key;
        self.client = Arc::new(tokio::sync::OnceCell::new());
        self
    }

    /// Returns the configured API key, if any.
    #[must_use]
    pub fn api_key(&self) -> Option<&str> {
        self.api_key.as_deref()
    }

    /// Override the API base URL. If unset, the engine resolves it from storage
    /// / config / env at analysis time.
    #[must_use]
    pub fn with_base_url(mut self, base_url: Option<String>) -> Self {
        self.base_url = base_url;
        self.client = Arc::new(tokio::sync::OnceCell::new());
        self
    }

    /// Returns the configured base URL, if any.
    #[must_use]
    pub fn base_url(&self) -> Option<&str> {
        self.base_url.as_deref()
    }

    /// Override the `system` message persona (FR-009 / T-008). When set, the
    /// supplied string replaces the default "careful research analyst" system
    /// prompt verbatim. Pass `None` (or never call this) to keep the default.
    #[must_use]
    pub fn with_persona(mut self, persona: Option<String>) -> Self {
        self.persona = persona;
        self
    }

    /// Set the output format requested via `--format`.
    #[must_use]
    pub const fn with_output_format(mut self, fmt: Option<OutputFormat>) -> Self {
        self.output_format = fmt;
        self
    }

    /// Set the per-source character budget for the heuristic summarizer
    /// (Milestone E-001). When set, each source body is collapsed to at most
    /// `budget` characters via [`HeuristicSummarizer`] before entering the
    /// synthesis prompt.
    #[must_use]
    pub const fn with_source_summary_budget(mut self, budget: Option<usize>) -> Self {
        self.source_summary_budget = budget;
        self
    }

    /// Set the research brief that guides synthesis (FR-004 / T-004).
    #[must_use]
    pub fn with_brief(mut self, brief: Option<String>) -> Self {
        self.brief = brief;
        self
    }

    /// Set the total source-body character threshold that triggers chunked
    /// LLM synthesis (Milestone E-002). When the total body chars across all
    /// sources exceeds `threshold`, sources are split into chunks and sent
    /// in separate LLM calls; partial results are merged.
    #[must_use]
    pub const fn with_synthesis_chunk_threshold(mut self, threshold: Option<usize>) -> Self {
        self.synthesis_chunk_threshold = threshold;
        self
    }
}

#[async_trait::async_trait]
impl AnalysisEngine for LlmAnalysisEngine {
    fn validate_provider(&self) -> anyhow::Result<()> {
        if self.provider_registry.get(&self.provider_id).is_none() {
            anyhow::bail!(
                "unknown provider '{}' for model '{}'",
                self.provider_id,
                self.model_id
            );
        }
        Ok(())
    }

    fn with_brief(&self, brief: Option<String>) -> Arc<dyn AnalysisEngine> {
        let mut clone = self.clone();
        clone.brief = brief;
        Arc::new(clone)
    }

    async fn analyze(&self, topic: &str, sources: &[SourceBody]) -> anyhow::Result<AnalysisResult> {
        let (result, _) = self.analyze_with_outcome(topic, sources).await?;
        Ok(result)
    }

    async fn summarize_page(
        &self,
        url: &str,
        body: &str,
        max_tokens: u32,
    ) -> anyhow::Result<String> {
        Self::summarize_page(self, url, body, max_tokens).await
    }

    /// Override [`AnalysisEngine::analyze_with_outcome`] so the LLM engine
    /// can distinguish a clean parse ([`AnalysisOutcome::Llm`]) from a
    /// malformed response rescued by the mechanical fallback
    /// ([`AnalysisOutcome::FallbackEmpty`]) - FR-005 / T-005. Provider
    /// errors still surface as `Err`, which `session.rs` maps to
    /// [`crate::session::SynthesizeOutcome::FallbackError`].
    ///
    /// **Milestone E-001/E-002:** Before sending the prompt, each source body
    /// is collapsed to `source_summary_budget` chars (when configured) via
    /// [`HeuristicSummarizer`]. When the total body volume exceeds
    /// `synthesis_chunk_threshold`, sources are split into chunks and sent
    /// in separate LLM calls; partial results are merged via
    /// [`merge_chunk_results`]. The outcome is `Llm` when at least one chunk
    /// produced a clean parse; `FallbackEmpty` when every chunk fell back.
    async fn analyze_with_outcome(
        &self,
        topic: &str,
        sources: &[SourceBody],
    ) -> anyhow::Result<(AnalysisResult, AnalysisOutcome)> {
        // E-001: collapse each source body to the configured budget.
        let summarized: Vec<SourceBody>;
        let prepared: &[SourceBody] = if let Some(budget) = self.source_summary_budget {
            summarized = summarize_source_bodies(sources, &HeuristicSummarizer, budget);
            &summarized
        } else {
            sources
        };

        // E-002 / R-12: chunk when the sources, as the prompt renders them,
        // exceed the budget. The budget is the configured threshold, else
        // what the model's context window leaves after the instructions and
        // the answer, so a single prompt always fits.
        let budget = self.synthesis_source_budget(topic);
        let total: usize = prepared.iter().map(source_prompt_bytes).sum();
        if total <= budget {
            let completion = self.stream_synthesis(topic, prepared).await?;
            let (result, outcome) =
                parse_analysis_response_with_outcome(&completion.text, prepared);
            return Ok((result, mark_truncated(outcome, completion.truncated)));
        }

        // Chunked path: split sources into chunks that each fit the budget,
        // send the chunks concurrently, and merge the results in order.
        let chunks = chunk_by_prompt_size(prepared, budget);
        tracing::info!(
            chunks = chunks.len(),
            prompt_source_chars = total,
            budget,
            "research: chunked synthesis enabled"
        );
        // Boxed in a loop rather than mapped through a closure: a closure
        // over borrowed chunks trips the higher-ranked lifetime check of the
        // `async_trait` future.
        let mut calls: Vec<
            std::pin::Pin<
                Box<dyn std::future::Future<Output = anyhow::Result<Completion>> + Send + '_>,
            >,
        > = Vec::with_capacity(chunks.len());
        for chunk in &chunks {
            calls.push(Box::pin(self.stream_synthesis(topic, chunk)));
        }
        let answers: Vec<anyhow::Result<Completion>> = futures::stream::iter(calls)
            .buffered(SYNTHESIS_CHUNK_CONCURRENCY)
            .collect()
            .await;

        // One failed chunk leaves its sources out rather than failing the
        // whole synthesis; only when every chunk fails is the error returned.
        let mut parts: Vec<AnalysisResult> = Vec::with_capacity(chunks.len());
        let mut all_clean = true;
        let mut first_error: Option<anyhow::Error> = None;
        let mut any_truncated = false;
        for (chunk, answer) in chunks.iter().zip(answers) {
            match answer {
                Ok(completion) => {
                    any_truncated |= completion.truncated;
                    let (result, outcome) =
                        parse_analysis_response_with_outcome(&completion.text, chunk);
                    if outcome == AnalysisOutcome::FallbackEmpty {
                        all_clean = false;
                    }
                    parts.push(result);
                }
                Err(e) => {
                    tracing::warn!(
                        error = %e,
                        sources = chunk.len(),
                        "research: a synthesis chunk failed; its sources are left out"
                    );
                    all_clean = false;
                    first_error.get_or_insert(e);
                }
            }
        }
        if parts.is_empty()
            && let Some(e) = first_error
        {
            return Err(e);
        }

        let merged = merge_chunk_results(&parts);
        let outcome = if all_clean && !merged.findings.is_empty() {
            AnalysisOutcome::Llm
        } else {
            AnalysisOutcome::FallbackEmpty
        };
        Ok((merged, mark_truncated(outcome, any_truncated)))
    }
}

impl LlmAnalysisEngine {
    /// Ask the LLM to summarise a document body so a caller can derive a
    /// concise research topic and a clean human-readable title from it.
    ///
    /// This is used by the `--from-url` / `--from-file` pre-steps to replace
    /// brittle heuristic topic extraction (first-sentence scraping of a
    /// readability-stripped page) with a model-generated summary that
    /// understands the full document.
    ///
    /// Returns `Some((topic, title))` on success; `None` when the provider
    /// is unavailable, the request fails, or the model output cannot be
    /// parsed. Callers should fall back to their local heuristics when
    /// `None` is returned so the feature degrades gracefully without an LLM.
    pub async fn summarize_subject(&self, body: &str) -> Option<(String, String)> {
        let client = match self.client().await {
            Ok(c) => c,
            Err(e) => {
                tracing::warn!(error = %e, "summarize_subject: failed to create client");
                return None;
            }
        };

        const MAX_INPUT_CHARS: usize = 12_000;
        let truncated: String = body.chars().take(MAX_INPUT_CHARS).collect();
        let prompt = format!(
            "Summarize the following document into:\n\
             1. a concise research topic (1-2 sentences, <= 160 chars)\n\
             2. a clean human-readable title (<= 80 chars)\n\
             Return ONLY a JSON object with keys \"topic\" and \"title\".\n\n\
             Document:\n{truncated}"
        );
        let request = ChatRequest {
            model: self.model_id.clone(),
            messages: Arc::new(vec![ChatMessage {
                role: "user".to_string(),
                content: ChatContent::Text(prompt),
            }]),
            tools: Arc::new(vec![]),
            temperature: Some(0.2),
            top_p: Some(1.0),
            max_tokens: Some(512),
            system: Some(std::sync::Arc::from(
                "Return only valid JSON. No prose, no markdown fences.",
            )),
            options: HashMap::new(),
            session_id: None,
            request_id: None,
            stream_timeout_secs: Some(60),
            thinking: None,
        };

        crate::run_counters::record_llm_call();
        let mut stream = match client.chat(request).await {
            Ok(s) => s,
            Err(e) => {
                tracing::warn!(error = %e, "summarize_subject: chat request failed");
                return None;
            }
        };
        let mut text = String::new();
        let mut cut_off = false;
        while let Some(event) = stream.next().await {
            match event {
                StreamEvent::TextDelta { text: delta } => text.push_str(&delta),
                StreamEvent::Error { message, .. } => {
                    tracing::warn!(error = %message, "summarize_subject: stream error");
                    return None;
                }
                StreamEvent::Usage {
                    input_tokens,
                    output_tokens,
                } => crate::run_counters::record_llm_usage(input_tokens, output_tokens),
                // Keep draining after a finish: some providers report usage
                // after it (as `complete_once` does).
                StreamEvent::Finish { reason } => cut_off |= reason.cut_off().is_some(),
                _ => {}
            }
        }
        if cut_off {
            tracing::warn!("summarize_subject: the reply was cut off");
            return None;
        }
        match parse_subject_summary(&text) {
            Some(result) => Some(result),
            None => {
                tracing::debug!(
                    text_len = text.len(),
                    "summarize_subject: could not parse model output"
                );
                None
            }
        }
    }

    /// Issue the synthesis request to the provider and return the raw model
    /// text. Shared by `AnalysisEngine::analyze` (which parses strictly)
    /// and [`AnalysisEngine::analyze_with_outcome`] (which parses with
    /// fallback detection) so the streaming code lives in one place.
    async fn stream_synthesis(
        &self,
        topic: &str,
        sources: &[SourceBody],
    ) -> anyhow::Result<Completion> {
        let prompt = SynthesisPromptBuilder::new(topic)
            .sources(sources)
            .output_format(self.output_format.unwrap_or(OutputFormat::Report))
            .brief(self.brief.as_deref())
            .build();
        // T-008 / FR-009: allow a configurable analysis persona. When
        // `config.persona` is supplied via `codemason.json`
        // (`research.analysis_persona`), it overrides the default
        // "careful research analyst" system message. The default persona is
        // preserved when `persona` is `None`, so the legacy behavior is
        // unchanged for callers that don't wire the new config in.
        let system_persona: Option<String> = self.persona.clone().or_else(|| {
            Some(
                "You are a careful research analyst. Read the provided sources and produce a structured markdown analysis. Use only the evidence in the sources; do not invent facts."
                    .to_string(),
            )
        });
        self.complete_raw_detailed(&prompt, system_persona.as_deref(), SYNTHESIS_MAX_TOKENS)
            .await
    }

    /// Characters of rendered sources one synthesis prompt may carry: the
    /// configured chunk threshold, else the model's context window (the
    /// cluster default when the model is unknown) less the answer's tokens
    /// and the prompt's own instructions.
    fn synthesis_source_budget(&self, topic: &str) -> usize {
        if let Some(threshold) = self.synthesis_chunk_threshold {
            return threshold.max(1);
        }
        let context_tokens = crate::cluster::resolve_context_window_tokens(
            Some(&self.provider_id),
            Some(&self.model_id),
            Some(&self.provider_registry),
        )
        .unwrap_or(crate::cluster::DEFAULT_CONTEXT_WINDOW_TOKENS);
        let instructions = SynthesisPromptBuilder::new(topic)
            .sources(&[])
            .output_format(self.output_format.unwrap_or(OutputFormat::Report))
            .brief(self.brief.as_deref())
            .build()
            .len();
        crate::cluster::estimate_max_payload_bytes(context_tokens)
            .saturating_sub(SYNTHESIS_MAX_TOKENS as usize * crate::cluster::BYTES_PER_TOKEN_GUESS)
            .saturating_sub(instructions)
            .max(MIN_SYNTHESIS_SOURCE_BUDGET)
    }

    /// Summarize a single webpage body for use as a source/vault entry
    /// (FR-002 / T-012 / T-013). The prompt asks for a concise, factual summary
    /// that preserves claims and numbers relevant to a research report.
    ///
    /// # Errors
    ///
    /// Returns an error when the provider is unavailable or the stream fails.
    pub async fn summarize_page(
        &self,
        url: &str,
        body: &str,
        max_tokens: u32,
    ) -> anyhow::Result<String> {
        let prompt = format!(
            "Summarize the following webpage content in a concise paragraph (at most a few sentences). \
             Keep key facts, numbers, named entities, and concrete claims that would be useful for a research report. \
             Omit navigation, ads, footer boilerplate, and unrelated asides. \
             Do not introduce information not present in the text. \
             URL: {url}\n\nContent:\n\n{body}"
        );
        self.complete_raw(
            &prompt,
            Some("You are a precise research summarizer."),
            max_tokens,
        )
        .await
    }

    /// Ask the LLM to name the finished report from its executive summary.
    ///
    /// The rendered `RESEARCH.md` headline is otherwise the first
    /// [`crate::item::RESEARCH_TITLE_MAX_CHARS`] characters of the summary,
    /// which clips mid-thought and rarely reads as a title (e.g. "The 97
    /// sources describe an AI economy in 2026 that is simultaneously
    /// deflating..."). This call asks the model for a short, standalone label
    /// that states what the summary is about.
    ///
    /// Returns the cleaned title, or `None` when the model output is empty or
    /// unusable (too short, all punctuation, or a meta-response such as
    /// "Title: ..." with no content). Callers fall back to truncating the
    /// summary so the feature degrades gracefully without an LLM.
    ///
    /// # Errors
    ///
    /// Returns an error when the provider is unavailable or the request fails.
    pub async fn summarize_title(
        &self,
        summary: &str,
        topic: &str,
    ) -> anyhow::Result<Option<String>> {
        let prompt = build_title_prompt(summary, topic);
        let raw = self
            .complete_raw(
                &prompt,
                Some(
                    "You label finished research reports. Reply with the title only - \
                     one line, no prefix, no quotes, no markdown.",
                ),
                128,
            )
            .await?;
        Ok(clean_generated_title(&raw))
    }

    /// Send a raw prompt to the wired provider/model and return the full
    /// response text. This is the shared low-level completion path for page
    /// summaries, concept extraction, titles and decks, which all have a
    /// fallback; see [`Self::complete_raw_detailed`].
    ///
    /// # Errors
    ///
    /// As [`Self::complete_raw_detailed`], and when the answer was cut off.
    pub async fn complete_raw(
        &self,
        prompt: &str,
        system: Option<&str>,
        max_tokens: u32,
    ) -> anyhow::Result<String> {
        let completion = self
            .complete_raw_detailed(prompt, system, max_tokens)
            .await?;
        if completion.truncated {
            anyhow::bail!(
                "the answer of {}/{} was cut off (it may have {max_tokens} tokens)",
                self.provider_id,
                self.model_id
            );
        }
        Ok(completion.text)
    }

    /// Send a raw prompt and return the answer with its truncation flag.
    ///
    /// The provider client is built once per engine and reused. A transient
    /// provider error (rate limit, overload, timeout, dropped connection) is
    /// retried up to `LLM_MAX_ATTEMPTS` times with doubling backoff, so one
    /// blip does not turn a whole report into the mechanical fallback. Token
    /// usage the provider reports is added to [`Self::usage`].
    ///
    /// # Errors
    ///
    /// Returns an error when the provider is unknown, the client cannot be
    /// created, or the call fails with a non-transient error or with a
    /// transient one on every attempt.
    pub async fn complete_raw_detailed(
        &self,
        prompt: &str,
        system: Option<&str>,
        max_tokens: u32,
    ) -> anyhow::Result<Completion> {
        let client = self.client().await?;
        let mut attempt: u32 = 1;
        loop {
            match self
                .complete_once(client.as_ref(), prompt, system, max_tokens)
                .await
            {
                Ok(completion) => return Ok(completion),
                Err(e) if attempt < LLM_MAX_ATTEMPTS && is_transient_llm_error(&e.to_string()) => {
                    let delay = self.retry_backoff * 2_u32.pow(attempt - 1);
                    tracing::warn!(
                        error = %e,
                        attempt,
                        delay_ms = delay.as_millis() as u64,
                        "research: transient LLM error; retrying"
                    );
                    tokio::time::sleep(delay).await;
                    attempt += 1;
                }
                Err(e) => return Err(e),
            }
        }
    }

    /// Token usage of every call made through this engine and its clones.
    #[must_use]
    pub fn usage(&self) -> LlmUsageTotals {
        self.usage.snapshot()
    }

    /// Set the delay before the first retry of a transient error (doubled for
    /// each further retry). Tests shorten it; production keeps the default.
    #[doc(hidden)]
    #[must_use]
    pub fn with_retry_backoff(mut self, backoff: std::time::Duration) -> Self {
        self.retry_backoff = backoff;
        self
    }

    /// The provider client, built on first use.
    async fn client(&self) -> anyhow::Result<Arc<dyn codemason_llm::llm::LlmClient>> {
        let client = self
            .client
            .get_or_try_init(|| async {
                let provider = self
                    .provider_registry
                    .get(&self.provider_id)
                    .ok_or_else(|| anyhow::anyhow!("unknown provider '{}'", self.provider_id))?;
                let api_key = self.api_key.as_deref().unwrap_or("");
                provider
                    .create_client(api_key, self.base_url.as_deref(), &HashMap::new())
                    .await
                    .map(Arc::from)
                    .map_err(|e| {
                        anyhow::anyhow!(
                            "failed to create LLM client for {}/{}: {e}",
                            self.provider_id,
                            self.model_id
                        )
                    })
            })
            .await?;
        Ok(client.clone())
    }

    /// One completion attempt: stream the answer, note a length stop, and
    /// record the reported token usage.
    async fn complete_once(
        &self,
        client: &dyn codemason_llm::llm::LlmClient,
        prompt: &str,
        system: Option<&str>,
        max_tokens: u32,
    ) -> anyhow::Result<Completion> {
        use std::sync::atomic::Ordering::Relaxed;
        let request = ChatRequest {
            model: self.model_id.clone(),
            messages: Arc::new(vec![ChatMessage {
                role: "user".to_string(),
                content: ChatContent::Text(prompt.to_string()),
            }]),
            tools: Arc::new(vec![]),
            temperature: Some(0.2),
            top_p: Some(1.0),
            max_tokens: Some(max_tokens),
            system: system.map(std::sync::Arc::from),
            options: HashMap::new(),
            session_id: None,
            request_id: None,
            stream_timeout_secs: Some(300),
            thinking: None,
        };

        crate::run_counters::record_llm_call();
        let mut stream = client.chat(request).await?;
        let mut completion = Completion::default();
        while let Some(event) = stream.next().await {
            match event {
                StreamEvent::TextDelta { text: delta } => completion.text.push_str(&delta),
                StreamEvent::Error { message } => anyhow::bail!("provider error: {message}"),
                StreamEvent::Usage {
                    input_tokens,
                    output_tokens,
                } => {
                    self.usage.input_tokens.fetch_add(input_tokens, Relaxed);
                    self.usage.output_tokens.fetch_add(output_tokens, Relaxed);
                    crate::run_counters::record_llm_usage(input_tokens, output_tokens);
                }
                // Keep draining after a finish: some providers report usage
                // after it, and may send a second, plain finish that must not
                // clear an earlier cut-off.
                StreamEvent::Finish { reason } => {
                    completion.truncated |= reason.cut_off().is_some();
                }
                _ => {}
            }
        }
        self.usage.calls.fetch_add(1, Relaxed);
        Ok(completion)
    }
}

/// Parse the LLM JSON response from [`LlmAnalysisEngine::summarize_subject`]
/// into a `(topic, title)` pair.
///
/// The model is asked to return only a JSON object, but in practice providers
/// wrap output in markdown fences, prepend whitespace, or emit BOM/control
/// characters. This helper strips that noise before parsing and returns
/// `None` when no usable JSON object can be recovered, so callers can fall
/// back to their local heuristics.
fn parse_subject_summary(text: &str) -> Option<(String, String)> {
    #[derive(serde::Deserialize)]
    struct SubjectSummary {
        topic: String,
        title: String,
    }

    // Strip control chars (except whitespace we rely on) and BOM so JSON
    // parsing isn't tripped up by provider quirks.
    let sanitized = strip_control_chars(text);
    let trimmed = sanitized.trim().trim_start_matches('\u{feff}').trim();

    // Fast path: the whole response is a JSON object.
    let parsed: Option<SubjectSummary> = serde_json::from_str(trimmed).ok();
    // Slow path: locate the outermost `{...}` span (handles ```json fences
    // and any surrounding prose).
    let parsed = parsed.or_else(|| {
        let start = trimmed.find('{')?;
        let end = trimmed.rfind('}')?;
        // `get` returns None when the span is invalid (e.g. `}` appears
        // before `{`), instead of panicking on an inverted slice index.
        serde_json::from_str::<SubjectSummary>(trimmed.get(start..=end)?).ok()
    })?;

    let topic = parsed.topic.trim().to_string();
    let title = parsed.title.trim().to_string();
    if topic.is_empty() || title.is_empty() {
        return None;
    }
    Some((topic, title))
}

/// Build the prompt that asks the model to name a finished report from its
/// executive summary.
///
/// The prompt is deliberately narrow: it supplies the research topic (so the
/// title sits in the right frame of reference) and the executive summary as the
/// only evidence, and it pins the shape of the answer (one line, a character
/// budget, no prefix) so the reply can be used verbatim as the document title.
fn build_title_prompt(summary: &str, topic: &str) -> String {
    const MAX_SUMMARY_CHARS: usize = 4_000;
    let max_chars = crate::item::RESEARCH_TITLE_MAX_CHARS;
    let summary: String = summary.trim().chars().take(MAX_SUMMARY_CHARS).collect();
    let topic = topic.trim();
    let mut prompt = String::new();
    if !topic.is_empty() {
        prompt.push_str("Research topic:\n");
        prompt.push_str(topic);
        prompt.push_str("\n\n");
    }
    prompt.push_str("Executive summary of the finished report:\n\n");
    prompt.push_str(&summary);
    prompt.push_str(&format!(
        "\n\nWrite a title for this report.\n\
         - At most {max_chars} characters, one line.\n\
         - State what the report concludes or covers. Not a sentence from the summary.\n\
         - No \"Title:\" prefix, no quotes, no markdown, no trailing full stop.\n\
         - Reply with the title only."
    ));
    prompt
}

/// Normalise a model reply into a usable report title.
///
/// Providers routinely decorate a one-line answer: they prepend `Title:`, wrap
/// it in quotes or a markdown heading, add a trailing full stop, or answer the
/// question instead of naming the report ("Here is the title: ..."). This
/// strips that decoration, keeps only the first line, caps the result at
/// [`crate::item::RESEARCH_TITLE_MAX_CHARS`] on a word boundary, and returns
/// `None` when nothing usable remains so the caller falls back to truncating
/// the summary.
///
/// Public so the normalisation rules can be exercised from the crate's
/// `tests/` tree; it is an implementation detail of
/// [`LlmAnalysisEngine::summarize_title`].
#[doc(hidden)]
#[must_use]
pub fn clean_generated_title(raw: &str) -> Option<String> {
    /// Wrapping characters providers add around a quoted title.
    const DECORATION: [char; 6] = ['#', '*', '`', '"', '\'', '_'];

    let sanitized = strip_control_chars(raw);
    // Take the first non-empty line: any explanation the model added after the
    // title belongs to the following lines.
    let first_line = sanitized
        .lines()
        .map(str::trim)
        .find(|line| !line.is_empty())?;
    let mut title = first_line.trim_matches(|c: char| DECORATION.contains(&c) || c.is_whitespace());
    // Drop a leading "Title:" / "Report title:" label, whatever its case and
    // however it is decorated. The label is short by construction, so a colon
    // later in the line (part of the title itself) is left alone.
    if let Some((label, rest)) = title.split_once(':')
        && label.chars().count() <= 16
        && matches!(
            label
                .trim()
                .trim_matches(|c: char| DECORATION.contains(&c))
                .trim()
                .to_ascii_lowercase()
                .as_str(),
            "title" | "report title" | "suggested title" | "proposed title"
        )
    {
        title = rest.trim_matches(|c: char| DECORATION.contains(&c) || c.is_whitespace());
    }
    // A "title" of one word, or a few characters of punctuation, is a refusal
    // or a stray marker rather than a label for the report.
    if title.chars().filter(|c| c.is_alphanumeric()).count() < 8
        || !title.chars().any(char::is_whitespace)
    {
        return None;
    }
    let title = title.trim_end_matches('.').trim_end();
    if title.is_empty() {
        return None;
    }
    Some(crate::item::truncate_title(title))
}

/// Build [`SourceBody`] values from the gathered [`Source`] list and a function
/// that can read each source's captured body text.
pub fn build_source_bodies<S: AsRef<str>>(
    sources: &[Source],
    mut read_body: impl FnMut(&Source) -> Option<S>,
) -> Vec<SourceBody> {
    sources
        .iter()
        .enumerate()
        .map(|(idx, src)| SourceBody {
            index: idx + 1,
            kind: src.type_str().to_string(),
            title: src.title().to_string(),
            path_or_url: src.path_or_url().to_string(),
            relevance: src.relevance().unwrap_or("").to_string(),
            body: read_body(src)
                .map(|s| s.as_ref().to_string())
                .unwrap_or_default(),
            published_at: src.published_at(),
            author: src.author().map(str::to_string),
        })
        .collect()
}

// -- E-001: SourceSummarizer trait + heuristic implementation --------------

/// Trait for collapsing a source body to a fixed character budget before it
/// enters the synthesis prompt (Milestone E-001).
///
/// The default [`HeuristicSummarizer`] keeps the leading portion of the body,
/// snaps to a paragraph boundary when possible, and appends a truncation
/// marker. Future implementations could use an LLM to produce a true summary;
/// the trait abstraction lets callers swap summarizers without touching the
/// synthesis pipeline.
pub trait SourceSummarizer: Send + Sync {
    /// Summarize `body` so the result fits within `budget_chars` characters.
    fn summarize(&self, body: &str, budget_chars: usize) -> String;
}

/// Heuristic source-body summarizer (Milestone E-001).
///
/// Strategy:
/// 1. If the body already fits the budget, return it unchanged.
/// 2. Otherwise, take the first `budget_chars` characters, then back up to the
///    last paragraph break (`\n\n`) within that window so the summary ends on a
///    clean paragraph boundary.
/// 3. If no paragraph break exists in the window, cut at the last sentence
///    boundary (`.` followed by whitespace or end-of-line).
/// 4. If no sentence boundary exists either, cut at the last whitespace.
/// 5. Append a `\n\n... (summarized - see full source for remaining content)`
///    marker so the model knows the body was condensed.
#[derive(Debug, Clone, Copy, Default)]
pub struct HeuristicSummarizer;

impl SourceSummarizer for HeuristicSummarizer {
    fn summarize(&self, body: &str, budget_chars: usize) -> String {
        if body.chars().count() <= budget_chars {
            return body.to_string();
        }
        let mut window: String = body.chars().take(budget_chars).collect();
        // Try to snap to the last paragraph boundary.
        if let Some(pos) = window.rfind("\n\n") {
            if pos > budget_chars / 4 {
                window.truncate(pos);
            }
        } else if let Some(pos) = window
            .char_indices()
            .rev()
            .find(|(i, c)| {
                *c == '.'
                    && window
                        .get(*i + 1..)
                        .and_then(|rest| rest.chars().next())
                        .is_some_and(|next| next.is_whitespace() || next == '\n')
            })
            .map(|(i, _)| i)
        {
            if pos > budget_chars / 4 {
                window.truncate(pos + 1);
            }
        } else if let Some(pos) = window.rfind(|c: char| c.is_whitespace())
            && pos > budget_chars / 4
        {
            window.truncate(pos);
        }
        window.push_str("\n\n... (summarized - see full source for remaining content)");
        window
    }
}

/// Apply a [`SourceSummarizer`] to every body in `bodies`, returning new
/// [`SourceBody`] values whose `body` field has been collapsed to
/// `budget_chars`. Non-body fields (index, kind, title, etc.) are preserved
/// verbatim (Milestone E-001).
pub fn summarize_source_bodies(
    bodies: &[SourceBody],
    summarizer: &dyn SourceSummarizer,
    budget_chars: usize,
) -> Vec<SourceBody> {
    bodies
        .iter()
        .map(|sb| SourceBody {
            body: summarizer.summarize(&sb.body, budget_chars),
            ..sb.clone()
        })
        .collect()
}

/// Compute the total character count of all source bodies in `bodies`.
/// Used to decide whether chunked synthesis is needed (Milestone E-002).
pub fn total_body_chars(bodies: &[SourceBody]) -> usize {
    bodies.iter().map(|sb| sb.body.chars().count()).sum()
}

/// Most output tokens asked of one synthesis call.
const SYNTHESIS_MAX_TOKENS: u32 = 8192;

/// Most synthesis chunks sent to the provider at once: enough to overlap
/// their latency, few enough not to trip a provider's rate limit.
const SYNTHESIS_CHUNK_CONCURRENCY: usize = 4;

/// Floor for the per-prompt source budget, so a tiny context window still
/// carries at least a few sources per chunk.
const MIN_SYNTHESIS_SOURCE_BUDGET: usize = 16_000;

/// Bytes a source's header lines take in the prompt besides its title and
/// path (the `#### Source`, `Path/URL`, `Author`, `Relevance` and
/// `Published` labels, the code fence and the date), with room for the few
/// bytes fence neutralisation adds.
const SOURCE_HEADER_BYTES: usize = 160;

/// UTF-8 bytes `source` takes in a synthesis prompt: its header plus its body
/// as the prompt truncates it.
fn source_prompt_bytes(source: &SourceBody) -> usize {
    // The budget is in UTF-8 bytes, so count bytes: a CJK character is three.
    // The body is capped at `PROMPT_SOURCE_BODY_CHARS` characters in the
    // prompt, so the cap is applied in characters and measured in bytes.
    let body_bytes = source
        .body
        .char_indices()
        .nth(prompt::PROMPT_SOURCE_BODY_CHARS)
        .map_or(source.body.len(), |(end, _)| end);
    SOURCE_HEADER_BYTES
        + source.title.len()
        + source.path_or_url.len()
        + source.relevance.len()
        + source.author.as_deref().map_or(0, str::len)
        + body_bytes
}

/// Split `bodies` into contiguous chunks whose rendered prompt size stays
/// within `budget`. Source indices are kept, so `[#N]` citations stay valid
/// across chunks; a single source larger than `budget` forms its own chunk.
fn chunk_by_prompt_size(bodies: &[SourceBody], budget: usize) -> Vec<Vec<SourceBody>> {
    let mut chunks: Vec<Vec<SourceBody>> = Vec::new();
    let mut current: Vec<SourceBody> = Vec::new();
    let mut current_bytes = 0_usize;
    for body in bodies {
        let bytes = source_prompt_bytes(body);
        if !current.is_empty() && current_bytes + bytes > budget {
            chunks.push(std::mem::take(&mut current));
            current_bytes = 0;
        }
        current.push(body.clone());
        current_bytes += bytes;
    }
    if !current.is_empty() {
        chunks.push(current);
    }
    chunks
}

/// Split `bodies` into chunks whose total body character count does not exceed
/// `max_chars_per_chunk`. Each chunk is a contiguous slice of the input;
/// source indices are preserved so `[#N]` citations remain valid across
/// chunks (Milestone E-002).
///
/// A single source whose body exceeds `max_chars_per_chunk` forms its own
/// chunk (it will be summarized by the caller before reaching this function,
/// so this is a defense-in-depth guard).
pub fn chunk_source_bodies(
    bodies: &[SourceBody],
    max_chars_per_chunk: usize,
) -> Vec<Vec<SourceBody>> {
    let mut chunks: Vec<Vec<SourceBody>> = Vec::new();
    let mut current: Vec<SourceBody> = Vec::new();
    let mut current_chars: usize = 0;
    for sb in bodies {
        let body_chars = sb.body.chars().count();
        if !current.is_empty() && current_chars + body_chars > max_chars_per_chunk {
            chunks.push(std::mem::take(&mut current));
            current_chars = 0;
        }
        current.push(sb.clone());
        current_chars += body_chars;
    }
    if !current.is_empty() {
        chunks.push(current);
    }
    chunks
}

/// Merge multiple partial [`AnalysisResult`]s from chunked LLM calls into a
/// single combined result (Milestone E-002).
///
/// - **Summary**: the first non-empty summary is used. When multiple chunks
///   produce summaries, they are concatenated with a separator so the model's
///   per-chunk overviews are preserved.
/// - **Findings**: all findings from all chunks are concatenated and
///   renumbered sequentially (the `1.`, `2.` prefixes are rewritten so the
///   final document has a contiguous numbering). A `Finding N` in any section
///   of a chunk still means the finding of that chunk.
/// - **Cross-references**: deduplicated by path (first occurrence wins).
/// - **Open questions**: concatenated, removing exact duplicates.
pub fn merge_chunk_results(parts: &[AnalysisResult]) -> AnalysisResult {
    if parts.is_empty() {
        return AnalysisResult::default();
    }
    if parts.len() == 1 {
        return parts[0].clone();
    }

    // A `Finding N` counts within its own part.
    let mut before = 0;
    let parts: Vec<AnalysisResult> = parts
        .iter()
        .map(|part| {
            let count = part.findings.len();
            let numbers = FindingNumbers::after(before, count);
            before += count;
            let mut part = part.clone();
            part.findings = numbers.apply_to_findings(&part.findings);
            numbers.apply_to_sections(&mut part);
            part
        })
        .collect();

    // Merge summaries: collect non-empty ones and join.
    let summaries: Vec<&str> = parts
        .iter()
        .map(|p| p.summary.as_str())
        .filter(|s| !s.is_empty())
        .collect();
    let summary = if summaries.is_empty() {
        String::new()
    } else if summaries.len() == 1 {
        summaries[0].to_string()
    } else {
        summaries.join("\n\n---\n\n")
    };

    // Merge findings: concatenate, then renumber.
    let mut all_findings: Vec<String> = Vec::new();
    for part in &parts {
        all_findings.extend(part.findings.iter().cloned());
    }
    let findings = renumber_findings(&all_findings);

    // Merge cross-references: dedup by path.
    let mut seen_paths: std::collections::HashSet<&str> = std::collections::HashSet::new();
    let mut cross_references = Vec::new();
    for part in &parts {
        for cr in &part.cross_references {
            if seen_paths.insert(cr.path.as_str()) {
                cross_references.push(cr.clone());
            }
        }
    }

    // Merge top implications: concatenate, dedup exact matches, preserve rank.
    let mut seen_implications: std::collections::HashSet<&str> = std::collections::HashSet::new();
    let mut top_implications = Vec::new();
    for part in &parts {
        for imp in &part.top_implications {
            if seen_implications.insert(imp.as_str()) {
                top_implications.push(imp.clone());
            }
        }
    }

    // Merge open questions: concatenate, dedup exact matches.
    let mut seen_questions: std::collections::HashSet<&str> = std::collections::HashSet::new();
    let mut open_questions = Vec::new();
    for part in &parts {
        for q in &part.open_questions {
            if seen_questions.insert(q.as_str()) {
                open_questions.push(q.clone());
            }
        }
    }

    AnalysisResult {
        summary,
        findings,
        top_implications,
        cross_references,
        open_questions,
    }
}

/// Renumber the `1.`, `2.`, ... prefixes in a list of findings so they are
/// contiguous starting from 1. Also handles bold-labelled findings such as
/// `**Finding 1:**` or `**1.**` prefixes. Findings without a numeric prefix
/// are left unchanged (Milestone E-002, FUNC-ANL-08).
fn renumber_findings(findings: &[String]) -> Vec<String> {
    static NUM_RE: OnceLock<Regex> = OnceLock::new();
    static BOLD_NUM_RE: OnceLock<Regex> = OnceLock::new();
    // INVARIANT: compile-time-constant regex; the call cannot fail at runtime.
    let num_re = NUM_RE.get_or_init(|| Regex::new(r"^(\d+)\.\s*").expect("valid renumber regex"));
    let bold_num_re = BOLD_NUM_RE.get_or_init(|| {
        // INVARIANT: compile-time-constant regex; the call cannot fail at runtime.
        Regex::new(r"^\*\*(?:Finding\s*)?(\d+)[.:]?\*\*\s*").expect("valid bold renumber regex")
    });
    findings
        .iter()
        .enumerate()
        .map(|(i, finding)| {
            let replacement = format!("{}. ", i + 1);
            // `3.5 million homes` starts with a decimal number, not with a label.
            let is_numbered = num_re.find(finding).is_some_and(|number| {
                number.as_str().ends_with(char::is_whitespace)
                    || !finding[number.end()..].starts_with(|c: char| c.is_ascii_digit())
            });
            if is_numbered {
                num_re.replace(finding, replacement.as_str()).to_string()
            } else if bold_num_re.is_match(finding) {
                bold_num_re
                    .replace(finding, format!("**{}.** ", i + 1))
                    .to_string()
            } else {
                finding.clone()
            }
        })
        .collect()
}

/// Order findings most-relevant-first and cap them to `max_findings`
/// (spec researchmax; FR-003, FR-010, FR-020, FR-022).
///
/// Findings are ranked with the shared reverse-relevance helper (highest cited
/// [`Source::relevance_rank`] first; ties break to cited count, then the
/// model's original order). The retained findings are truncated to
/// `max_findings` and renumbered contiguously from 1 with the existing
/// `renumber_findings` pass so `Finding N` labels stay sequential.
///
/// `max_findings == 0` means "unbounded" (FR-016) and applies no truncation. At
/// least one finding is always retained when any were supplied (FR-020), and
/// the list is never padded when fewer are available (FR-022).
///
/// A `Finding N` in the text of a finding follows the new numbers. One that names
/// a dropped finding keeps no number.
#[must_use]
pub fn cap_findings_to_limit(
    findings: Vec<String>,
    max_findings: usize,
    sources: &[Source],
) -> Vec<String> {
    let numbers = capped_numbers(&findings, max_findings, sources);
    renumber_findings(&numbers.apply_to_findings(&findings))
}

/// As [`cap_findings_to_limit`] for the findings of `analysis`, whose other
/// sections follow the new numbers too.
///
/// # Returns
/// The new numbers, for other texts that name the findings.
pub(crate) fn cap_findings(
    analysis: &mut AnalysisResult,
    max_findings: usize,
    sources: &[Source],
) -> FindingNumbers {
    let numbers = capped_numbers(&analysis.findings, max_findings, sources);
    analysis.findings = renumber_findings(&numbers.apply_to_findings(&analysis.findings));
    numbers.apply_to_sections(analysis);
    numbers
}

/// The numbers of `findings` once they are ordered most-relevant-first and
/// capped to `max_findings`.
fn capped_numbers(findings: &[String], max_findings: usize, sources: &[Source]) -> FindingNumbers {
    let mut order: Vec<usize> = crate::limits::rank_entries_by_reverse_relevance(
        findings.iter().enumerate().collect(),
        |(_, finding)| finding.as_str(),
        crate::limits::source_rank_lookup(sources),
    )
    .into_iter()
    .map(|(old, _)| old)
    .collect();
    if let Some(cap) = crate::limits::effective_limit(max_findings) {
        // A positive limit truncates to at least one entry (never zero) when
        // findings exist (FR-020); `0` resolves to `None` and applies no
        // truncation because it means "unbounded" (FR-016).
        order.truncate(cap);
    }
    FindingNumbers::of_order(order, findings.len())
}

#[cfg(test)]
#[path = "../tests/inline/analysis_tests.rs"]
mod tests;

//! Progress events a research session emits, and the observer trait that
//! receives them.

use crate::cite_checker::CitationCheckResult;
use crate::patcher::PatchResult;
use crate::readability::{PolishResult, ReadabilityAudit};
use crate::web_gatherer::RefusalKind;

/// Phases of a research session, in execution order. Surfaced via the
/// [`SessionEvent::Phase`] callback so the TUI log panel and the CLI JSON
/// emitter can show progress (T-027, T-035).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SessionPhase {
    /// Validating the supplied name and creating the item directory.
    Setup,
    /// Issuing web searches and fetching pages.
    Web,
    /// Scanning the project and any extra sources dir.
    Local,
    /// Cross-referencing prior specs.
    Specs,
    /// Synthesizing a structured analysis from gathered sources.
    Synthesize,
    /// Assembling the final `RESEARCH.md`.
    Assemble,
    /// Marking the item `Complete` and refreshing the index.
    Finalize,
    /// Supervisor graph: planning sub-topics.
    SupervisorPlan,
    /// Supervisor graph: delegating sub-topics to researcher agents.
    SupervisorDelegate,
    /// Supervisor graph: merging researcher findings.
    SupervisorSynthesize,
    /// Supervisor graph: writing the final document.
    SupervisorFinalize,
}

impl SessionPhase {
    /// Human-readable label for log output.
    #[must_use]
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::Setup => "setup",
            Self::Web => "web",
            Self::Local => "local",
            Self::Specs => "specs",
            Self::Synthesize => "synthesize",
            Self::Assemble => "assemble",
            Self::Finalize => "finalize",
            Self::SupervisorPlan => "supervisor_plan",
            Self::SupervisorDelegate => "supervisor_delegate",
            Self::SupervisorSynthesize => "supervisor_synthesize",
            Self::SupervisorFinalize => "supervisor_finalize",
        }
    }
}

/// Analysis-phase events emitted by the adversarial pipeline steps
/// (FR-005, T-007 through T-011).
///
/// These are grouped into a sub-enum so observers that only care about
/// analysis progress can match on [`SessionEvent::Analysis`] instead of the
/// full top-level enum.
#[derive(Debug, Clone)]
pub enum AnalysisEvent {
    /// The contradiction-graph step produced a ranked set of opposing source
    /// claims (T-007).
    ContradictionGraph {
        /// Contradiction edges found.
        edges: Vec<crate::contradiction::ContradictionEdge>,
        /// Number of sources scanned.
        sources_scanned: usize,
    },
    /// The loci-analysis step identified key recurring dimensions (T-008).
    LociAnalysis {
        /// Identified recurring dimensions.
        loci: crate::locus::LocusSet,
        /// Number of sources scanned.
        sources_scanned: usize,
    },
    /// The depth-investigation step classified each detected locus (T-008).
    DepthInvestigation {
        /// Per-locus depth investigation results.
        investigations: Vec<crate::locus::DepthInvestigation>,
    },
    /// The cross-locus reconcile step identified dimensions that share common
    /// sources (T-009).
    CrossLocusReconcile {
        /// Cross-locus reconciliation result.
        reconcile: crate::reconcile::CrossLocusReconcile,
    },
    /// The source-tensions step surfaced contradictions, shallow evidence, and
    /// isolated sources (T-009).
    SourceTensions {
        /// Source tensions identified.
        tensions: crate::reconcile::SourceTensions,
    },
    /// The evidence-digest step summarised claim support and conflict levels
    /// (T-011).
    EvidenceDigest {
        /// Evidence digest summary.
        digest: crate::digest::EvidenceDigest,
    },
    /// The corpus-critic step audited the gathered corpus (T-010).
    CorpusCritic {
        /// Corpus critic audit report.
        report: crate::corpus_critic::CorpusCriticReport,
    },
    /// The gap-fill fetch step issued targeted follow-up queries (T-010).
    GapFetch {
        /// Gap-fill fetch result.
        result: crate::corpus_critic::GapFetchResult,
    },
    /// The triple-draft step produced three deterministic candidate summaries
    /// (T-011).
    TripleDraft {
        /// Triple-draft candidate summaries.
        draft: crate::digest::TripleDraft,
    },
}

/// Synthesis and quality-assurance events emitted by the post-analysis
/// pipeline steps (FR-005, T-012 through T-015).
///
/// Grouped into a sub-enum so QA-focused observers can match on
/// [`SessionEvent::Synthesis`] instead of the full top-level enum.
#[derive(Debug, Clone)]
pub enum SynthesisEvent {
    /// The synthesis phase finished (or fell back).
    SynthesizeResult {
        /// Synthesis outcome.
        outcome: SynthesizeOutcome,
        /// Additional detail about the synthesis.
        detail: Option<String>,
    },
    /// The deterministic 4-critic audit produced a structured quality report
    /// (T-012).
    SynthesisAudit {
        /// Synthesis audit report.
        audit: crate::synthesis::SynthesisAudit,
    },
    /// A critic subagent finished (T-012).
    CriticResult {
        /// Critic score, if available.
        score: Option<u32>,
        /// Gaps identified by the critic.
        gaps: Vec<String>,
    },
    /// The surgical patcher step applied deterministic revisions (T-013).
    SurgicalPatch {
        /// Patch result.
        result: PatchResult,
    },
    /// The cite-check step verified every `[#N]` citation (T-014).
    CiteCheck {
        /// Citation check result.
        result: CitationCheckResult,
    },
    /// The polish step applied deterministic final edits (T-015).
    Polish {
        /// Polish result.
        result: PolishResult,
    },
    /// The readability audit scored the polished draft (T-015).
    ReadabilityAudit {
        /// Readability audit result.
        result: ReadabilityAudit,
    },
    /// Self-evaluation scorecard produced for the assembled report
    /// (FR-008 / T-015).
    Evaluation {
        /// Self-evaluation scorecard.
        scorecard: crate::evaluation::EvaluationScorecard,
    },
}

/// Progress event emitted as a research session runs. The TUI/CLI/HTTP
/// layers subscribe to this to render streaming progress.
#[derive(Debug, Clone)]
pub enum SessionEvent {
    /// A new phase has started.
    Phase {
        /// The phase that has started.
        phase: SessionPhase,
    },
    /// The web-gathering phase produced these focused sub-queries.
    QueriesDecomposed {
        /// Decomposed web-gathering queries.
        queries: Vec<String>,
    },
    /// One decomposed query's search finished (R-30).
    WebQuerySearched {
        /// The query whose search finished.
        query: String,
    },
    /// The web-gathering phase captured a single source.
    WebCaptured {
        /// Source URL.
        url: String,
        /// Source title.
        title: String,
        /// Search tool used.
        search_tool: String,
        /// Search engine used.
        search_engine: String,
        /// Preview of the page body.
        body_preview: String,
        /// Detected language of the page.
        language: String,
        /// Open-access recovery info, if applicable.
        oa_recovery: Option<Box<crate::open_access::RecoveredOpenAccess>>,
        /// Classified media type: `"page"`, `"pdf"`, `"youtube"`, `"text"`,
        /// `"word"` or `"slides"`, so the UI can aggregate captures by file type.
        media_type: String,
    },
    /// The `--from-url` primary page was fetched.
    FromUrlBodyPreview {
        /// The fetched URL.
        url: String,
        /// Preview of the fetched page body.
        body_preview: String,
    },
    /// The `--from-file` primary document was extracted.
    FromFileBodyPreview {
        /// Path of the file.
        path: String,
        /// Preview of the extracted document body.
        body_preview: String,
    },
    /// The local-gathering phase scored and captured a file.
    LocalCaptured {
        /// Path of the captured file.
        path: String,
        /// Relevance score of the file.
        score: usize,
    },
    /// The session captured a prior spec as a cross-reference.
    SpecCaptured {
        /// Identifier of the captured spec.
        spec_id: String,
    },
    /// The web-gathering phase failed as a whole.
    WebSearchFailed {
        /// Error describing the search failure.
        error: String,
    },
    /// A single candidate page could not be fetched.
    WebFetchFailed {
        /// URL that failed to fetch.
        url: String,
        /// Error describing the fetch failure.
        error: String,
    },
    /// A page was not requested because its site's robots.txt or agents.txt does
    /// not allow it or could not be read. This is no failure.
    WebPageRefused {
        /// The page's address.
        url: String,
        /// Whether the rules say no or could not be read.
        kind: RefusalKind,
        /// The rule file, and what it is about it.
        reason: String,
    },
    /// A candidate was deliberately excluded by a gather policy (low
    /// relevance, too-short extraction) rather than failing
    /// on the network. Kept separate from [`SessionEvent::WebFetchFailed`]
    /// so fetch-failure counters stay meaningful in the UI.
    WebSourceExcluded {
        /// URL of the excluded candidate.
        url: String,
        /// Human-readable exclusion reason.
        reason: String,
    },
    /// A generic source fetch failed and was recorded in session state.
    SourceFailed {
        /// Source identifier, if available.
        source: Option<String>,
        /// Error describing the failure.
        error: String,
    },
    /// The session needs a single clarifying answer from the user before it can
    /// proceed with web searches (FR-005, FR-017).
    NeedsClarification {
        /// The clarifying question to present.
        question: String,
    },
    /// The research plan was updated with new sub-questions.
    PlanUpdated {
        /// Updated sub-questions.
        sub_questions: Vec<String>,
    },
    /// A sub-question changed status.
    SubQuestionStatusChanged {
        /// Identifier of the sub-question.
        id: String,
        /// New status of the sub-question.
        status: String,
    },
    /// The verifier finished checking claims against sources.
    VerificationResult {
        /// Whether verification passed.
        passed: bool,
        /// Issues found during verification.
        issues: Vec<String>,
    },
    /// A single iteration of the research loop completed.
    IterationCompleted {
        /// Iteration number.
        iteration: u32,
        /// Score from the iteration, if available.
        score: Option<u32>,
    },
    /// Follow-up bridge queries were generated to close evidence gaps.
    FollowUpQueries {
        /// Generated follow-up queries.
        queries: Vec<String>,
    },
    /// Analysis-phase events (contradiction graph, loci, reconcile, etc.).
    Analysis(
        /// Analysis event.
        AnalysisEvent,
    ),
    /// Synthesis and quality-assurance events (audit, patches, cite check,
    /// polish, readability).
    Synthesis(
        /// Synthesis event.
        SynthesisEvent,
    ),
    /// The session has finished and a fully-populated document was written.
    Done {
        /// Total number of sources captured.
        total_sources: usize,
        /// Number of PDF sources captured.
        pdf_count: usize,
        /// Number of YouTube sources captured.
        youtube_count: usize,
        /// Number of sources excluded.
        excluded_count: usize,
    },
    /// A single pipeline step started, completed, skipped, or failed.
    RunStep {
        /// Name of the pipeline step.
        step: String,
        /// Status of the step.
        status: String,
        /// Additional detail about the step.
        detail: Option<String>,
    },
    /// Tier-router summary emitted when the pipeline reaches a terminal state.
    TierDone {
        /// Number of steps completed.
        completed: usize,
        /// Number of steps skipped.
        skipped: usize,
        /// Number of steps failed.
        failed: usize,
    },
    /// Supervisor graph produced a set of sub-topics (T-005).
    SupervisorPlanUpdated {
        /// Planned sub-topics.
        sub_topics: Vec<String>,
    },
    /// Competitive-analysis mode extracted a set of comparable entities and
    /// detected comparison criteria (FR-006 / T-010).
    CompetitiveEntities {
        /// Comparable entities identified for the topic.
        entities: Vec<String>,
        /// Comparison criteria/dimensions detected in the topic.
        criteria: Vec<String>,
        /// `true` when no explicit entities were named and the set was inferred.
        inferred: bool,
    },
    /// Supervisor graph spawned a researcher agent (T-005).
    ResearcherSpawned {
        /// Researcher identifier.
        id: String,
        /// Sub-topic assigned to the researcher.
        sub_topic: String,
    },
    /// Supervisor graph researcher reported progress during its tool loop
    /// (T-006). Emitted when the researcher captures a source, advances an
    /// iteration, or records a structured note.
    ResearcherProgress {
        /// Researcher identifier.
        id: String,
        /// Short status label: `capturing`, `iterating`, `note`, `done`.
        status: String,
        /// Human-readable progress message.
        detail: String,
        /// Number of sources captured so far by this researcher.
        sources_found: usize,
    },
    /// Supervisor graph researcher recorded a structured intermediate note
    /// (T-006). Notes are surfaced for UI streaming and may be persisted by
    /// the session layer.
    ResearcherNote {
        /// Researcher identifier.
        id: String,
        /// Structured note text (a bullet or short paragraph).
        note: String,
    },
    /// Supervisor graph received compressed findings from a researcher (T-005).
    ResearcherCompleted {
        /// Researcher identifier.
        id: String,
        /// Compressed summary from the researcher.
        summary: String,
    },
    /// Supervisor graph merged all researcher findings before final synthesis.
    SupervisorMerged {
        /// Number of completed researcher findings merged.
        findings_count: usize,
    },
    /// Resolved run options, emitted once at the start of a session.
    ConfigSnapshot {
        /// Research mode (`tiered`, `supervisor`, `competitive`).
        mode: String,
        /// Output format.
        output_format: String,
        /// Depth preset.
        depth: Option<String>,
        /// Iteration count.
        iterations: Option<u32>,
        /// Selected tier.
        tier: Option<String>,
        /// `--from-url` URLs.
        from_urls: Vec<String>,
        /// `--from-file` paths.
        from_files: Vec<String>,
    },
    /// Structured progress for the run's card: stages, rows and counts. A
    /// Report run sends its stages this way beside the events above.
    Recipe(
        /// Progress event.
        crate::recipe::RecipeEvent,
    ),
}

/// Outcome of the synthesis phase, surfaced via
/// `SessionEvent::SynthesizeResult`.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SynthesizeOutcome {
    /// An LLM produced a structured [`AnalysisResult`](crate::analysis::AnalysisResult) and it was used.
    Llm,
    /// The LLM-backed engine returned empty content (e.g. parsing failed);
    /// the mechanical fallback supplied the summary/findings.
    FallbackEmpty,
    /// The LLM-backed engine returned an error (no key, network failure, ...)
    /// and the mechanical fallback supplied the summary/findings.
    FallbackError,
    /// No LLM engine was wired in (`NoopAnalysisEngine`) and the mechanical
    /// fallback supplied the summary/findings.
    NoLlm,
}

impl SynthesizeOutcome {
    /// Short label for log output.
    #[must_use]
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::Llm => "llm",
            Self::FallbackEmpty => "fallback-empty",
            Self::FallbackError => "fallback-error",
            Self::NoLlm => "no-llm",
        }
    }
}

/// Trait implemented by the TUI/CLI/HTTP callers to receive streaming
/// progress. The default [`NoopObserver`] discards all events.
pub trait SessionObserver: Send + Sync {
    /// Receive a progress event. Implementations should be cheap; the
    /// session calls this once per source.
    fn on_event(&self, event: SessionEvent);
}

/// Default observer that drops all events. Used when the caller doesn't
/// need progress streaming.
#[derive(Debug, Default, Clone, Copy)]
pub struct NoopObserver;

impl SessionObserver for NoopObserver {
    fn on_event(&self, _event: SessionEvent) {}
}

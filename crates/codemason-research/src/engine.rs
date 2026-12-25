//! Iterative research engine (T-004, T-005, T-016).
//!
//! [`IterativeEngine`] drives the multi-pass research loop required by the
//! `researchext` spec. It:
//!
//! 1. Plans sub-questions from a topic (FR-001).
//! 2. Runs iterations until the plan is answered, the score plateaus, or the
//!    iteration budget is exhausted (FR-007, FR-008).
//! 3. Gathers sources for pending sub-questions - in parallel when a
//!    `ConcurrencyConfig` is supplied (T-016, FR-014).
//! 4. Detects missing links and emits follow-up bridge queries (FR-005).
//! 5. Emits structured progress events for every transition (FR-003).
//!
//! The engine operates on a mutable [`ResearchState`]; callers can persist and
//! resume state across turns (T-012, T-013).

use crate::analysis::{AnalysisEngine, AnalysisResult, build_source_bodies};
use crate::session::{SessionEvent, SessionObserver, SynthesisEvent, SynthesizeOutcome};
use crate::source::Source;
use crate::state::{EvidenceGap, ResearchState, SubQuestionStatus};
use crate::verify::Verifier;
use crate::web_gatherer::{GatherEvent, GatherObserver, WebGatherError, WebGatherer};
use crate::{AdaptiveStopper, Planner};
use async_trait::async_trait;
use futures::StreamExt;
use std::sync::Arc;

/// Configuration for one run of the iterative engine.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct EngineConfig {
    /// Maximum number of research iterations.
    pub max_iterations: u32,
    /// Maximum web sources to capture per sub-question per iteration.
    pub max_sources_per_question: usize,
    /// Maximum concurrent sub-question gathering tasks (T-016).
    pub max_concurrency: usize,
    /// Set to `true` to keep iterating even when the score plateaus.
    pub force_deeper: bool,
}

impl Default for EngineConfig {
    fn default() -> Self {
        Self {
            max_iterations: 3,
            max_sources_per_question: 3,
            max_concurrency: 4,
            force_deeper: false,
        }
    }
}

/// Result of one engine loop iteration.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct IterationResult {
    /// Sub-questions answered this iteration.
    pub answered: Vec<String>,
    /// New sources captured this iteration.
    pub sources_added: usize,
    /// New gaps detected this iteration.
    pub gaps_added: Vec<String>,
}

/// Critic/evaluator abstraction. Implementations inspect the current
/// [`ResearchState`] and any LLM analysis output and produce a quality score
/// plus any new evidence gaps.
#[async_trait]
pub trait Critic: Send + Sync {
    /// Evaluate the current state and produce a score + gaps.
    async fn evaluate(
        &self,
        state: &ResearchState,
        analysis: Option<&AnalysisResult>,
    ) -> CriticResult;

    /// Whether [`Critic::evaluate`] reads its `analysis` argument. When it
    /// does not, the engine skips the per-iteration draft synthesis (an LLM
    /// call) and the verification of that draft, since neither result would
    /// be used: the final report is synthesized and cite-checked separately.
    fn needs_analysis(&self) -> bool {
        true
    }
}

/// Output of a [`Critic`] evaluation.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct CriticResult {
    /// Quality score (higher is better). `None` when the critic cannot score.
    pub score: Option<u32>,
    /// Every evidence gap open in the evaluated state. A recorded gap left
    /// out of this list is treated as resolved by the engine.
    pub gaps: Vec<EvidenceGap>,
}

/// Deterministic critic used when no LLM is available. Scores based on coverage
/// and creates gaps for sub-questions that have no sources.
#[derive(Debug, Default, Clone, Copy)]
pub struct SimpleCritic;

#[async_trait]
impl Critic for SimpleCritic {
    async fn evaluate(
        &self,
        state: &ResearchState,
        _analysis: Option<&AnalysisResult>,
    ) -> CriticResult {
        let answered = state
            .plan
            .sub_questions
            .iter()
            .filter(|sq| sq.status == SubQuestionStatus::Answered)
            .count();
        let total = state.plan.sub_questions.len().max(1);
        let source_bonus = state.sources.len() * 5;
        let score = ((answered * 50) / total + source_bonus).min(100) as u32;

        // Lowercase each source title/path once rather than once per
        // sub-question, so the gap scan stays O(sub_questions + sources)
        // allocations instead of O(sub_questions x sources).
        let lowered_sources: Vec<(String, String)> = state
            .sources
            .iter()
            .filter(|s| s.has_body())
            .map(|s| (s.title().to_lowercase(), s.path_or_url().to_lowercase()))
            .collect();
        let mut gaps = Vec::new();
        for sq in &state.plan.sub_questions {
            let question_lower = sq.question.to_lowercase();
            let words: Vec<&str> = question_lower.split_whitespace().collect();
            let has_source = lowered_sources
                .iter()
                .any(|(title, path)| words.iter().any(|w| title.contains(w) || path.contains(w)));
            if !has_source {
                gaps.push(EvidenceGap {
                    id: format!("gap-{}", sq.id),
                    description: format!(
                        "No direct source found for sub-question: {}",
                        sq.question
                    ),
                    sub_question_ids: vec![sq.id.clone()],
                    resolved: false,
                });
            }
        }

        CriticResult {
            score: Some(score),
            gaps,
        }
    }

    /// Scores from sub-question coverage alone; the draft is never read.
    fn needs_analysis(&self) -> bool {
        false
    }
}

/// Forwards [`GatherEvent`]s from the web gatherer into the session observer as
/// [`SessionEvent`]s, and records failures in the shared state.
#[derive(Clone)]
struct StateGatherForwarder {
    observer: Arc<dyn SessionObserver>,
}

impl GatherObserver for StateGatherForwarder {
    fn on_event(&self, event: GatherEvent) {
        match event {
            GatherEvent::SearchFailed { error } => {
                self.observer.on_event(SessionEvent::SourceFailed {
                    source: None,
                    error,
                });
            }
            GatherEvent::FetchFailed { url, error } => {
                self.observer.on_event(SessionEvent::SourceFailed {
                    source: Some(url.clone()),
                    error,
                });
                self.observer.on_event(SessionEvent::WebFetchFailed {
                    url,
                    error: String::new(),
                });
            }
            GatherEvent::PageRefused { url, kind, reason } => {
                self.observer
                    .on_event(SessionEvent::WebPageRefused { url, kind, reason });
            }
            GatherEvent::SourceExcluded { url, reason } => {
                // Policy rejections are not fetch failures: forward only the
                // dedicated exclusion event so failure counters stay clean.
                self.observer
                    .on_event(SessionEvent::WebSourceExcluded { url, reason });
            }
            GatherEvent::QueriesDecomposed { queries } => {
                self.observer
                    .on_event(SessionEvent::QueriesDecomposed { queries });
            }
            GatherEvent::QuerySearched { query } => {
                self.observer
                    .on_event(SessionEvent::WebQuerySearched { query });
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
            GatherEvent::SearchReturnedNoHits
            | GatherEvent::SearchRetrying { .. }
            | GatherEvent::SearchPartiallyFailed { .. }
            | GatherEvent::VaultStoreFailed { .. }
            | GatherEvent::SearchBudgetExhausted { .. }
            | GatherEvent::ProviderCallsSummary { .. }
            | GatherEvent::WidthSweepSummary { .. } => {
                // Retry/partial-failure diagnostics and the summary are
                // surfaced by the session-level forwarder; the engine only
                // needs the sources delivered via SourceCaptured.
            }
            GatherEvent::VaultSufficient { .. } => {
                // Vault-only short-circuit: forwarded as a diagnostic in the
                // session forwarder; the iterative engine only needs to know
                // the gather returned sources.
            }
            GatherEvent::PhaseStarted { deadline_secs } => {
                // FR-009: forward the effective web-phase deadline as a
                // `web_phase_start` RunStep so UI layers can render a live
                // countdown, matching the session-level forwarder.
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
                // Phase deadline truncation: surface the same `web_deadline`
                // RunStep diagnostic the session forwarder emits so the TUI
                // shows the deadline was reached and how many sources were
                // kept. The engine keeps the partial sources it already
                // received via SourceCaptured.
                self.observer.on_event(SessionEvent::RunStep {
                    step: "web_deadline".to_string(),
                    status: crate::run_manifest::StepStatus::Skipped.as_str().to_string(),
                    detail: Some(format!(
                        "web phase deadline of {deadline_secs}s reached; proceeding with {captured} captured source(s)"
                    )),
                });
            }
        }
    }
}

/// The iterative research engine.
#[derive(Clone)]
pub struct IterativeEngine {
    planner: Arc<dyn Planner>,
    web: Option<WebGatherer>,
    analysis: Arc<dyn AnalysisEngine>,
    critic: Arc<dyn Critic>,
    config: EngineConfig,
    /// The run's web-phase deadline (FR-006): one instant for the whole
    /// pass, shared by every iteration's gathering. `None` disables it.
    web_phase_deadline: Option<std::time::Instant>,
}

impl std::fmt::Debug for IterativeEngine {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("IterativeEngine")
            .field("has_web", &self.web.is_some())
            .field("max_iterations", &self.config.max_iterations)
            .finish_non_exhaustive()
    }
}

impl IterativeEngine {
    /// Build an engine with the given planner, optional web gatherer, analysis
    /// engine, critic, and configuration.
    pub fn new(
        planner: Arc<dyn Planner>,
        web: Option<WebGatherer>,
        analysis: Arc<dyn AnalysisEngine>,
        critic: Arc<dyn Critic>,
        config: EngineConfig,
    ) -> Self {
        Self {
            planner,
            web,
            analysis,
            critic,
            config,
            web_phase_deadline: None,
        }
    }

    /// Bound the whole pass's web gathering by one wall-clock deadline
    /// (FR-006), a hard limit: every iteration's gathering stops at the same
    /// instant, and no iteration starts once it has passed. It is not renewed
    /// per iteration, so the run's web phase as a whole stays within the
    /// configured `--web-time`. `None` disables the deadline.
    #[must_use]
    pub fn with_phase_deadline(mut self, deadline: Option<std::time::Instant>) -> Self {
        self.web_phase_deadline = deadline;
        self
    }

    /// Run the iterative loop from scratch for `topic`, returning the final
    /// state. The `observer` receives all lifecycle events.
    pub async fn run(
        &self,
        topic: &str,
        observer: Arc<dyn SessionObserver>,
    ) -> anyhow::Result<ResearchState> {
        let mut state = ResearchState::new(topic);
        // The planner runs inside the web phase, so the deadline bounds it
        // too: a plan cut off by the deadline ends the pass with an empty
        // state, as a pass whose iterations ran out of time would.
        let plan = match self.web_phase_deadline {
            Some(deadline) => {
                let left = deadline.saturating_duration_since(std::time::Instant::now());
                if left.is_zero() {
                    None
                } else {
                    tokio::time::timeout(left, self.planner.plan(topic))
                        .await
                        .ok()
                }
            }
            None => Some(self.planner.plan(topic).await),
        };
        let Some(plan) = plan else {
            tracing::info!(
                "iterative engine: web deadline reached while planning; ending the pass"
            );
            observer.on_event(SessionEvent::IterationCompleted {
                iteration: 0,
                score: state.evaluation_score,
            });
            return Ok(state);
        };
        state.plan = plan?;
        observer.on_event(SessionEvent::PlanUpdated {
            sub_questions: state
                .plan
                .sub_questions
                .iter()
                .map(|sq| sq.question.clone())
                .collect(),
        });

        let mut stopper = AdaptiveStopper::new(self.config.max_iterations)
            .with_force_deeper(self.config.force_deeper);

        loop {
            let iteration = state.iteration_count + 1;
            let decision = stopper.decide(iteration, state.evaluation_score, state.is_complete());
            // Past the web deadline an iteration could gather nothing, so the
            // pass ends with what it holds.
            let out_of_time = self
                .web_phase_deadline
                .is_some_and(|d| d <= std::time::Instant::now());
            if out_of_time {
                tracing::info!(
                    iteration,
                    "iterative engine: web deadline reached; ending the pass"
                );
            }
            if decision.should_stop() || out_of_time {
                observer.on_event(SessionEvent::IterationCompleted {
                    iteration: state.iteration_count,
                    score: state.evaluation_score,
                });
                break;
            }

            let result = self.run_iteration(&mut state, observer.clone()).await?;
            state.increment_iteration();

            // Evaluate and update gaps. A synthesis failure is surfaced through
            // the observer rather than being silently dropped by `.ok()`
            // (FUNC-029), so the critic runs against a clearly-absence result.
            // A critic that does not read the draft gets none: synthesizing
            // it would be an LLM call whose output is thrown away (R-11).
            let needs_analysis = self.critic.needs_analysis();
            let analysis = if !needs_analysis {
                None
            } else {
                match self.synthesize(&state).await {
                    Ok(analysis) => Some(analysis),
                    Err(e) => {
                        tracing::warn!(error = %e, "iterative engine: synthesis failed");
                        observer.on_event(SessionEvent::Synthesis(
                            SynthesisEvent::SynthesizeResult {
                                outcome: SynthesizeOutcome::FallbackError,
                                detail: Some(format!("synthesis failed: {e}")),
                            },
                        ));
                        None
                    }
                }
            };
            let critic_result = self.critic.evaluate(&state, analysis.as_ref()).await;
            state.set_evaluation_score(critic_result.score.unwrap_or(0));
            // Reconcile against this evaluation: a gap the critic reports is
            // open (again, if an earlier pass had closed it), and a recorded
            // gap it no longer reports has been resolved by the evidence now
            // held. Queuing a follow-up never closes a gap by itself.
            let reported: std::collections::HashSet<&str> =
                critic_result.gaps.iter().map(|g| g.id.as_str()).collect();
            for gap in &mut state.gaps {
                gap.resolved = !reported.contains(gap.id.as_str());
            }
            for gap in critic_result.gaps {
                if !state.gaps.iter().any(|g| g.id == gap.id) {
                    state.gaps.push(gap);
                }
            }

            observer.on_event(SessionEvent::Synthesis(SynthesisEvent::CriticResult {
                score: state.evaluation_score,
                gaps: state
                    .active_gaps()
                    .iter()
                    .map(|g| g.description.clone())
                    .collect(),
            }));

            // Verify claims from the synthesis step (T-010). Without a draft
            // there is nothing to verify.
            if needs_analysis {
                let verification = self.verify(&state, analysis.as_ref()).await;
                observer.on_event(SessionEvent::VerificationResult {
                    passed: verification.passed,
                    issues: verification.issues.clone(),
                });
            }

            // Follow-up bridge queries from active gaps (FR-005). Each new
            // one is queued as a pending sub-question so the next iteration
            // searches it (`run_iteration` only works on pending
            // sub-questions); the query dedup keeps a gap that stays open from
            // being queued again. After the last allowed iteration nothing
            // would research them, so they are reported but not queued.
            let another_iteration = state.iteration_count < self.config.max_iterations;
            let gaps: Vec<(String, String)> = state
                .active_gaps()
                .iter()
                .map(|g| {
                    let query = format!("{} evidence for {}", g.description, topic);
                    (g.id.clone(), query)
                })
                .collect();
            if !gaps.is_empty() {
                let mut queries = Vec::with_capacity(gaps.len());
                for (gap_id, query) in gaps {
                    if another_iteration && !state.follow_up_queries.contains(&query) {
                        state.add_follow_up_query(query.clone());
                        state.add_sub_question(format!("follow-up-{gap_id}"), query.clone(), 1);
                    }
                    queries.push(query);
                }
                observer.on_event(SessionEvent::FollowUpQueries { queries });
            }

            observer.on_event(SessionEvent::IterationCompleted {
                iteration,
                score: state.evaluation_score,
            });

            if result.answered.is_empty() && result.sources_added == 0 && !self.config.force_deeper
            {
                // No progress and not forced deeper: stop early.
                break;
            }
        }

        Ok(state)
    }

    /// Run a single iteration over pending sub-questions. Pending questions
    /// are processed concurrently up to `max_concurrency` (T-016).
    async fn run_iteration(
        &self,
        state: &mut ResearchState,
        observer: Arc<dyn SessionObserver>,
    ) -> anyhow::Result<IterationResult> {
        let pending: Vec<String> = state
            .pending_sub_questions()
            .iter()
            .map(|sq| sq.id.clone())
            .collect();
        if pending.is_empty() {
            return Ok(IterationResult::default());
        }

        let mut result = IterationResult::default();
        let max_sources = self.config.max_sources_per_question;
        let forwarder = StateGatherForwarder {
            observer: observer.clone(),
        };
        // FR-006: every iteration shares the pass's one deadline.
        let phase_deadline = self.web_phase_deadline;

        let questions: std::collections::HashMap<String, String> = pending
            .iter()
            .filter_map(|id| {
                state
                    .plan
                    .sub_questions
                    .iter()
                    .find(|sq| sq.id == *id)
                    .map(|sq| (id.clone(), sq.question.clone()))
            })
            .collect();

        let engine = self.clone();
        let tasks: Vec<_> = pending
            .into_iter()
            .map(|id| {
                let engine = engine.clone();
                let forwarder = forwarder.clone();
                let question = questions.get(&id).cloned().unwrap_or_default();
                async move {
                    (
                        id.clone(),
                        question.clone(),
                        engine
                            .gather_for_question(&question, max_sources, &forwarder, phase_deadline)
                            .await,
                    )
                }
            })
            .collect();

        let concurrency = self.config.max_concurrency.max(1);
        let mut stream = futures::stream::iter(tasks).buffer_unordered(concurrency);
        while let Some((id, question, gather_result)) = stream.next().await {
            state.set_sub_question_status(&id, SubQuestionStatus::InProgress);
            observer.on_event(SessionEvent::SubQuestionStatusChanged {
                id: id.clone(),
                status: SubQuestionStatus::InProgress.as_str().to_string(),
            });

            match gather_result {
                Ok((sources, outside_window)) => {
                    state.outside_window += outside_window;
                    if sources.is_empty() {
                        state.record_failed_source(Some(&question), "no web sources captured");
                        observer.on_event(SessionEvent::SourceFailed {
                            source: Some(question.clone()),
                            error: "no web sources captured".into(),
                        });
                    } else {
                        for src in sources {
                            if let Source::Web {
                                url,
                                title,
                                search_tool,
                                search_engine,
                                body,
                                language,
                                oa_recovery,
                                media_type,
                                ..
                            } = &src
                            {
                                let body_preview: String = body
                                    .lines()
                                    .filter(|l| !l.trim_start().starts_with("```"))
                                    .collect::<Vec<_>>()
                                    .join("\n")
                                    .chars()
                                    .take(crate::web_gatherer::MIN_EXTRACTABLE_CONTENT_CHARS)
                                    .collect();
                                let lang = language
                                    .as_deref()
                                    .map(str::to_uppercase)
                                    .unwrap_or_else(|| "UNKNOWN".to_string());
                                observer.on_event(SessionEvent::WebCaptured {
                                    url: url.clone(),
                                    title: title.clone(),
                                    search_tool: search_tool.clone(),
                                    search_engine: search_engine.clone(),
                                    body_preview,
                                    language: lang,
                                    oa_recovery: oa_recovery.clone(),
                                    media_type: media_type.clone(),
                                });
                            }
                            state.add_source(src);
                            result.sources_added += 1;
                        }
                    }
                }
                Err(e) => {
                    state.record_failed_source(Some(&question), e.to_string());
                    observer.on_event(SessionEvent::SourceFailed {
                        source: Some(question.clone()),
                        error: e.to_string(),
                    });
                }
            }

            state.set_sub_question_status(&id, SubQuestionStatus::Answered);
            observer.on_event(SessionEvent::SubQuestionStatusChanged {
                id: id.clone(),
                status: SubQuestionStatus::Answered.as_str().to_string(),
            });
            result.answered.push(id);
        }

        Ok(result)
    }

    async fn gather_for_question(
        &self,
        question: &str,
        max_sources: usize,
        forwarder: &StateGatherForwarder,
        phase_deadline: Option<std::time::Instant>,
    ) -> Result<(Vec<Source>, usize), WebGatherError> {
        if let Some(web) = &self.web {
            web.clone()
                .with_phase_deadline(phase_deadline)
                .gather_with_observer(question, max_sources, Some(forwarder))
                .await
                .map(|r| (r.sources, r.outside_window))
        } else {
            Ok((Vec::new(), 0))
        }
    }

    /// Attach a JSONL gather log to the web gatherer so every candidate URL
    /// and its capture/rejection outcome is recorded under `<log_dir>/`.
    /// No-op when web gathering is disabled.
    #[must_use]
    pub fn with_gather_log(mut self, log: crate::gather_log::GatherLog) -> Self {
        if let Some(web) = self.web.take() {
            self.web = Some(web.with_gather_log(log));
        }
        self
    }

    /// Run the analysis engine over the current sources, if any.
    async fn synthesize(&self, state: &ResearchState) -> anyhow::Result<AnalysisResult> {
        let bodies = build_source_bodies(&state.sources, |src| {
            src.body().and_then(|b| {
                if b.is_empty() {
                    None
                } else {
                    Some(b.to_string())
                }
            })
        });
        self.analysis.analyze(&state.plan.topic, &bodies).await
    }

    /// Verify claims in the analysis against the current sources.
    async fn verify(
        &self,
        state: &ResearchState,
        analysis: Option<&AnalysisResult>,
    ) -> crate::verify::VerificationResult {
        let verifier = crate::verify::KeywordVerifier::new();
        verifier.verify(state, analysis).await
    }
}

#[cfg(test)]
#[path = "../tests/inline/engine_tests.rs"]
mod tests;

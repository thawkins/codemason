//! Corpus analysis, narrative synthesis, quality passes and document
//! assembly for a research session.

use super::{
    AnalysisArtifacts, AnalysisEvent, ResearchSession, RunState, SessionConfig, SessionEvent,
    SessionObserver, SessionPhase, SynthesisArtifacts, SynthesisEvent, SynthesizeOutcome,
    build_web_index_map, cross_references_from, default_findings, default_open_questions,
    default_summary, default_top_implications, map_analysis_outcome, read_source_body,
    select_top_relevance_sources, truncation_detail,
};
use crate::analysis::{
    AnalysisEngine, AnalysisOutcome, AnalysisResult, FindingNumbers, LlmAnalysisEngine,
    build_source_bodies,
};
use crate::cite_checker::{CitationCheckResult, check_citations, mark_unsupported_citations};
use crate::contradiction::{
    ContradictionConfig, ContradictionGraph, build_contradiction_graph,
    build_contradiction_graph_with,
};
use crate::corpus_critic::{GapFetchResult, build_corpus_critic};
use crate::digest::{build_evidence_digest, build_triple_draft};
use crate::document::ResearchDocument;
use crate::item::ResearchItem;
use crate::locus::{analyze_loci, investigate_depth};
use crate::patcher::{PatchResult, build_surgical_patches};
use crate::readability::{PolishResult, ReadabilityAudit, audit_readability, polish_with_numbers};
use crate::recipe::run::Card;
use crate::reconcile::{build_cross_locus_reconcile, build_source_tensions};
use crate::research_name::ResearchName;
use crate::run_config::OutputFormat;
use crate::run_manifest::RunStep;
use crate::source::Source;
use crate::support::{SitePage, SupportInputs, site_types};
use crate::tier_router::{TierRouter, TierRouterToSessionObserver};
use std::sync::Arc;

impl ResearchSession {
    /// Run the deterministic analysis steps between gathering and synthesis:
    /// the corpus analyses, the gap-fill fetch and the triple draft.
    ///
    /// # Arguments
    /// * `config` - the run configuration.
    /// * `observer` - receives one analysis event per step that runs.
    /// * `state` - gap-fill sources are appended to its sources.
    /// * `router` / `router_observer` - the tier router and its event bridge.
    ///
    /// # Returns
    /// Every analysis result (empty for steps the tier skips).
    pub(super) async fn run_analysis(
        &self,
        config: &SessionConfig,
        observer: &Arc<dyn SessionObserver>,
        state: &mut RunState,
        router: &mut TierRouter,
        router_observer: &TierRouterToSessionObserver,
    ) -> AnalysisArtifacts {
        // Apply the `max_synthesis_sources` cap before any analysis: the
        // artefacts store 1-based `[#N]` source positions, and capping later
        // shifted the sources those positions point at. Gap-fill sources are
        // appended after the capped corpus, so earlier positions stay valid.
        state.sources = Self::select_synthesis_sources(config, std::mem::take(&mut state.sources));
        let mut artifacts =
            Self::analyze_corpus_off_worker(config, observer, state, router, router_observer).await;
        artifacts.gap_fetch = self
            .run_gap_fetch(config, observer, state, &artifacts, router, router_observer)
            .await;
        artifacts.triple_draft =
            Self::run_triple_draft(observer, &state.topic, &artifacts, router, router_observer);
        artifacts
    }

    /// [`Self::analyze_corpus`] on the blocking pool (R-19).
    ///
    /// The corpus steps are synchronous scans over every source body (up to
    /// 256 KiB each); on a tokio worker they stall every other task the
    /// worker runs, such as progress events and parallel fetches. The
    /// sources and a copy of the router move to the blocking thread and come
    /// back with the results, so nothing is cloned but the router's small
    /// manifest. A panic in the analysis is re-raised here, as it was when
    /// the steps ran inline.
    async fn analyze_corpus_off_worker(
        config: &SessionConfig,
        observer: &Arc<dyn SessionObserver>,
        state: &mut RunState,
        router: &mut TierRouter,
        router_observer: &TierRouterToSessionObserver,
    ) -> AnalysisArtifacts {
        let contradiction = config.analysis.contradiction.clone();
        let observer = Arc::clone(observer);
        let sources = std::mem::take(&mut state.sources);
        let topic = state.topic.clone();
        let mut owned_router = router.clone();
        let router_observer = router_observer.clone();
        let joined = tokio::task::spawn_blocking(move || {
            let artifacts = Self::analyze_corpus(
                contradiction.as_ref(),
                &observer,
                &sources,
                &topic,
                &mut owned_router,
                &router_observer,
            );
            (artifacts, sources, owned_router)
        })
        .await;
        match joined {
            Ok((artifacts, sources, owned_router)) => {
                state.sources = sources;
                *router = owned_router;
                artifacts
            }
            Err(e) => match e.try_into_panic() {
                Ok(payload) => std::panic::resume_unwind(payload),
                // Only a runtime shutting down cancels a blocking task; the
                // run is being torn down with it, so its results go unused.
                Err(e) => {
                    tracing::error!(error = %e, "research: corpus analysis task was cancelled");
                    AnalysisArtifacts {
                        contradiction_graph: None,
                        loci: crate::locus::LocusSet::empty(),
                        depth_investigation: Vec::new(),
                        cross_locus_reconcile: crate::reconcile::CrossLocusReconcile::empty(),
                        source_tensions: crate::reconcile::SourceTensions::empty(),
                        evidence_digest: crate::digest::EvidenceDigest::empty(),
                        corpus_critic: crate::corpus_critic::CorpusCriticReport::empty(),
                        gap_fetch: GapFetchResult::empty(),
                        triple_draft: crate::digest::TripleDraft::empty(),
                    }
                }
            },
        }
    }

    /// Run the width-sweep through corpus-critic router steps over the
    /// gathered sources.
    ///
    /// # Arguments
    /// * `contradiction` - the optional contradiction configuration.
    /// * `observer` - receives one analysis event per step that runs.
    /// * `sources` / `topic` - the gathered corpus and the run's topic.
    /// * `router` / `router_observer` - the tier router and its event bridge.
    ///
    /// # Returns
    /// The analysis results, with an empty gap fetch and triple draft.
    fn analyze_corpus(
        contradiction: Option<&crate::contradiction::ContradictionConfig>,
        observer: &Arc<dyn SessionObserver>,
        sources: &[Source],
        topic: &str,
        router: &mut TierRouter,
        router_observer: &TierRouterToSessionObserver,
    ) -> AnalysisArtifacts {
        // -- Synthesize -----------------------------------------------------
        // Advance the tier router to mark WidthSweep/DepthInvestigation-style
        // steps as completed. Full tier: we keep adversarial steps as
        // skipped-stubs until T-006..T-015 implement them.
        router.run_step_if(RunStep::WidthSweep, router_observer, || {});
        // -- Contradiction Graph (T-007) ------------------------------------
        // Run the deterministic contradiction-graph step for tiers that
        // include it, emit the result as a session event, and keep the graph
        // for the assembled document.
        let contradiction_graph: Option<ContradictionGraph> =
            router.run_step_if(RunStep::ContradictionGraph, router_observer, || {
                let graph = match contradiction {
                    Some(cfg) => build_contradiction_graph_with(sources, cfg),
                    None => build_contradiction_graph(sources),
                };
                observer.on_event(SessionEvent::Analysis(AnalysisEvent::ContradictionGraph {
                    sources_scanned: sources.len(),
                    edges: graph.edges.clone(),
                }));
                graph
            });

        // -- Loci Analysis (T-008) ------------------------------------------
        let loci = router
            .run_step_if(RunStep::LociAnalysis, router_observer, || {
                let loci = analyze_loci(sources);
                observer.on_event(SessionEvent::Analysis(AnalysisEvent::LociAnalysis {
                    sources_scanned: sources.len(),
                    loci: loci.clone(),
                }));
                loci
            })
            .unwrap_or_else(crate::locus::LocusSet::empty);

        // -- Depth Investigation (T-008) ------------------------------------
        let depth_investigation = router
            .run_step_if(RunStep::DepthInvestigation, router_observer, || {
                let investigations = investigate_depth(&loci);
                observer.on_event(SessionEvent::Analysis(AnalysisEvent::DepthInvestigation {
                    investigations: investigations.clone(),
                }));
                investigations
            })
            .unwrap_or_default();

        // -- Cross-Locus Reconcile (T-009) ---------------------------------
        let cross_locus_reconcile = router
            .run_step_if(RunStep::CrossLocusReconcile, router_observer, || {
                let reconcile =
                    build_cross_locus_reconcile(&loci, contradiction_graph.as_ref(), sources.len());
                observer.on_event(SessionEvent::Analysis(AnalysisEvent::CrossLocusReconcile {
                    reconcile: reconcile.clone(),
                }));
                reconcile
            })
            .unwrap_or_else(crate::reconcile::CrossLocusReconcile::empty);

        // -- Source Tensions (T-009) -----------------------------------------
        let source_tensions = router
            .run_step_if(RunStep::SourceTensions, router_observer, || {
                let tensions = build_source_tensions(&loci, contradiction_graph.as_ref(), sources);
                observer.on_event(SessionEvent::Analysis(AnalysisEvent::SourceTensions {
                    tensions: tensions.clone(),
                }));
                tensions
            })
            .unwrap_or_else(crate::reconcile::SourceTensions::empty);

        // -- Evidence Digest (T-011) ----------------------------------------
        let evidence_digest = router
            .run_step_if(RunStep::EvidenceDigest, router_observer, || {
                let digest = build_evidence_digest(
                    sources,
                    &loci,
                    &depth_investigation,
                    contradiction_graph.as_ref(),
                );
                observer.on_event(SessionEvent::Analysis(AnalysisEvent::EvidenceDigest {
                    digest: digest.clone(),
                }));
                digest
            })
            .unwrap_or_else(crate::digest::EvidenceDigest::empty);

        // Corpus Critic (T-010)
        let corpus_critic = router
            .run_step_if(RunStep::CorpusCritic, router_observer, || {
                let report = build_corpus_critic(
                    sources,
                    &loci,
                    &evidence_digest,
                    &source_tensions,
                    contradiction_graph.as_ref(),
                    None,
                    topic,
                );
                observer.on_event(SessionEvent::Analysis(AnalysisEvent::CorpusCritic {
                    report: report.clone(),
                }));
                report
            })
            .unwrap_or_else(crate::corpus_critic::CorpusCriticReport::empty);

        AnalysisArtifacts {
            contradiction_graph,
            loci,
            depth_investigation,
            cross_locus_reconcile,
            source_tensions,
            evidence_digest,
            corpus_critic,
            gap_fetch: GapFetchResult::empty(),
            triple_draft: crate::digest::TripleDraft::empty(),
        }
    }

    /// Run the triple-draft router step from the evidence digest.
    ///
    /// # Arguments
    /// * `observer` - receives the `TripleDraft` event.
    /// * `topic` - the research topic.
    /// * `artifacts` - supplies the evidence digest.
    /// * `router` / `router_observer` - the tier router and its event bridge.
    ///
    /// # Returns
    /// The triple draft (empty when the step does not run).
    fn run_triple_draft(
        observer: &Arc<dyn SessionObserver>,
        topic: &str,
        artifacts: &AnalysisArtifacts,
        router: &mut TierRouter,
        router_observer: &TierRouterToSessionObserver,
    ) -> crate::digest::TripleDraft {
        // Triple Draft (T-011)
        router
            .run_step_if(RunStep::TripleDraft, router_observer, || {
                let draft = build_triple_draft(&artifacts.evidence_digest, topic);
                observer.on_event(SessionEvent::Analysis(AnalysisEvent::TripleDraft {
                    draft: draft.clone(),
                }));
                draft
            })
            .unwrap_or_else(crate::digest::TripleDraft::empty)
    }

    /// Run the synthesize step: cap the sources, synthesize with the
    /// final-report engine, fill empty fields from the mechanical fallback,
    /// and run the deterministic 4-critic audit.
    ///
    /// # Arguments
    /// * `config` - supplies the source cap and final-report model.
    /// * `observer` - receives the synthesis phase, result and audit events.
    /// * `state` - its sources are replaced by the synthesis sources.
    /// * `artifacts` - the analysis results the audit reads.
    /// * `router` / `router_observer` - the tier router and its event bridge.
    ///
    /// # Returns
    /// The synthesis results, with empty patch, cite-check, polish and
    /// readability results.
    pub(super) async fn run_synthesize_step(
        &self,
        config: &SessionConfig,
        observer: &Arc<dyn SessionObserver>,
        state: &RunState,
        artifacts: &AnalysisArtifacts,
        router: &mut TierRouter,
        router_observer: &TierRouterToSessionObserver,
    ) -> SynthesisArtifacts {
        // -- Synthesize (T-012) --------------------------------------------
        // The synthesize step runs the LLM (or deterministic fallback) and,
        // immediately after, runs the deterministic 4-critic audit. Both are
        // reported through the tier router so the pipeline manifest is accurate.

        if let Some(step) = router.next_step()
            && step == RunStep::Synthesize
        {
            router.start_step(RunStep::Synthesize, router_observer);
        }

        observer.on_event(SessionEvent::Phase {
            phase: SessionPhase::Synthesize,
        });
        // Decide which fallback path we'll take *before* calling the engine
        // so we can attribute the resulting summary correctly in the UI.
        // FR-013: resolve the final-report engine once, so the outcome is
        // classified by the engine that actually synthesizes.
        let (final_engine, final_model_label) =
            self.final_report_engine(config.models.final_report_model.as_deref());
        let has_llm_engine = !final_engine.is_noop_marker();
        self.log_run_event(
            "synthesize_start",
            serde_json::json!({
                "sources": state.sources.len(),
                "has_llm_engine": has_llm_engine,
            }),
        );
        let card = Card::new(observer.clone());
        if has_llm_engine {
            card.waits_for("writing the report");
        }
        let (mut analysis, synth_outcome, synth_detail) = self
            .synthesize_with_outcome(state, &final_engine, has_llm_engine)
            .await;
        if has_llm_engine {
            card.waits_for("");
        }
        observer.on_event(SessionEvent::Synthesis(SynthesisEvent::SynthesizeResult {
            outcome: synth_outcome,
            detail: synth_detail.clone(),
        }));

        // Persist the synthesis outcome to the run log so offline post-mortems
        // can see whether the LLM engine failed and why.
        self.log_run_event(
            "synthesize_result",
            serde_json::json!({
                "outcome": synth_outcome.as_str(),
                "detail": synth_detail,
                "sources": state.sources.len(),
            }),
        );

        Self::fill_fallback_analysis(
            &mut analysis,
            &state.sources,
            &state.topic,
            synth_outcome,
            synth_detail.as_deref(),
        );
        let synthesis_audit = self.audit_synthesis(observer, state, artifacts, &analysis);

        if let Some(step) = router.next_step()
            && step == RunStep::Synthesize
        {
            router.finish_step(RunStep::Synthesize, router_observer);
        }

        SynthesisArtifacts {
            analysis,
            synth_outcome,
            final_model_label,
            synthesis_audit,
            patch_result: PatchResult::empty(),
            cite_check: CitationCheckResult::empty(),
            polish_result: PolishResult::empty(),
            readability_audit: ReadabilityAudit::empty(),
        }
    }

    /// Sort the sites of `sources` by type, for the source support lines of the
    /// report. The run's model is asked at most once.
    ///
    /// # Arguments
    /// * `observer` - shows the ask on the progress card.
    /// * `sources` - the sources that the report cites.
    /// * `findings` - the findings as the report shows them.
    /// * `contradictions` - how the run looked for contradictions, if it did.
    ///
    /// # Errors
    /// [`crate::manager::ResearchError::Cancelled`] when the run was stopped. A failed ask is
    /// a note in the result.
    pub(super) async fn support_inputs(
        &self,
        observer: &Arc<dyn SessionObserver>,
        sources: &[Source],
        findings: &[String],
        contradictions: Option<ContradictionConfig>,
    ) -> crate::manager::Result<SupportInputs> {
        let model = self.recipe_model(observer.clone()).ok(); // INTENTIONAL: the rules do without
        let pages = SitePage::of_sources(sources, findings);
        let (site_types, note) = site_types(model.as_ref(), &pages).await;
        if self
            .cancel
            .as_ref()
            .is_some_and(crate::cancel::RunCancel::is_cancelled)
        {
            return Err(crate::manager::ResearchError::Cancelled);
        }
        Ok(SupportInputs {
            site_types,
            note,
            contradictions,
        })
    }

    /// Apply the optional `max_synthesis_sources` cap.
    ///
    /// # Arguments
    /// * `config` - supplies the cap.
    /// * `sources` - the gathered sources.
    ///
    /// # Returns
    /// The top sources by relevance when over the cap, otherwise `sources`.
    pub(super) fn select_synthesis_sources(
        config: &SessionConfig,
        sources: Vec<Source>,
    ) -> Vec<Source> {
        // E-003: apply the max_synthesis_sources cap when configured. Select
        // the highest-relevance sources so the LLM sees the most valuable
        // evidence. `--use-low-relevance` sources are already in the pool
        // when `use_low_relevance` is true; the cap just picks the top N by
        // relevance rank.
        if let Some(cap) = config.analysis.max_synthesis_sources {
            if sources.len() > cap {
                tracing::info!(
                    total = sources.len(),
                    cap,
                    "research: applying max_synthesis_sources cap"
                );
                select_top_relevance_sources(&sources, cap)
            } else {
                sources
            }
        } else {
            sources
        }
    }

    /// Synthesize the sources and classify the outcome for the UI.
    ///
    /// # Arguments
    /// * `state` - supplies the name, topic, synthesis sources and brief.
    /// * `final_engine` - the final-report analysis engine.
    /// * `has_llm_engine` - `false` when the engine is the no-op marker.
    ///
    /// # Returns
    /// The analysis, its outcome, and the error text when synthesis failed.
    async fn synthesize_with_outcome(
        &self,
        state: &RunState,
        final_engine: &Arc<dyn AnalysisEngine>,
        has_llm_engine: bool,
    ) -> (AnalysisResult, SynthesizeOutcome, Option<String>) {
        match self
            .synthesize(
                &state.name,
                &state.topic,
                &state.sources,
                state.effective_brief.as_deref(),
                final_engine,
            )
            .await
        {
            // Map the engine's AnalysisOutcome to the user-facing
            // SynthesizeOutcome. When no LLM engine is wired in
            // (NoopAnalysisEngine), the default analyze_with_outcome
            // returns AnalysisOutcome::Llm, but we override to NoLlm
            // so the UI is transparent about the provenance.
            Ok((result, engine_outcome)) => {
                let synth = if has_llm_engine {
                    map_analysis_outcome(engine_outcome)
                } else {
                    SynthesizeOutcome::NoLlm
                };
                (result, synth, truncation_detail(engine_outcome))
            }
            Err(e) => {
                // Log at error level (not warn) so it's visible by default
                // - synthesis failures are the reason RESEARCH.md ends up
                // looking skeletal, and the user needs to know.
                tracing::error!(
                    error = %e,
                    "research: synthesis failed; falling back to mechanical summary"
                );
                (
                    AnalysisResult::default(),
                    SynthesizeOutcome::FallbackError,
                    Some(e.to_string()),
                )
            }
        }
    }

    /// Populate empty analysis fields with deterministic fallback content and
    /// prefix the summary with the engine error when synthesis failed.
    ///
    /// # Arguments
    /// * `analysis` - the synthesized analysis, filled in place.
    /// * `sources` - the synthesis sources.
    /// * `topic` - the research topic.
    /// * `synth_outcome` - the synthesis outcome.
    /// * `synth_detail` - the synthesis error text, if any.
    pub(super) fn fill_fallback_analysis(
        analysis: &mut AnalysisResult,
        sources: &[Source],
        topic: &str,
        synth_outcome: SynthesizeOutcome,
        synth_detail: Option<&str>,
    ) {
        // Populate empty analysis fields with deterministic fallback content
        // before the audit and patcher run. The mechanical digest is the
        // narrative that actually ships when the LLM engine fails or is not
        // wired, so auditing an empty analysis produced a 0/100 verdict that
        // contradicted the document (FINDINGS.md P0).
        let had_llm_analysis = synth_outcome == SynthesizeOutcome::Llm;
        if analysis.summary.is_empty() {
            analysis.summary = default_summary(sources, topic);
        }
        if analysis.findings.is_empty() {
            analysis.findings = default_findings(sources, topic);
        }
        if analysis.cross_references.is_empty() {
            analysis.cross_references = cross_references_from(sources);
        }
        if analysis.open_questions.is_empty() && !had_llm_analysis {
            analysis.open_questions = default_open_questions(sources, topic);
        }
        if analysis.top_implications.is_empty() && !had_llm_analysis {
            analysis.top_implications = default_top_implications(&analysis.findings, topic);
        }
        // A detail on an LLM synthesis is a warning about an answer that was
        // used (an output-limit stop), not a failure: the LLM findings ship.
        if had_llm_analysis && let Some(warning) = synth_detail {
            analysis.summary = format!("_Warning: {warning}._\n\n{}", analysis.summary);
        } else if let Some(err) = synth_detail {
            analysis.summary = format!(
                "_Synthesis engine failed ({}): {} - the fallback mechanical digest is shown below._\n\n{}",
                synth_outcome.as_str(),
                err,
                analysis.summary
            );
        }
    }

    /// Run the deterministic 4-critic audit against the final narrative.
    ///
    /// # Arguments
    /// * `observer` - receives the `SynthesisAudit` event.
    /// * `state` - supplies the synthesis sources and topic.
    /// * `artifacts` - the analysis results the audit reads.
    /// * `analysis` - the synthesized narrative.
    ///
    /// # Returns
    /// The audit, which is also written to the run log.
    fn audit_synthesis(
        &self,
        observer: &Arc<dyn SessionObserver>,
        state: &RunState,
        artifacts: &AnalysisArtifacts,
        analysis: &AnalysisResult,
    ) -> crate::synthesis::SynthesisAudit {
        // Run the deterministic 4-critic audit against the final narrative and
        // emit the structured report for the UI and the assembled document.
        let synthesis_audit = crate::synthesis::build_synthesis_audit(
            &state.sources,
            &artifacts.evidence_digest,
            &artifacts.triple_draft,
            &state.topic,
            &artifacts.loci,
            artifacts.contradiction_graph.as_ref(),
            Some(analysis),
        );
        observer.on_event(SessionEvent::Synthesis(SynthesisEvent::SynthesisAudit {
            audit: synthesis_audit.clone(),
        }));
        self.log_run_event(
            "synthesis_audit",
            serde_json::json!({
                "overall_score": synthesis_audit.overall_score,
                "recommendation": synthesis_audit.recommendation,
                "sources_used": synthesis_audit.sources_used,
                "critic_reports": synthesis_audit.critic_reports.len(),
            }),
        );
        synthesis_audit
    }

    /// Run the critics and surgical-patcher router steps; the patched
    /// analysis replaces the synthesized one.
    ///
    /// # Arguments
    /// * `observer` - receives the `CriticResult` and `SurgicalPatch` events.
    /// * `topic` - the research topic.
    /// * `corpus_critic` - the corpus-critic report the patcher reads.
    /// * `synth` - the synthesis results, patched in place.
    /// * `router` / `router_observer` - the tier router and its event bridge.
    pub(super) fn critique_and_patch(
        observer: &Arc<dyn SessionObserver>,
        topic: &str,
        corpus_critic: &crate::corpus_critic::CorpusCriticReport,
        synth: &mut SynthesisArtifacts,
        router: &mut TierRouter,
        router_observer: &TierRouterToSessionObserver,
    ) {
        // -- Critics (T-012) ------------------------------------------------
        // Emit one CriticResult event per critic report so the UI can see the
        // 4-critic audit subagents individually.
        router.run_step_if(RunStep::Critics, router_observer, || {
            for report in &synth.synthesis_audit.critic_reports {
                observer.on_event(SessionEvent::Synthesis(SynthesisEvent::CriticResult {
                    score: Some(report.score),
                    gaps: report.gaps.clone(),
                }));
            }
        });

        // -- Surgical Patcher (T-013) -------------------------------------
        // Apply deterministic revisions to the draft based on the 4-critic
        // audit and corpus-critic gaps. The patched analysis replaces the
        // original synthesis output for downstream document assembly.
        if let Some(pr) = router.run_step_if(RunStep::Patcher, router_observer, || {
            let pr = build_surgical_patches(
                &synth.synthesis_audit,
                corpus_critic,
                topic,
                &synth.analysis,
            );
            observer.on_event(SessionEvent::Synthesis(SynthesisEvent::SurgicalPatch {
                result: pr.clone(),
            }));
            pr
        }) {
            synth.patch_result = pr;
            synth.analysis = synth.patch_result.patched_analysis.clone();
        }
    }

    /// Run the cite-check, polish and readability-audit router steps, then
    /// cap the findings.
    ///
    /// # Arguments
    /// * `config` - supplies the findings limit.
    /// * `observer` - receives the cite-check, polish and readability events.
    /// * `sources` - the synthesis sources.
    /// * `synth` - the synthesis results, updated in place.
    /// * `router` / `router_observer` - the tier router and its event bridge.
    ///
    /// An unsupported citation is flagged in place rather than failing the run.
    pub(super) fn verify_and_polish(
        config: &SessionConfig,
        observer: &Arc<dyn SessionObserver>,
        sources: &[Source],
        synth: &mut SynthesisArtifacts,
        router: &mut TierRouter,
        router_observer: &TierRouterToSessionObserver,
    ) {
        // -- Cite Check (T-014) -------------------------------------------
        // Verify that every `[#N]` citation in the patched draft is backed by a
        // source in the gathered corpus. Unsupported markers are flagged
        // `[#N?]` so they are not shipped as if verified.
        if let Some(step) = router.next_step()
            && step == RunStep::CiteCheck
        {
            router.start_step(RunStep::CiteCheck, router_observer);
            let cite_check = check_citations(
                &synth.analysis.summary,
                &synth.analysis.findings,
                &synth.analysis.top_implications,
                &synth.analysis.open_questions,
                sources,
            );
            observer.on_event(SessionEvent::Synthesis(SynthesisEvent::CiteCheck {
                result: cite_check.clone(),
            }));
            if !cite_check.gate_open {
                // Flag the unsupported markers rather than abort: one bad
                // `[#N]` must not discard the run's gathering and synthesis.
                // The failure stays visible in the citation-check section.
                tracing::warn!(
                    failed = cite_check.failed_claims.len(),
                    "research: cite-check found unsupported citations; flagging them as [#N?]"
                );
                let analysis = &mut synth.analysis;
                analysis.summary = mark_unsupported_citations(&analysis.summary, sources);
                for text in analysis
                    .findings
                    .iter_mut()
                    .chain(analysis.top_implications.iter_mut())
                    .chain(analysis.open_questions.iter_mut())
                {
                    *text = mark_unsupported_citations(text, sources);
                }
            }
            router.finish_step(RunStep::CiteCheck, router_observer);
            synth.cite_check = cite_check;
        }

        // -- Polish (T-015) -----------------------------------------------
        // Apply deterministic final edits to the narrative before assembly:
        // strip control characters, normalize whitespace, and remove empty
        // paragraphs. This runs for every tier that includes the step.
        if let Some((pr, numbers)) = router.run_step_if(RunStep::Polish, router_observer, || {
            let (pr, numbers) = polish_with_numbers(&mut synth.analysis);
            observer.on_event(SessionEvent::Synthesis(SynthesisEvent::Polish {
                result: pr.clone(),
            }));
            (pr, numbers)
        }) {
            synth.polish_result = pr;
            if let Some(numbers) = numbers {
                Self::renumber_audits(&numbers, synth);
            }
        }

        // -- Readability Audit (T-015) ----------------------------------
        // Run a final deterministic readability audit on the polished draft
        // and surface the score in the assembled document.
        if let Some(ra) = router.run_step_if(RunStep::ReadabilityAudit, router_observer, || {
            let ra = audit_readability(&synth.analysis);
            observer.on_event(SessionEvent::Synthesis(SynthesisEvent::ReadabilityAudit {
                result: ra.clone(),
            }));
            ra
        }) {
            synth.readability_audit = ra;
        }

        // -- Finding cap (spec researchmax; FR-003, FR-010, FR-020, FR-022) --
        // The patcher and polish steps above may reorder or rewrite findings,
        // so the cap runs last: order by reverse relevance against the same
        // sources the References Index uses, truncate to the effective limit,
        // and renumber the survivors contiguously. What the steps above wrote
        // about a finding names it by its old number.
        let max_findings = config.analysis.max_findings;
        let numbers = crate::analysis::cap_findings(&mut synth.analysis, max_findings, sources);
        Self::renumber_audits(&numbers, synth);
        numbers.apply_to_texts(&mut synth.readability_audit.issues);
    }

    /// Rewrite the finding numbers in what the critics, the patcher and the cite
    /// check wrote.
    fn renumber_audits(numbers: &FindingNumbers, synth: &mut SynthesisArtifacts) {
        let audits = synth.synthesis_audit.critic_reports.iter_mut();
        numbers.apply_to_texts(audits.flat_map(|r| r.issues.iter_mut().chain(&mut r.gaps)));
        let patches = synth.patch_result.patches.iter_mut();
        numbers.apply_to_texts(patches.map(|patch| &mut patch.reason));
        numbers.apply_to_texts(&mut synth.cite_check.failed_claims);
        numbers.apply_to_texts(&mut synth.cite_check.issues);
    }

    /// Build the `RESEARCH.md` document from the run state and every stage
    /// result, falling back to mechanical content for empty sections.
    ///
    /// # Arguments
    /// * `config` - supplies the output format and frontmatter flags.
    /// * `state` - supplies the name, title, topic, queries and sources.
    /// * `artifacts` - the analysis results.
    /// * `synth` - the synthesis results.
    /// * `concepts_section` - the rendered concepts section, if any.
    /// * `template_body` - the optional template body.
    /// * `stored_invocation` - the invocation stored on the existing item.
    ///
    /// # Returns
    /// The document, titled from the topic until the final title is chosen.
    pub(super) fn build_document(
        config: &SessionConfig,
        state: &RunState,
        artifacts: AnalysisArtifacts,
        synth: SynthesisArtifacts,
        concepts_section: Option<String>,
        template_body: Option<String>,
        stored_invocation: Option<String>,
    ) -> ResearchDocument {
        let AnalysisArtifacts {
            contradiction_graph,
            loci,
            depth_investigation,
            cross_locus_reconcile,
            source_tensions,
            evidence_digest,
            corpus_critic,
            gap_fetch,
            triple_draft,
        } = artifacts;
        let SynthesisArtifacts {
            analysis,
            synth_outcome: _,
            final_model_label,
            synthesis_audit,
            patch_result,
            cite_check,
            polish_result,
            readability_audit,
        } = synth;
        let synthesis_sources = &state.sources;
        let topic = &state.topic;
        let mut item_with_sources = ResearchItem::new(state.name.clone(), &state.item_title, topic);
        item_with_sources.kind = config.recipe.kind;
        item_with_sources.set_queries(state.web_queries.clone());
        if let Some(model) = final_model_label {
            item_with_sources.model = Some(model);
        }
        // Only set output_format when it is not the default report so the
        // frontmatter stays minimal for the common case.
        if config.output.output_format != OutputFormat::Report {
            item_with_sources.output_format =
                Some(config.output.output_format.as_str().to_string());
        }
        item_with_sources.open_access_recovery = config.resilience.open_access_recovery;
        item_with_sources.url_cloak = config.output.url_cloak;
        item_with_sources.collection.clone_from(&state.collection);
        item_with_sources.tags.clone_from(&state.tags);
        item_with_sources.invocation = config.invocation.clone().or(stored_invocation);
        for s in synthesis_sources {
            item_with_sources.add_source(s.clone());
        }
        let llm_produced_summary = !analysis.summary.is_empty()
            || !analysis.findings.is_empty()
            || !analysis.top_implications.is_empty()
            || !analysis.cross_references.is_empty()
            || !analysis.open_questions.is_empty();
        ResearchDocument {
            item: item_with_sources,
            summary: if analysis.summary.is_empty() {
                default_summary(synthesis_sources, topic)
            } else {
                analysis.summary
            },
            top_implications: if analysis.top_implications.is_empty() {
                if llm_produced_summary {
                    Vec::new()
                } else {
                    // Surface ranked implications from the mechanical
                    // fallback so the section is never empty when no LLM
                    // analysis was available.
                    default_top_implications(&analysis.findings, topic)
                }
            } else {
                analysis.top_implications
            },
            findings: if analysis.findings.is_empty() {
                // FR-011 / T-010: the analysis engine guarantees non-empty
                // findings via the mechanical fallback (see
                // `mechanical_fallback_findings`), so this branch is a
                // defense-in-depth safety net rather than the primary path.
                // It only triggers if a custom `AnalysisEngine`
                // implementation returns `Ok` with empty findings AND the
                // `Llm` outcome (the built-in `LlmAnalysisEngine` never                  // does). `default_findings` keeps RESEARCH.md usable.
                default_findings(synthesis_sources, topic)
            } else {
                analysis.findings
            },
            cross_references: if analysis.cross_references.is_empty() {
                cross_references_from(synthesis_sources)
            } else {
                analysis.cross_references
            },
            open_questions: if analysis.open_questions.is_empty() {
                if llm_produced_summary {
                    Vec::new()
                } else {
                    // Surface suggested open questions from the mechanical
                    // fallback so the section is never empty when no LLM                      // analysis was available.
                    default_open_questions(synthesis_sources, topic)
                }
            } else {
                analysis.open_questions
            },
            contradiction_graph,
            loci: if loci.is_empty() { None } else { Some(loci) },
            depth_investigation: if depth_investigation.is_empty() {
                None
            } else {
                Some(depth_investigation)
            },
            evidence_digest: if evidence_digest.is_empty() {
                None
            } else {
                Some(evidence_digest)
            },
            triple_draft: if triple_draft.is_empty() {
                None
            } else {
                Some(triple_draft)
            },
            cross_locus_reconcile: if cross_locus_reconcile.is_empty() {
                None
            } else {
                Some(cross_locus_reconcile)
            },
            source_tensions: if source_tensions.is_empty() {
                None
            } else {
                Some(source_tensions)
            },
            synthesis_audit: if synthesis_audit.is_empty() {
                None
            } else {
                Some(synthesis_audit)
            },
            corpus_critic: if corpus_critic.is_empty() {
                None
            } else {
                Some(corpus_critic)
            },
            gap_fetch: if gap_fetch.is_empty() {
                None
            } else {
                Some(gap_fetch)
            },
            surgical_patch: if patch_result.is_empty() {
                None
            } else {
                Some(patch_result)
            },
            cite_check: if cite_check.is_empty() {
                None
            } else {
                Some(cite_check)
            },
            polish: if polish_result.is_empty() {
                None
            } else {
                Some(polish_result)
            },
            concepts: concepts_section,
            readability_audit: if readability_audit.is_empty() {
                None
            } else {
                Some(readability_audit)
            },
            template_body,
            brief: state.effective_brief.clone(),
            decomposed_queries: state.web_queries.clone(),
            output_format: config.output.output_format,
            comparison_table: None,
            evaluation_scorecard: None,
            provider_stats: None,
            time_span: state.age_window.map(|window| window.describe()),
            // Set by the caller, once the findings are final.
            support: SupportInputs::default(),
            refused_pages: Vec::new(),
            web_notes: Vec::new(),
        }
    }

    /// Run the deterministic self-evaluation scorecard (FR-008 / T-015) when
    /// `evaluate` is set, emitting `SynthesisEvent::Evaluation` and returning
    /// the rendered section for `RESEARCH.md`.
    ///
    /// Shared by both assembly paths: the tiered pipeline ([`Self::build_document`]
    /// callers) and [`Self::assemble_and_write`], so `--evaluate` behaves the
    /// same whichever mode assembled the report.
    ///
    /// # Arguments
    /// * `evaluate` - whether the scorecard is requested (`--evaluate`).
    /// * `observer` - receives the `Evaluation` synthesis event.
    /// * `topic` / `brief` - the research question the report answers.
    /// * `summary` / `findings` - the assembled report body and finding list.
    /// * `sources` - the cited sources.
    /// * `output_format` - the report format being produced.
    ///
    /// # Returns
    /// The rendered scorecard section, or `None` when evaluation is off.
    pub(super) fn evaluate_document(
        evaluate: bool,
        observer: &Arc<dyn SessionObserver>,
        topic: &str,
        brief: Option<&str>,
        summary: &str,
        findings: &[String],
        sources: &[Source],
        output_format: &OutputFormat,
    ) -> Option<String> {
        if !evaluate {
            return None;
        }
        let scorecard = crate::evaluation::evaluate_report(
            topic,
            brief,
            summary,
            findings,
            sources,
            output_format,
        );
        observer.on_event(SessionEvent::Synthesis(SynthesisEvent::Evaluation {
            scorecard: scorecard.clone(),
        }));
        Some(crate::evaluation::render_scorecard(&scorecard))
    }

    /// Choose the frontmatter title for the assembled document.
    ///
    /// # Arguments
    /// * `observer` - forwarded to the title-derivation engine call.
    /// * `state` - supplies the topic; its item title is taken as the fallback.
    /// * `synth_outcome` - only an `Llm` outcome derives a new title.
    /// * `doc` - supplies the final summary.
    ///
    /// # Returns
    /// The derived title, or the topic-derived item title.
    pub(super) async fn choose_final_title(
        &self,
        observer: &Arc<dyn SessionObserver>,
        state: &mut RunState,
        synth_outcome: SynthesizeOutcome,
        doc: &ResearchDocument,
    ) -> String {
        use crate::item::truncate_title;
        // The frontmatter `title` should be a reduced-length version of the
        // final summary (max 80 chars) so the displayed headline reflects the
        // synthesis rather than the original prompt.  When the synthesis fell
        // back to the mechanical path (malformed model output, engine error, or
        // no LLM engine), the summary is a diagnostic placeholder - not a
        // meaningful headline - so we keep the topic-derived title instead.
        if synth_outcome == SynthesizeOutcome::Llm && !doc.summary.trim().is_empty() {
            self.derive_report_title(
                &state.topic,
                &doc.summary,
                truncate_title(&doc.summary),
                observer,
            )
            .await
        } else {
            std::mem::take(&mut state.item_title)
        }
    }
}

impl ResearchSession {
    /// Read captured source bodies from disk and run the analysis engine,
    /// returning the [`AnalysisResult`] paired with an [`AnalysisOutcome`]
    /// so the caller can surface `SynthesizeOutcome::FallbackEmpty` when
    /// the LLM produced malformed output (FR-005 / T-005).
    ///
    /// `engine` is the final-report engine from [`Self::final_report_engine`]
    /// (FR-013).
    pub(crate) async fn synthesize(
        &self,
        name: &ResearchName,
        topic: &str,
        sources: &[Source],
        brief: Option<&str>,
        engine: &Arc<dyn AnalysisEngine>,
    ) -> anyhow::Result<(AnalysisResult, AnalysisOutcome)> {
        let research_root = self.manager.root().to_path_buf();
        let name = name.clone();
        let sources = sources.to_vec();
        let bodies = tokio::task::spawn_blocking(move || {
            build_source_bodies(&sources, |src| -> Option<String> {
                read_source_body(&research_root, &name, src)
            })
        })
        .await
        .map_err(|e| anyhow::anyhow!("synthesis body loading failed: {e}"))?;
        let analysis = engine.with_brief(brief.map(String::from));
        analysis.analyze_with_outcome(topic, &bodies).await
    }

    /// Choose the `RESEARCH.md` headline for a finished report.
    ///
    /// The title is what `/research list`, the markdown header, and the
    /// frontmatter show, so it has to read as a label for the report rather
    /// than as a clipped sentence. When an LLM engine is wired and the
    /// summary was model-produced, the engine names the report from its
    /// executive summary (seeded with the research topic); the result is
    /// reduced to a single capped line.
    ///
    /// `fallback` is the title to keep when no engine is wired, the summary
    /// did not come from the model, or the call fails or returns something
    /// unusable - callers pass the topic-derived title for a mechanical
    /// summary and [`crate::item::truncate_title`] of the summary otherwise.
    pub(crate) async fn derive_report_title(
        &self,
        topic: &str,
        summary: &str,
        fallback: String,
        observer: &Arc<dyn SessionObserver>,
    ) -> String {
        let engine = self.concepts_engine.as_ref().or(self.summarizer.as_ref());
        let Some(engine) = engine else {
            return fallback;
        };
        if summary.trim().is_empty() {
            return fallback;
        }
        observer.on_event(SessionEvent::RunStep {
            step: "title".to_string(),
            status: "started".to_string(),
            detail: None,
        });
        match engine.summarize_title(summary, topic).await {
            Ok(Some(title)) => {
                observer.on_event(SessionEvent::RunStep {
                    step: "title".to_string(),
                    status: "completed".to_string(),
                    detail: Some(title.clone()),
                });
                title
            }
            Ok(None) => {
                observer.on_event(SessionEvent::RunStep {
                    step: "title".to_string(),
                    status: "skipped".to_string(),
                    detail: Some("model returned no usable title".to_string()),
                });
                fallback
            }
            Err(e) => {
                tracing::warn!(
                    error = %e,
                    "research: title extraction failed; keeping the derived title"
                );
                observer.on_event(SessionEvent::RunStep {
                    step: "title".to_string(),
                    status: "failed".to_string(),
                    detail: Some(e.to_string()),
                });
                fallback
            }
        }
    }

    /// Extract the cross-source concept list for the `## Concepts` section
    /// (spec researchcluster).
    ///
    /// When no concepts engine is wired the step is skipped silently and
    /// `None` is returned. When wired, the gathered source bodies are
    /// assembled into a context-bounded payload (each block headed with the
    /// 1-based References Index position), the fixed concept-extraction
    /// prompt is dispatched through [`LlmAnalysisEngine::complete_raw`], and
    /// the response is normalized by
    /// [`crate::cluster::concepts_section_for_research`]. Any failure is
    /// logged and reported via a `RunStep` event, but never aborts the run -
    /// the document simply renders without the section.
    pub async fn extract_concepts_section(
        &self,
        name: &ResearchName,
        sources: &[Source],
        observer: &Arc<dyn SessionObserver>,
        max_concepts: usize,
    ) -> Option<String> {
        let Some(engine) = &self.concepts_engine else {
            return None;
        };
        observer.on_event(SessionEvent::RunStep {
            step: "concepts".to_string(),
            status: "started".to_string(),
            detail: None,
        });
        let result = self
            .extract_concepts_inner(name, sources, engine, max_concepts)
            .await;
        match result {
            Ok(Some(section)) => {
                observer.on_event(SessionEvent::RunStep {
                    step: "concepts".to_string(),
                    status: "completed".to_string(),
                    detail: Some(format!(
                        "{} concept section(s) extracted",
                        section.matches("\n### ").count()
                            + usize::from(section.starts_with("### "))
                    )),
                });
                Some(section)
            }
            Ok(None) => {
                observer.on_event(SessionEvent::RunStep {
                    step: "concepts".to_string(),
                    status: "skipped".to_string(),
                    detail: Some("model returned no concept sections".to_string()),
                });
                None
            }
            Err(e) => {
                tracing::warn!(
                    error = %e,
                    "research: concept extraction failed; omitting section"
                );
                observer.on_event(SessionEvent::RunStep {
                    step: "concepts".to_string(),
                    status: "failed".to_string(),
                    detail: Some(e.to_string()),
                });
                None
            }
        }
    }

    /// Build the concept-extraction payload from `sources`, call the LLM, and
    /// normalize the response. Shared by [`Self::extract_concepts_section`] and
    /// the supervisor finalization path.
    ///
    /// `max_concepts` is the effective concept limit (0 = unbounded) and is
    /// injected into the prompt so the model is asked for at most that many
    /// concepts (FR-001, FR-015).
    pub(crate) async fn extract_concepts_inner(
        &self,
        name: &ResearchName,
        sources: &[Source],
        engine: &LlmAnalysisEngine,
        max_concepts: usize,
    ) -> anyhow::Result<Option<String>> {
        let research_root = self.manager.root().to_path_buf();
        let name = name.clone();
        let sources = sources.to_vec();
        let web_index_map = build_web_index_map(&sources);
        // Keep a copy for the post-extraction concept ordering (the `sources`
        // binding is consumed by the blocking body loader below).
        let rank_sources = sources.clone();
        let bodies = tokio::task::spawn_blocking(move || {
            build_source_bodies(&sources, |src| -> Option<String> {
                read_source_body(&research_root, &name, src)
            })
        })
        .await
        .map_err(|e| anyhow::anyhow!("concepts body loading failed: {e}"))?;

        let max_bytes = crate::cluster::estimate_max_payload_bytes(
            crate::cluster::DEFAULT_CONTEXT_WINDOW_TOKENS,
        );
        let payload = crate::cluster::build_concepts_payload_from_bodies(&bodies, max_bytes);
        let prompt =
            crate::cluster::build_concept_extraction_prompt_for_limit(&payload, max_concepts);
        let raw = engine
            .complete_raw(
                &prompt,
                Some(
                    "You are a careful research analyst. Use only the evidence in the provided source documents; do not invent facts.",
                ),
                8192,
            )
            .await?; // Map supporting-file numbers (web-NN.md) to the combined 1-based
        // References Index position so filename-style citations in the model
        // output resolve against `RESEARCH.md`.
        Ok(crate::cluster::concepts_section_for_research(
            &raw,
            &web_index_map,
            &rank_sources,
            max_concepts,
        ))
    }
}

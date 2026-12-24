//! Supervisor and competitive multi-agent runs, with their checkpoints.

use super::{
    AssembleInput, ResearchSession, RunOutcome, SessionConfig, SessionEvent, SessionObserver,
    SessionPhase, SynthesisEvent, SynthesizeOutcome, map_analysis_outcome, open_project_vault,
    project_root_for, researcher_web_settings, resumed_window, truncation_detail,
    web_phase_deadline,
};
use crate::analysis::AnalysisResult;
use crate::item::ResearchItem;
use crate::manager::{ResearchError, Result};
use crate::recipe::run::Card;
use crate::research_name::ResearchName;
use crate::run_config::ResearchMode;
use crate::run_manifest::RunStep;
use crate::source::Source;
use crate::tier_router::{TierRouter, TierRouterObserver};
use std::sync::Arc;
use std::sync::atomic::{AtomicUsize, Ordering};

impl ResearchSession {
    /// Run the supervisor/researcher graph for `--mode supervisor|competitive`.
    ///
    /// `item` has already been created and marked `InProgress` by the caller.
    /// `seed_sources` and `seed_queries` come from `--from-url` / `--from-file`
    /// pre-steps. The graph runs: Plan -> Delegate -> Collect -> Synthesize ->
    /// Finalize, with researcher nodes executed in parallel up to
    /// `config.supervisor_config().max_concurrent_research_units`.
    pub async fn run_supervisor(
        &self,
        name_str: &str,
        title: &str,
        topic: &str,
        item: &ResearchItem,
        config: &SessionConfig,
        brief: Option<&str>,
        template_body: Option<String>,
        seed_sources: Vec<Source>,
        seed_queries: Vec<String>,
        age_window: Option<crate::source_age::AgeWindow>,
        observer: Arc<dyn SessionObserver>,
        router: &mut TierRouter,
        router_observer: &dyn TierRouterObserver,
    ) -> Result<RunOutcome> {
        let name = ResearchName::try_new(name_str).map_err(ResearchError::InvalidName)?;

        // A resumed run skips planning and research (R-21): the checkpoint
        // holds the researchers' merged sources and summaries.
        let (state, competitive_extraction, mut merged_sources, age_window, outside_window) =
            match self
                .resume_supervisor_from_checkpoint(config, &observer, &name, topic)
                .await
            {
                Some(resumed) => {
                    // The resumed run skips planning and research, so the router's
                    // skipped steps are marked here; otherwise `next_step()` stays
                    // on SupervisorPlan and synthesis/finalize never run.
                    for step in [RunStep::SupervisorPlan, RunStep::SupervisorDelegate] {
                        router.skip_step(
                            step,
                            Some("resumed from checkpoint".to_string()),
                            router_observer,
                        );
                    }
                    resumed
                }
                None => {
                    let (state, extraction, outside_window) = self
                        .collect_supervisor_research(
                            topic,
                            config,
                            age_window,
                            brief,
                            &observer,
                            router,
                            router_observer,
                        )
                        .await?;
                    let merged = state.merged_sources();
                    self.write_supervisor_checkpoint(
                        &name,
                        topic,
                        &state,
                        &merged,
                        age_window,
                        outside_window,
                    )
                    .await;
                    (state, extraction, merged, age_window, outside_window)
                }
            };

        // Build the deterministic comparison table from the per-entity
        // researcher summaries so the artifact always ships with explicit
        // criteria and a cross-entity table (FR-016 / T-011).
        let comparison_table = competitive_extraction.map(|extraction| {
            let profiles: Vec<crate::comparison::CompetitiveProfile> = extraction
                .entities
                .iter()
                .map(|entity| {
                    // Match the assignment generated FOR this entity (its
                    // sub-topic starts with "Research {entity}") rather than
                    // any sub-topic that merely mentions it - competitive
                    // sub-topics embed the full topic, which names every
                    // entity, so a `contains` match would attribute the first
                    // entity's summary to all rows.
                    let summary = state
                        .assignments
                        .iter()
                        .find(|a| {
                            crate::supervisor::sub_topic_matches_entity(&a.sub_topic, &entity.name)
                        })
                        .map(|a| a.summary.clone())
                        .unwrap_or_default();
                    crate::comparison::CompetitiveProfile::new(entity, summary)
                })
                .collect();
            crate::comparison::build_comparison_table_body(
                &extraction.entities,
                &extraction.criteria,
                &profiles,
            )
        });

        // -- Synthesize ---------------------------------------------------
        router.run_step_if(RunStep::SupervisorSynthesize, router_observer, || {});
        observer.on_event(SessionEvent::Phase {
            phase: SessionPhase::SupervisorSynthesize,
        });
        // A stop requested at this boundary must take effect here: `run`
        // only sees it when the pipeline yields, and the rest of the run can
        // complete without yielding (seen on Windows CI), which finished the
        // report of a cancelled run.
        if self
            .cancel
            .as_ref()
            .is_some_and(crate::cancel::RunCancel::is_cancelled)
        {
            return Err(ResearchError::Cancelled);
        }
        for seed in seed_sources {
            if !merged_sources
                .iter()
                .any(|s| crate::supervisor::same_source(s, &seed))
            {
                merged_sources.push(seed);
            }
        }
        // Apply `--max-synthesis-sources` to the supervisor/competitive path
        // too, before synthesis and assembly (the tiered path applies it in
        // `run_analysis`).
        let merged_sources = Self::select_synthesis_sources(config, merged_sources);
        let (final_engine, model_label) =
            self.final_report_engine(config.models.final_report_model.as_deref());
        // A synthesis failure falls back to the mechanical digest, as in the
        // tiered path, so the researchers' gathered sources still ship.
        // Concept extraction reads only the merged sources, so it runs
        // alongside synthesis rather than after it (R-15).
        let has_llm_engine = !final_engine.is_noop_marker();
        let card = Card::new(observer.clone());
        if has_llm_engine {
            card.waits_for("writing the report");
        }
        let (synthesized, concepts_section) = tokio::join!(
            self.synthesize(&name, topic, &merged_sources, brief, &final_engine),
            self.extract_concepts_section(
                &name,
                &merged_sources,
                &observer,
                config.analysis.max_concepts,
            ),
        );
        if has_llm_engine {
            card.waits_for("");
        }
        let (analysis, synth_outcome, synth_detail) = match synthesized {
            // When no LLM engine is wired in (NoopAnalysisEngine), the default
            // analyze_with_outcome reports `Llm`; override to `NoLlm` so the
            // event and the mechanical-fallback gating agree with the tiered
            // path (`synthesize_with_outcome`).
            Ok((analysis, engine_outcome)) => (
                analysis,
                if has_llm_engine {
                    map_analysis_outcome(engine_outcome)
                } else {
                    SynthesizeOutcome::NoLlm
                },
                truncation_detail(engine_outcome),
            ),
            Err(e) => {
                tracing::error!(
                    error = %e,
                    "research: supervisor synthesis failed; falling back to mechanical summary"
                );
                let detail = e.to_string();
                let mut analysis = AnalysisResult::default();
                Self::fill_fallback_analysis(
                    &mut analysis,
                    &merged_sources,
                    topic,
                    SynthesizeOutcome::FallbackError,
                    Some(&detail),
                );
                (analysis, SynthesizeOutcome::FallbackError, Some(detail))
            }
        };

        observer.on_event(SessionEvent::Synthesis(SynthesisEvent::SynthesizeResult {
            outcome: synth_outcome,
            detail: synth_detail,
        }));

        // -- Finalize -----------------------------------------------------
        router.run_step_if(RunStep::SupervisorFinalize, router_observer, || {});
        observer.on_event(SessionEvent::Phase {
            phase: SessionPhase::SupervisorFinalize,
        });
        let outcome = self
            .assemble_and_write(AssembleInput {
                name_str,
                name: &name,
                title,
                topic,
                item,
                sources: merged_sources,
                analysis,
                synth_outcome,
                brief,
                queries: seed_queries,
                time_span: age_window,
                output_format: config.output.output_format,
                comparison_table,
                evaluate: config.evaluate,
                invocation: config.invocation.clone(),
                url_cloak: config.output.url_cloak,
                concepts_section,
                template_body,
                open_access_recovery: config.resilience.open_access_recovery,
                max_findings: config.analysis.max_findings,
                observer: observer.clone(),
                model_label,
            })
            .await?;
        crate::checkpoint::remove_checkpoint(self.manager.root(), &name).await;

        router.complete_run(router_observer);

        Ok(RunOutcome {
            outside_window,
            ..outcome
        })
    }

    /// Plan, delegate and collect a supervisor or competitive run: the part a
    /// resume skips. Returns the researchers' state and, for a competitive
    /// run, its extracted entities and criteria, and how many pages `--age`
    /// left out.
    async fn collect_supervisor_research(
        &self,
        topic: &str,
        config: &SessionConfig,
        age_window: Option<crate::source_age::AgeWindow>,
        brief: Option<&str>,
        observer: &Arc<dyn SessionObserver>,
        router: &mut TierRouter,
        router_observer: &dyn TierRouterObserver,
    ) -> Result<(
        crate::supervisor::SupervisorState,
        Option<crate::entities::EntityExtractionResult>,
        usize,
    )> {
        use crate::supervisor::{IterativeResearcherNode, SupervisorNode};

        let supervisor_cfg = config.supervisor_config();
        // -- Plan ----------------------------------------------------------
        router.run_step_if(RunStep::SupervisorPlan, router_observer, || {});
        observer.on_event(SessionEvent::Phase {
            phase: SessionPhase::SupervisorPlan,
        });

        let (sub_topics, competitive_extraction) =
            if config.engine.mode == crate::run_config::ResearchMode::Competitive {
                let extraction = crate::entities::extract_entities_for_competitive_analysis(topic);
                let entity_names: Vec<String> =
                    extraction.entities.iter().map(|e| e.name.clone()).collect();
                observer.on_event(SessionEvent::CompetitiveEntities {
                    entities: entity_names.clone(),
                    criteria: extraction.criteria.clone(),
                    inferred: extraction.inferred,
                });
                let competitive_topics = crate::supervisor::build_competitive_sub_topics(
                    &extraction.entities,
                    &extraction.criteria,
                );
                // Cap the researcher count at the configured concurrency:
                // competitive topics are one-per-entity and previously ran
                // uncapped, so entity-heavy topics scaled search quota
                // linearly with the entity list.
                let topics = if competitive_topics.is_empty() {
                    // Fall back to generic supervisor planning if no entities were
                    // identified so the run still produces something useful.
                    let supervisor = SupervisorNode::new(self.planner_or_default())
                        .with_max_sub_topics(supervisor_cfg.max_concurrent_research_units);
                    supervisor.plan(topic).await.map_err(|e| {
                        ResearchError::EngineRunFailed(format!("supervisor planning failed: {e}"))
                    })?
                } else {
                    competitive_topics
                        .into_iter()
                        .take(supervisor_cfg.max_concurrent_research_units)
                        .collect::<Vec<_>>()
                };
                (topics, Some(extraction))
            } else {
                let supervisor = SupervisorNode::new(self.planner_or_default())
                    .with_max_sub_topics(supervisor_cfg.max_concurrent_research_units);
                let topics = supervisor.plan(topic).await.map_err(|e| {
                    ResearchError::EngineRunFailed(format!("supervisor planning failed: {e}"))
                })?;
                (topics, None)
            };
        observer.on_event(SessionEvent::SupervisorPlanUpdated {
            sub_topics: sub_topics.clone(),
        });

        let mut state = crate::supervisor::SupervisorState::new(topic);
        for sub_topic in sub_topics {
            state.add_sub_topic(sub_topic);
        }

        // -- Delegate / Collect -----------------------------------------
        router.run_step_if(RunStep::SupervisorDelegate, router_observer, || {});
        observer.on_event(SessionEvent::Phase {
            phase: SessionPhase::SupervisorDelegate,
        });

        // Open a source vault for this supervisor run so every captured web
        // source is persisted with its original URL and timestamp (FR-003).
        let vault = open_project_vault(project_root_for(self.manager.root())).await;

        // Run-scoped search controls shared by every researcher in this run:
        //
        // - Budget (`--max-search-calls`): one counter shared via `Arc`, so
        //   N parallel researchers draw from a single per-run pool.
        // - Query cache: competitive/supervisor researchers decompose their
        //   (entity-scoped) sub-topics into near-identical dimension queries;
        //   the shared cache turns duplicate queries into free lookups
        //   instead of repeated paid search calls.
        let search_budget = config
            .web
            .max_search_calls
            .map(|limit| Arc::new(crate::search_budget::SearchBudget::new(Some(limit))));
        let query_cache = Arc::new(crate::search_budget::SharedQueryCache::new());
        // Per-provider search-request counter: reuse the session's counter (the
        // Arc `assemble_and_write` reads through `self.provider_stats()`) so
        // every researcher's searches roll up into the run's reported view.
        let provider_stats = self
            .provider_stats()
            .unwrap_or_else(|| Arc::new(crate::provider_stats::ProviderCallStats::new()));
        let researcher_web = self.web.clone().map(|w| {
            let w = researcher_web_settings(w, config, age_window);
            let w = match &search_budget {
                Some(budget) => w.with_search_budget(budget.clone()),
                None => w,
            };
            // Competitive (comparison) runs cap search/fetch volume so one
            // comparison does not issue engine-max searches per entity:
            // per-query allowance + fetch budget both come from
            // `effective_web_budget()`. Tiered/supervisor runs stay uncapped -
            // the per-fetch timeout bounds each page instead.
            let w = if config.engine.mode == ResearchMode::Competitive {
                w.with_volume_cap(Some(config.effective_web_budget()))
            } else {
                w
            };
            w.with_query_cache(query_cache)
                .with_provider_stats(provider_stats.clone())
        });

        // FR-013: the researcher loop runs on `research_model`; compression
        // runs on `compression_model`, else on the researcher's engine.
        let research_engine =
            self.phase_engine(config.models.research_model.as_deref(), &self.analysis);
        let compression_engine =
            self.phase_engine(config.models.compression_model.as_deref(), &research_engine);
        let outside_window = Arc::new(AtomicUsize::new(0));
        let node = IterativeResearcherNode::new(researcher_web, research_engine)
            .with_compression_engine(compression_engine)
            .with_planner(self.planner_or_default())
            .with_critic(self.critic_or_default())
            .with_engine_config(config.engine_config())
            .with_brief(brief.map(|b| b.to_string()))
            .with_research_model(config.models.research_model.clone())
            // Only the competitive comparison table reads the researcher
            // summaries; elsewhere the final synthesis re-reads the sources.
            .with_llm_compression(config.engine.mode == ResearchMode::Competitive)
            .with_vault(vault)
            .with_outside_window_counter(Arc::clone(&outside_window))
            // The researchers are the run's web phase: one deadline, fixed as
            // they start, bounds all of them (`--web-time`).
            .with_web_deadline(web_phase_deadline(config));
        let node: Arc<dyn crate::supervisor::ResearcherNode> = Arc::new(node);

        let concurrency = supervisor_cfg.max_concurrent_research_units.max(1);
        let tasks: Vec<_> = state
            .pending()
            .into_iter()
            .cloned()
            .map(|assignment| {
                let node = node.clone();
                let observer = observer.clone();
                async move {
                    observer.on_event(SessionEvent::ResearcherSpawned {
                        id: assignment.id.clone(),
                        sub_topic: assignment.sub_topic.clone(),
                    });
                    match node
                        .research(&assignment.id, &assignment.sub_topic, observer.clone())
                        .await
                    {
                        Ok((sources, summary)) => {
                            observer.on_event(SessionEvent::ResearcherCompleted {
                                id: assignment.id.clone(),
                                summary: summary.clone(),
                            });
                            (assignment.id, Ok((sources, summary)))
                        }
                        Err(e) => (assignment.id, Err(e)),
                    }
                }
            })
            .collect();

        use futures::StreamExt;
        let mut stream = futures::stream::iter(tasks).buffer_unordered(concurrency);
        while let Some((id, result)) = stream.next().await {
            match result {
                Ok((sources, summary)) => {
                    state.set_completed(&id, sources, summary);
                }
                Err(e) => {
                    state.set_failed(&id, e.to_string());
                }
            }
        }

        observer.on_event(SessionEvent::SupervisorMerged {
            findings_count: state.completed().len(),
        });

        Ok((
            state,
            competitive_extraction,
            outside_window.load(Ordering::Relaxed),
        ))
    }

    /// Restore a supervisor run's collected research from a fresh checkpoint
    /// of the same topic and kind, when the run is a resume (R-21).
    async fn resume_supervisor_from_checkpoint(
        &self,
        config: &SessionConfig,
        observer: &Arc<dyn SessionObserver>,
        name: &ResearchName,
        topic: &str,
    ) -> Option<(
        crate::supervisor::SupervisorState,
        Option<crate::entities::EntityExtractionResult>,
        Vec<Source>,
        Option<crate::source_age::AgeWindow>,
        usize,
    )> {
        if !config.resume {
            return None;
        }
        let checkpoint = crate::checkpoint::read_checkpoint(self.manager.root(), name).await?;
        if !checkpoint.resumes(topic, chrono::Utc::now()) {
            return None;
        }
        let summaries = checkpoint.supervisor?;
        observer.on_event(SessionEvent::RunStep {
            step: "gather".to_string(),
            status: "resumed".to_string(),
            detail: Some(format!(
                "{} source(s) from {} researcher(s) in the checkpoint of {}",
                checkpoint.sources.len(),
                summaries.len(),
                checkpoint.created_at.format("%Y-%m-%d %H:%M UTC")
            )),
        });
        let mut state = crate::supervisor::SupervisorState::new(topic);
        for researcher in summaries {
            state.add_sub_topic(researcher.sub_topic);
            let id = format!("researcher-{}", state.assignments.len());
            state.set_completed(&id, Vec::new(), researcher.summary);
        }
        self.resume_web_notes(checkpoint.web_notes);
        self.resume_refused_pages(checkpoint.refused_pages, observer);
        // Entity extraction is a deterministic read of the topic, so a
        // competitive resume recomputes it rather than storing it.
        let extraction = (config.engine.mode == ResearchMode::Competitive)
            .then(|| crate::entities::extract_entities_for_competitive_analysis(topic));
        Some((
            state,
            extraction,
            checkpoint.sources,
            resumed_window(config, checkpoint.window_now),
            checkpoint.outside_window,
        ))
    }

    /// Record a supervisor run's collected research so a stopped run can
    /// resume after it (R-21). A failed write is logged: it only costs a
    /// later re-research.
    async fn write_supervisor_checkpoint(
        &self,
        name: &ResearchName,
        topic: &str,
        state: &crate::supervisor::SupervisorState,
        merged: &[Source],
        age_window: Option<crate::source_age::AgeWindow>,
        outside_window: usize,
    ) {
        let summaries = state
            .completed()
            .into_iter()
            .map(|a| crate::checkpoint::ResearcherSummary {
                sub_topic: a.sub_topic.clone(),
                summary: a.summary.clone(),
            })
            .collect();
        let checkpoint = crate::checkpoint::GatherCheckpoint {
            supervisor: Some(summaries),
            window_now: age_window.map(|window| window.now),
            refused_pages: self.refused_pages(),
            web_notes: self.web_notes(),
            outside_window,
            ..crate::checkpoint::GatherCheckpoint::new(topic, merged.to_vec())
        };
        if let Err(e) =
            crate::checkpoint::write_checkpoint(self.manager.root(), name, &checkpoint).await
        {
            tracing::warn!(name = %name, error = %e, "research: checkpoint not written");
        }
    }
}

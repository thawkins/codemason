//! Inline tests for `engine.rs` - compiled inside the module tree
//! via the `#[path]` delegation left in the source file
//! (ANTIPAT M2 inline-test migration; no behaviour change).

use super::*;
use crate::analysis::NoopAnalysisEngine;
use crate::planner::HeuristicPlanner;
use crate::session::{NoopObserver, SessionEvent};
use crate::web_gatherer::{WebFetchTool, WebFetchedPage, WebGatherer, WebSearchHit, WebSearchTool};
use std::collections::VecDeque;
use std::sync::Mutex;

#[derive(Debug, Default)]
struct FakeSearch {
    hits: Mutex<VecDeque<Vec<WebSearchHit>>>,
}

#[async_trait]
impl WebSearchTool for FakeSearch {
    async fn search(&self, query: &str, _max_results: usize) -> anyhow::Result<Vec<WebSearchHit>> {
        let mut hits = self.hits.lock().unwrap();
        let mut out = hits.pop_front().unwrap_or_default();
        // Keep synthetic hits from being discarded by the low-relevance
        // guard when tests leave the snippet blank.
        for hit in &mut out {
            if hit.snippet.is_empty() {
                hit.snippet = query.to_string();
            }
        }
        Ok(out)
    }
}

#[derive(Debug, Default)]
struct FakeFetch;

#[async_trait]
impl WebFetchTool for FakeFetch {
    async fn fetch(&self, url: &str) -> anyhow::Result<WebFetchedPage> {
        Ok(WebFetchedPage {
            published_at: None,
            url: url.to_string(),
            title: "fake".to_string(),
            body: Arc::from("body text ".repeat(30)),
            content_type: None,
            page_type: None,
            language: None,
            author: None,
        })
    }

    async fn fetch_with_limit(
        &self,
        url: &str,
        max_bytes: usize,
    ) -> anyhow::Result<WebFetchedPage> {
        let mut page = self.fetch(url).await?;
        if page.body.len() > max_bytes {
            let truncated = crate::truncate_body_to_bytes(page.body.as_ref(), max_bytes);
            page.body = std::sync::Arc::from(truncated);
        }
        Ok(page)
    }
}

fn engine_with_fake(hits: Vec<Vec<WebSearchHit>>) -> IterativeEngine {
    let search = Arc::new(FakeSearch {
        hits: Mutex::new(hits.into_iter().collect()),
    });
    let fetch: Arc<dyn WebFetchTool> = Arc::new(FakeFetch);
    let web = WebGatherer::new(search, fetch);
    IterativeEngine::new(
        Arc::new(HeuristicPlanner::new()),
        Some(web),
        Arc::new(NoopAnalysisEngine),
        Arc::new(SimpleCritic),
        EngineConfig {
            max_iterations: 2,
            max_sources_per_question: 2,
            max_concurrency: 2,
            force_deeper: false,
        },
    )
}

#[tokio::test]
async fn engine_plans_and_answers_pending_questions() {
    let engine = engine_with_fake(vec![]);
    let state = engine
        .run("Rust macros", Arc::new(NoopObserver))
        .await
        .unwrap();
    assert_ne!(
        state.plan.sub_questions,
        [] as [crate::state::SubQuestion; 0]
    );
    assert!(
        state
            .plan
            .sub_questions
            .iter()
            .all(|sq| sq.status == SubQuestionStatus::Answered)
    );
}

#[tokio::test]
async fn engine_captures_sources_and_emits_events() {
    let hits = vec![vec![WebSearchHit {
        url: "https://rust-lang.org".to_string(),
        title: "Rust".to_string(),
        snippet: String::new(),
        matched_query: String::new(),
        search_tool: String::new(),
        search_engine: String::new(),
        author: None,
    }]];
    let engine = engine_with_fake(hits);
    let state = engine.run("Rust", Arc::new(NoopObserver)).await.unwrap();
    assert_ne!(state.sources, [] as [crate::source::Source; 0]);
}

#[derive(Default)]
struct CollectObserver {
    events: Mutex<Vec<SessionEvent>>,
}

impl SessionObserver for CollectObserver {
    fn on_event(&self, event: SessionEvent) {
        self.events.lock().unwrap().push(event);
    }
}

#[tokio::test]
async fn engine_emits_plan_updated_and_iteration_events() {
    let engine = engine_with_fake(vec![]);
    let observer = Arc::new(CollectObserver::default());
    engine.run("async Rust", observer.clone()).await.unwrap();
    let events = observer.events.lock().unwrap().clone();
    assert!(
        events
            .iter()
            .any(|e| matches!(e, SessionEvent::PlanUpdated { .. }))
    );
    assert!(
        events
            .iter()
            .any(|e| matches!(e, SessionEvent::IterationCompleted { .. }))
    );
}

#[tokio::test]
async fn engine_adds_gap_when_no_sources() {
    let engine = engine_with_fake(vec![]);
    let state = engine
        .run("obscure topic", Arc::new(NoopObserver))
        .await
        .unwrap();
    assert_ne!(state.gaps, [] as [crate::state::EvidenceGap; 0]);
    assert!(
        state
            .gaps
            .iter()
            .any(|g| g.description.contains("No direct source"))
    );
}

/// R-05: a critic gap must turn into a follow-up sub-question that the next
/// iteration actually researches. Before the fix the follow-up query was only
/// recorded, so iteration 2 found no pending work and the loop stopped.
#[tokio::test]
async fn engine_researches_follow_up_queries_in_next_iteration() {
    let engine = engine_with_fake(vec![]);
    let state = engine
        .run("obscure topic", Arc::new(NoopObserver))
        .await
        .unwrap();

    let follow_ups: Vec<&crate::state::SubQuestion> = state
        .plan
        .sub_questions
        .iter()
        .filter(|sq| state.follow_up_queries.contains(&sq.question))
        .collect();
    assert!(
        !follow_ups.is_empty(),
        "follow-up queries must become sub-questions"
    );
    assert!(
        follow_ups.iter().all(|sq| !sq.status.is_pending()),
        "the second iteration must research every follow-up sub-question"
    );
    assert_eq!(state.iteration_count, 2);
}

/// Review follow-up to R-05: queuing a follow-up must not mark its gap
/// resolved. A sub-question the critic still reports as unsourced keeps its
/// gap open, so the run is not reported complete on missing evidence.
#[tokio::test]
async fn engine_keeps_gap_open_while_critic_still_reports_it() {
    let engine = engine_with_fake(vec![]);
    let state = engine
        .run("obscure topic", Arc::new(NoopObserver))
        .await
        .unwrap();
    let original: Vec<&crate::state::SubQuestion> = state
        .plan
        .sub_questions
        .iter()
        .filter(|sq| !sq.id.starts_with("follow-up-"))
        .collect();
    assert!(!original.is_empty(), "the planner produced sub-questions");
    for sq in original {
        let gap_id = format!("gap-{}", sq.id);
        let gap = state
            .gaps
            .iter()
            .find(|g| g.id == gap_id)
            .expect("an unsourced sub-question has a gap");
        assert!(
            !gap.resolved,
            "{gap_id} is still reported, so it stays open"
        );
    }
    assert!(!state.is_complete());
}

/// An analysis engine that counts how often it is asked to synthesize.
#[derive(Default)]
struct CountingAnalysis {
    calls: std::sync::atomic::AtomicUsize,
}

#[async_trait::async_trait]
impl crate::analysis::AnalysisEngine for CountingAnalysis {
    async fn analyze(
        &self,
        _topic: &str,
        _sources: &[crate::analysis::SourceBody],
    ) -> anyhow::Result<AnalysisResult> {
        self.calls.fetch_add(1, std::sync::atomic::Ordering::SeqCst);
        Ok(AnalysisResult::default())
    }

    fn with_brief(&self, _brief: Option<String>) -> Arc<dyn crate::analysis::AnalysisEngine> {
        Arc::new(Self::default())
    }
}

/// A critic that reads the draft, to prove the engine still synthesizes one
/// for a critic that asks for it.
struct DraftReadingCritic;

#[async_trait::async_trait]
impl Critic for DraftReadingCritic {
    async fn evaluate(
        &self,
        state: &ResearchState,
        analysis: Option<&AnalysisResult>,
    ) -> CriticResult {
        let _ = analysis;
        SimpleCritic.evaluate(state, None).await
    }
}

fn engine_with_critic(analysis: Arc<CountingAnalysis>, critic: Arc<dyn Critic>) -> IterativeEngine {
    let search = Arc::new(FakeSearch {
        hits: Mutex::new(std::collections::VecDeque::new()),
    });
    IterativeEngine::new(
        Arc::new(HeuristicPlanner::new()),
        Some(WebGatherer::new(search, Arc::new(FakeFetch))),
        analysis,
        critic,
        EngineConfig {
            max_iterations: 2,
            max_sources_per_question: 2,
            max_concurrency: 2,
            force_deeper: false,
        },
    )
}

/// R-11: `SimpleCritic` never reads the draft, so the engine makes no
/// per-iteration synthesis call for it; a critic that reads the draft still
/// gets one per iteration.
#[tokio::test]
async fn engine_skips_draft_synthesis_for_a_critic_that_ignores_it() {
    let analysis = Arc::new(CountingAnalysis::default());
    let state = engine_with_critic(analysis.clone(), Arc::new(SimpleCritic))
        .run("Rust macros", Arc::new(NoopObserver))
        .await
        .unwrap();
    assert!(state.iteration_count >= 1);
    assert_eq!(
        analysis.calls.load(std::sync::atomic::Ordering::SeqCst),
        0,
        "no draft synthesis for a critic that ignores it"
    );

    let analysis = Arc::new(CountingAnalysis::default());
    let state = engine_with_critic(analysis.clone(), Arc::new(DraftReadingCritic))
        .run("Rust macros", Arc::new(NoopObserver))
        .await
        .unwrap();
    assert_eq!(
        analysis.calls.load(std::sync::atomic::Ordering::SeqCst),
        state.iteration_count as usize,
        "one draft per iteration for a critic that reads it"
    );
}

/// A search that finds nothing after a delay and records when each call
/// started.
#[derive(Debug, Default)]
struct SlowEmptySearch {
    starts: Mutex<Vec<std::time::Instant>>,
}

#[async_trait]
impl WebSearchTool for SlowEmptySearch {
    async fn search(&self, _query: &str, _max_results: usize) -> anyhow::Result<Vec<WebSearchHit>> {
        self.starts.lock().unwrap().push(std::time::Instant::now());
        tokio::time::sleep(std::time::Duration::from_millis(400)).await;
        Ok(Vec::new())
    }
}

/// The web deadline is one instant for the whole iterative pass: it is not
/// renewed per iteration, so once the first iteration runs it out no later
/// iteration starts a search.
#[tokio::test]
async fn engine_does_not_renew_the_web_deadline_per_iteration() {
    let search = Arc::new(SlowEmptySearch::default());
    let web = WebGatherer::new(search.clone(), Arc::new(FakeFetch));
    let deadline = std::time::Instant::now() + std::time::Duration::from_millis(250);
    let engine = IterativeEngine::new(
        Arc::new(HeuristicPlanner::new()),
        Some(web),
        Arc::new(NoopAnalysisEngine),
        Arc::new(SimpleCritic),
        EngineConfig {
            max_iterations: 3,
            max_sources_per_question: 2,
            max_concurrency: 2,
            force_deeper: false,
        },
    )
    .with_phase_deadline(Some(deadline));

    engine
        .run("Rust macros", Arc::new(NoopObserver))
        .await
        .unwrap();

    let starts = search.starts.lock().unwrap();
    assert!(!starts.is_empty(), "the first iteration must search");
    assert!(
        starts.iter().all(|t| *t <= deadline),
        "no search may start after the run's web deadline, starts {:?} after {:?}",
        starts
            .iter()
            .map(|t| t.saturating_duration_since(deadline))
            .collect::<Vec<_>>(),
        deadline
    );
}

/// A planner that takes 2 s.
struct SlowPlanner;

#[async_trait]
impl Planner for SlowPlanner {
    async fn plan(&self, topic: &str) -> anyhow::Result<crate::state::ResearchPlan> {
        tokio::time::sleep(std::time::Duration::from_secs(2)).await;
        HeuristicPlanner::new().plan(topic).await
    }
}

/// The web deadline bounds the planner too: a pass whose deadline passes
/// while the planner runs ends at the deadline with what it holds.
#[tokio::test]
async fn engine_planner_is_bounded_by_the_web_deadline() {
    let engine = IterativeEngine::new(
        Arc::new(SlowPlanner),
        None,
        Arc::new(NoopAnalysisEngine),
        Arc::new(SimpleCritic),
        EngineConfig {
            max_iterations: 2,
            max_sources_per_question: 2,
            max_concurrency: 2,
            force_deeper: false,
        },
    )
    .with_phase_deadline(Some(
        std::time::Instant::now() + std::time::Duration::from_millis(300),
    ));

    let started = std::time::Instant::now();
    let state = engine
        .run("Rust macros", Arc::new(NoopObserver))
        .await
        .expect("a planner cut off by the deadline is a partial pass, not an error");

    assert!(
        started.elapsed() < std::time::Duration::from_millis(1500),
        "the pass must end at the deadline, took {:?}",
        started.elapsed()
    );
    assert_eq!(state.sources.len(), 0, "no sources without a plan");
}

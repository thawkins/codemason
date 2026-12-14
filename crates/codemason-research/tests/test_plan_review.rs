//! Gap G5: plan review before a run's web search.
//!
//! The run hands its queries to the plan gate before any search, searches the
//! approved (possibly edited) queries as given, stops on Cancel, and approves
//! the proposal when the gate does not answer in time.

use std::sync::{Arc, Mutex};
use std::time::Duration;

use async_trait::async_trait;
use codemason_research::plan_review::{approved_queries, decide};
use codemason_research::web_gatherer::FixedQueries;
use codemason_research::{
    InputConfig, LocalConfig, NoopAnalysisEngine, NoopObserver, PlanDecision, PlanGate,
    PlanProposal, ResearchError, ResearchManager, ResearchSession, SessionConfig, WebConfig,
    WebFetchTool, WebFetchedPage, WebGatherer, WebSearchHit, WebSearchTool,
};

/// Records every query searched; returns no hits.
#[derive(Default)]
struct RecordingSearch {
    queries: Mutex<Vec<String>>,
}

#[async_trait]
impl WebSearchTool for RecordingSearch {
    async fn search(&self, query: &str, _max: usize) -> anyhow::Result<Vec<WebSearchHit>> {
        self.queries
            .lock()
            .expect("queries")
            .push(query.to_string());
        Ok(Vec::new())
    }
}

struct NoFetch;

#[async_trait]
impl WebFetchTool for NoFetch {
    async fn fetch(&self, url: &str) -> anyhow::Result<WebFetchedPage> {
        anyhow::bail!("no fetch for {url}")
    }

    async fn fetch_with_limit(&self, url: &str, _max: usize) -> anyhow::Result<WebFetchedPage> {
        self.fetch(url).await
    }
}

/// Answers with a fixed decision, after checking that nothing was searched
/// yet and recording the proposal.
struct ScriptedGate {
    decision: PlanDecision,
    search: Arc<RecordingSearch>,
    seen: Mutex<Option<(PlanProposal, usize)>>,
}

#[async_trait]
impl PlanGate for ScriptedGate {
    async fn review(&self, proposal: PlanProposal) -> PlanDecision {
        let searched = self.search.queries.lock().expect("queries").len();
        *self.seen.lock().expect("seen") = Some((proposal, searched));
        self.decision.clone()
    }
}

/// Never answers.
struct SilentGate;

#[async_trait]
impl PlanGate for SilentGate {
    async fn review(&self, _proposal: PlanProposal) -> PlanDecision {
        std::future::pending().await
    }
}

fn config(review_plan: bool) -> SessionConfig {
    SessionConfig {
        input: InputConfig {
            topic: "rust async runtimes".into(),
            ..InputConfig::default()
        },
        web: WebConfig {
            max_web_results: 1,
            ..WebConfig::default()
        },
        local: LocalConfig {
            disable_local: true,
            disable_specs: true,
            ..LocalConfig::default()
        },
        review_plan,
        ..SessionConfig::default()
    }
}

/// A session whose decomposer proposes two queries, gated by `decision`.
fn rig(
    root: &std::path::Path,
    decision: PlanDecision,
) -> (ResearchSession, Arc<RecordingSearch>, Arc<ScriptedGate>) {
    let search = Arc::new(RecordingSearch::default());
    let web = WebGatherer::new(search.clone(), Arc::new(NoFetch)).with_decomposer(Arc::new(
        FixedQueries::new(vec!["tokio".to_string(), "smol".to_string()]),
    ));
    let gate = Arc::new(ScriptedGate {
        decision,
        search: search.clone(),
        seen: Mutex::new(None),
    });
    let session = ResearchSession::new(
        ResearchManager::new(root.join("research")),
        Some(web),
        None,
        Arc::new(NoopAnalysisEngine),
    )
    .with_plan_gate(gate.clone());
    (session, search, gate)
}

fn searched(search: &RecordingSearch) -> Vec<String> {
    let mut queries = search.queries.lock().expect("queries").clone();
    queries.sort();
    queries
}

#[test]
fn test_plan_review_approved_queries_are_cleaned() {
    let proposed = vec!["a".to_string()];
    assert_eq!(
        approved_queries(
            &proposed,
            &[" b ".into(), String::new(), "b".into(), "c".into()]
        ),
        ["b", "c"]
    );
    assert_eq!(approved_queries(&proposed, &["  ".into()]), ["a"]);
}

#[tokio::test]
async fn test_plan_review_timeout_approves_the_proposal() {
    let proposal = PlanProposal {
        name: "n".into(),
        topic: "t".into(),
        queries: vec!["q".into()],
    };
    let got = decide(&SilentGate, proposal, Duration::from_millis(50)).await;
    assert_eq!(got, Some(vec!["q".to_string()]));
}

#[tokio::test]
async fn test_plan_review_searches_only_the_edited_queries() {
    let tmp = crate::test_temp_dir().expect("temp dir");
    let (session, search, gate) = rig(
        tmp.path(),
        PlanDecision::Approve(vec!["tokio benchmarks".into()]),
    );
    let _ = session
        .run("plan-edit", "Plan", &config(true), Arc::new(NoopObserver))
        .await;
    let (proposal, searched_before) = gate.seen.lock().expect("seen").clone().expect("reviewed");
    assert_eq!(proposal.queries, ["tokio", "smol"]);
    assert_eq!(searched_before, 0, "no search ran before the decision");
    // The approved query replaced the proposal. (A later gap-fill pass
    // searches the corpus critic's queries, which the plan does not cover.)
    let searched = searched(&search);
    assert!(
        searched.contains(&"tokio benchmarks".to_string()),
        "{searched:?}"
    );
    assert!(
        !searched.iter().any(|q| q == "tokio" || q == "smol"),
        "the proposal was not searched: {searched:?}"
    );
}

#[tokio::test]
async fn test_plan_review_cancel_stops_before_searching() {
    let tmp = crate::test_temp_dir().expect("temp dir");
    let (session, search, _gate) = rig(tmp.path(), PlanDecision::Cancel);
    let outcome = session
        .run("plan-cancel", "Plan", &config(true), Arc::new(NoopObserver))
        .await;
    assert!(
        matches!(outcome, Err(ResearchError::Cancelled)),
        "{outcome:?}"
    );
    assert_eq!(searched(&search), Vec::<String>::new());
}

#[tokio::test]
async fn test_plan_review_off_does_not_consult_the_gate() {
    let tmp = crate::test_temp_dir().expect("temp dir");
    let (session, search, gate) = rig(tmp.path(), PlanDecision::Cancel);
    let _ = session
        .run("plan-off", "Plan", &config(false), Arc::new(NoopObserver))
        .await;
    assert!(gate.seen.lock().expect("seen").is_none());
    let searched = searched(&search);
    assert!(
        searched.contains(&"tokio".to_string()) && searched.contains(&"smol".to_string()),
        "the decomposer's queries were searched: {searched:?}"
    );
}

//! Every step a tier lists runs or is skipped by the end of a run.
//!
//! A step runs only when it is the next pending step in the tier's list
//! (`TierRouter::run_step_if`), so a list whose order differs from the order
//! the session runs the steps in leaves a step pending, and with it every
//! step after it. The `full` and `dissertation` lists put the corpus critic
//! before the evidence digest it reads, so from the digest on nothing ran.

use std::collections::BTreeSet;
use std::sync::{Arc, Mutex};

use async_trait::async_trait;
use codemason_research::{
    InputConfig, LocalConfig, NoopAnalysisEngine, ResearchManager, ResearchSession, RunStep,
    SessionConfig, SessionEvent, SessionObserver, Tier, WebConfig, WebFetchTool, WebFetchedPage,
    WebGatherer, WebSearchHit, WebSearchTool,
};

struct Search;

#[async_trait]
impl WebSearchTool for Search {
    async fn search(&self, query: &str, _max: usize) -> anyhow::Result<Vec<WebSearchHit>> {
        Ok((0..3)
            .map(|i| WebSearchHit {
                url: format!("https://example.com/{}/{i}", query.len()),
                title: format!("{query} guide {i}"),
                snippet: format!("{query}: details."),
                matched_query: query.into(),
                search_tool: String::new(),
                search_engine: String::new(),
                author: None,
            })
            .collect())
    }
}

struct Fetch;

#[async_trait]
impl WebFetchTool for Fetch {
    async fn fetch(&self, url: &str) -> anyhow::Result<WebFetchedPage> {
        Ok(WebFetchedPage {
            published_at: None,
            url: url.into(),
            title: "Rust async runtime guide".into(),
            body: Arc::from("Rust async runtimes schedule tasks cooperatively. ".repeat(20)),
            content_type: None,
            page_type: None,
            language: None,
            author: None,
        })
    }

    async fn fetch_with_limit(&self, url: &str, _max: usize) -> anyhow::Result<WebFetchedPage> {
        self.fetch(url).await
    }
}

/// Records the steps the run reported finished: completed or skipped.
#[derive(Default)]
struct Finished(Mutex<BTreeSet<String>>);

impl SessionObserver for Finished {
    fn on_event(&self, event: SessionEvent) {
        if let SessionEvent::RunStep { step, status, .. } = event
            && (status == "completed" || status == "skipped")
        {
            self.0.lock().unwrap().insert(step);
        }
    }
}

async fn finished_steps(tier: Tier) -> BTreeSet<String> {
    let tmp = crate::test_temp_dir().unwrap();
    let root = tmp.path().join("research");
    tokio::fs::create_dir_all(&root).await.unwrap();
    let session = ResearchSession::new(
        ResearchManager::new(&root),
        Some(WebGatherer::new(Arc::new(Search), Arc::new(Fetch))),
        None,
        Arc::new(NoopAnalysisEngine),
    );
    let mut config = SessionConfig {
        input: InputConfig {
            topic: "Rust async runtimes".into(),
            ..InputConfig::default()
        },
        web: WebConfig {
            max_web_results: 3,
            ..WebConfig::default()
        },
        local: LocalConfig {
            disable_local: true,
            disable_specs: true,
            ..LocalConfig::default()
        },
        clarify: false,
        ..SessionConfig::default()
    };
    config.engine.tier = tier;
    let finished = Arc::new(Finished::default());
    session
        .run("steps", "Steps", &config, finished.clone())
        .await
        .expect("run");
    let steps = finished.0.lock().unwrap().clone();
    steps
}

async fn assert_every_step_finishes(tier: Tier) {
    let finished = finished_steps(tier).await;
    let listed: BTreeSet<String> = RunStep::steps_for_tier(tier)
        .into_iter()
        .map(|step| step.as_str().to_string())
        .collect();
    let left: Vec<&String> = listed.difference(&finished).collect();
    assert!(left.is_empty(), "{tier:?} left steps pending: {left:?}");
}

#[tokio::test]
async fn test_research_tier_steps_light_finishes_every_step() {
    assert_every_step_finishes(Tier::Light).await;
}

#[tokio::test]
async fn test_research_tier_steps_full_finishes_every_step() {
    assert_every_step_finishes(Tier::Full).await;
}

#[tokio::test]
async fn test_research_tier_steps_dissertation_finishes_every_step() {
    assert_every_step_finishes(Tier::Dissertation).await;
}

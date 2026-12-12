//! R-53: a run whose LLM fails after the gather keeps its gathered sources.
//!
//! R-03 (bad citation), R-06 (supervisor synthesis), R-16 (the completion
//! path) and R-21 (checkpoint and resume) are each tested on their own; this
//! drives the whole path - gather, then every LLM call failing - for the
//! tiered and supervisor modes. In both, the only LLM call after the gather
//! is the final synthesis; when it fails the run still finishes, with a
//! mechanical digest that says so, and keeps every source it gathered.

use std::sync::Arc;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::time::Duration;

use async_trait::async_trait;
use codemason_research::{
    InputConfig, LlmAnalysisEngine, LocalConfig, NoopObserver, ResearchManager, ResearchMode,
    ResearchSession, SessionConfig, WebConfig, WebFetchTool, WebFetchedPage, WebGatherer,
    WebSearchHit, WebSearchTool,
};

#[path = "mock_llm.rs"]
mod mock_llm;
use mock_llm::{MockLlm, Reply};

struct Search;

#[async_trait]
impl WebSearchTool for Search {
    async fn search(&self, query: &str, _max: usize) -> anyhow::Result<Vec<WebSearchHit>> {
        Ok((0..3)
            .map(|i| WebSearchHit {
                url: format!("https://example.com/{}/{i}", query.len()),
                title: format!("{query} guide {i}"),
                snippet: format!("{query}: async/await idioms."),
                matched_query: query.into(),
                search_tool: String::new(),
                search_engine: String::new(),
                author: None,
            })
            .collect())
    }
}

#[derive(Default)]
struct CountingFetch {
    fetches: AtomicUsize,
}

#[async_trait]
impl WebFetchTool for CountingFetch {
    async fn fetch(&self, url: &str) -> anyhow::Result<WebFetchedPage> {
        self.fetches.fetch_add(1, Ordering::SeqCst);
        Ok(WebFetchedPage {
            published_at: None,
            url: url.into(),
            title: "Rust async guide".into(),
            body: Arc::from("Use async/await for concurrent Rust. ".repeat(20)),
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

fn config(mode: ResearchMode) -> SessionConfig {
    let mut config = SessionConfig {
        input: InputConfig {
            topic: "Rust async".into(),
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
    config.engine.mode = mode;
    config
}

/// Run `mode` with a gather that succeeds and an LLM that refuses every
/// request, and check the run still publishes everything it gathered.
async fn late_failure_keeps_sources(mode: ResearchMode) {
    let tmp = crate::test_temp_dir().unwrap();
    let root = tmp.path().join("research");
    tokio::fs::create_dir_all(&root).await.unwrap();
    let fetch = Arc::new(CountingFetch::default());
    let mock = MockLlm::new().with_fallback(Reply::Fail("HTTP 400 bad request".into()));
    let session = ResearchSession::new(
        ResearchManager::new(&root),
        Some(WebGatherer::new(Arc::new(Search), fetch.clone())),
        None,
        Arc::new(
            LlmAnalysisEngine::new(mock.registry(), "mock", "m")
                .with_retry_backoff(Duration::from_millis(1)),
        ),
    );

    let outcome = session
        .run("late", "Late", &config(mode), Arc::new(NoopObserver))
        .await
        .expect("a failed synthesis does not fail the run");

    assert!(fetch.fetches.load(Ordering::SeqCst) > 0, "the run gathered");
    assert!(mock.state().calls() > 0, "the synthesis was attempted");
    let kept = outcome.sources.len();
    assert!(kept > 0, "the gathered sources reach the outcome");

    let item = root.join("late");
    let report = std::fs::read_dir(&item)
        .unwrap()
        .filter_map(Result::ok)
        .find(|e| e.file_name().to_string_lossy().starts_with("RESEARCH-"))
        .map(|e| std::fs::read_to_string(e.path()).unwrap())
        .expect("a report was written");
    assert!(
        report.contains("Synthesis engine failed"),
        "the report says the synthesis failed"
    );
    assert!(
        report.contains(&format!("sources: {kept} ")),
        "the report records every kept source"
    );
    let on_disk = std::fs::read_dir(item.join("sources"))
        .map(|d| d.filter_map(Result::ok).count())
        .unwrap_or(0);
    assert!(on_disk > 0, "the sources are on disk");
}

#[tokio::test]
async fn test_research_late_failure_tiered_run_keeps_its_sources() {
    late_failure_keeps_sources(ResearchMode::Tiered).await;
}

#[tokio::test]
async fn test_research_late_failure_supervisor_run_keeps_its_sources() {
    late_failure_keeps_sources(ResearchMode::Supervisor).await;
}

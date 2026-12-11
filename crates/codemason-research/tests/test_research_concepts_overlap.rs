//! R-15: concept extraction runs alongside synthesis.
//!
//! Both steps are LLM calls that read only the gathered sources, so they must
//! overlap instead of adding their latencies. A full `ResearchSession::run`
//! is driven with one scripted, delayed [`MockLlm`] serving both the
//! synthesis engine and the concepts engine; the mock's peak in-flight count
//! shows whether the two calls were ever outstanding at the same time.

use std::sync::Arc;
use std::time::Duration;

use async_trait::async_trait;
use codemason_research::{
    InputConfig, LlmAnalysisEngine, LocalConfig, NoopObserver, ResearchManager, ResearchSession,
    SessionConfig, WebConfig, WebFetchTool, WebFetchedPage, WebGatherer, WebSearchHit,
    WebSearchTool,
};

#[path = "mock_llm.rs"]
mod mock_llm;
use mock_llm::MockLlm;

const URL: &str = "https://example.com/async";

struct OneHitSearch;

#[async_trait]
impl WebSearchTool for OneHitSearch {
    async fn search(&self, _query: &str, _max: usize) -> anyhow::Result<Vec<WebSearchHit>> {
        Ok(vec![WebSearchHit {
            url: URL.into(),
            title: "Rust Async Guide".into(),
            snippet: "async/await idioms".into(),
            matched_query: "Rust async".into(),
            search_tool: String::new(),
            search_engine: String::new(),
            author: None,
        }])
    }
}

struct OnePageFetch;

#[async_trait]
impl WebFetchTool for OnePageFetch {
    async fn fetch(&self, url: &str) -> anyhow::Result<WebFetchedPage> {
        Ok(WebFetchedPage {
            published_at: None,
            url: url.into(),
            title: "Rust Async Guide".into(),
            body: Arc::from("Use async/await for concurrent Rust. ".repeat(10)),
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

#[tokio::test]
async fn test_research_concepts_overlap_runs_concepts_alongside_synthesis() {
    let tmp = crate::test_temp_dir().unwrap();
    let research_root = tmp.path().join("research");
    tokio::fs::create_dir_all(&research_root).await.unwrap();

    let mock = MockLlm::new().with_delay(Duration::from_millis(300));
    let engine = Arc::new(LlmAnalysisEngine::new(mock.registry(), "mock", "m"));
    let web = WebGatherer::new(Arc::new(OneHitSearch), Arc::new(OnePageFetch));
    let session = ResearchSession::new(
        ResearchManager::new(&research_root),
        Some(web),
        None,
        engine.clone(),
    )
    .with_concepts_engine(engine);

    let config = SessionConfig {
        input: InputConfig {
            topic: "Rust async".into(),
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
        clarify: false,
        ..SessionConfig::default()
    };
    session
        .run("overlap", "Overlap", &config, Arc::new(NoopObserver))
        .await
        .unwrap();

    let state = mock.state();
    assert!(
        state.calls() >= 2,
        "synthesis and concepts both call the LLM"
    );
    assert_eq!(
        state.peak_in_flight(),
        2,
        "concept extraction must be in flight while synthesis is ({} calls)",
        state.calls()
    );
}

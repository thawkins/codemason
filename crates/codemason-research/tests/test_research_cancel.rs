//! R-20: a cancelled research run stops promptly and leaves its item clean.

use std::sync::Arc;
use std::time::Duration;

use async_trait::async_trait;
use codemason_research::{
    InputConfig, LocalConfig, NoopAnalysisEngine, NoopObserver, ResearchError, ResearchManager,
    ResearchSession, ResearchStatus, RunCancel, SessionConfig, WebConfig, WebFetchTool,
    WebFetchedPage, WebGatherer, WebSearchHit, WebSearchTool,
};
use tokio::sync::Notify;

struct OneHitSearch;

#[async_trait]
impl WebSearchTool for OneHitSearch {
    async fn search(&self, _query: &str, _max: usize) -> anyhow::Result<Vec<WebSearchHit>> {
        Ok(vec![WebSearchHit {
            url: "https://example.com/async".into(),
            title: "Rust Async Guide".into(),
            snippet: "async/await idioms".into(),
            matched_query: "Rust async".into(),
            search_tool: String::new(),
            search_engine: String::new(),
            author: None,
        }])
    }
}

/// A fetch that signals it started and then never finishes.
struct HangingFetch {
    started: Arc<Notify>,
}

#[async_trait]
impl WebFetchTool for HangingFetch {
    async fn fetch(&self, _url: &str) -> anyhow::Result<WebFetchedPage> {
        self.started.notify_one();
        std::future::pending().await
    }

    async fn fetch_with_limit(&self, url: &str, _max: usize) -> anyhow::Result<WebFetchedPage> {
        self.fetch(url).await
    }
}

#[tokio::test]
async fn test_research_cancel_stops_a_run_mid_gather() {
    let tmp = crate::test_temp_dir().unwrap();
    let research_root = tmp.path().join("research");
    tokio::fs::create_dir_all(&research_root).await.unwrap();

    let started = Arc::new(Notify::new());
    let web = WebGatherer::new(
        Arc::new(OneHitSearch),
        Arc::new(HangingFetch {
            started: started.clone(),
        }),
    );
    let cancel = RunCancel::new();
    let session = ResearchSession::new(
        ResearchManager::new(&research_root),
        Some(web),
        None,
        Arc::new(NoopAnalysisEngine),
    )
    .with_cancel(cancel.clone());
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

    let run = tokio::spawn(async move {
        session
            .run("cancelled", "Cancelled", &config, Arc::new(NoopObserver))
            .await
    });
    tokio::time::timeout(Duration::from_secs(10), started.notified())
        .await
        .expect("the run reaches its fetch");
    cancel.cancel();
    let outcome = tokio::time::timeout(Duration::from_secs(2), run)
        .await
        .expect("the run ends within 2 s of the cancel")
        .unwrap();
    assert!(
        matches!(outcome, Err(ResearchError::Cancelled)),
        "a cancelled run reports Cancelled, got {outcome:?}"
    );

    let item = ResearchManager::new(&research_root)
        .show("cancelled")
        .await
        .unwrap();
    assert_eq!(item.status, ResearchStatus::Draft, "no InProgress is left");
}

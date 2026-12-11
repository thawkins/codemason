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

/// Counts analysis events and cancels the run on the first one.
struct CancelOnFirstAnalysis {
    cancel: RunCancel,
    seen: std::sync::atomic::AtomicUsize,
}

impl codemason_research::SessionObserver for CancelOnFirstAnalysis {
    fn on_event(&self, event: codemason_research::SessionEvent) {
        if matches!(event, codemason_research::SessionEvent::Analysis(_)) {
            self.seen.fetch_add(1, std::sync::atomic::Ordering::SeqCst);
            self.cancel.cancel();
        }
    }
}

/// A page fetch that always succeeds.
struct OkFetch;

#[async_trait]
impl WebFetchTool for OkFetch {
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

fn gather_config(topic: &str) -> SessionConfig {
    SessionConfig {
        input: InputConfig {
            topic: topic.into(),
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
    }
}

/// R-20 review: the analysis worker outlives a cancelled pipeline; none of
/// its later events may reach the run's observer.
#[tokio::test]
async fn test_research_cancel_drops_events_from_the_analysis_worker() {
    let tmp = crate::test_temp_dir().unwrap();
    let root = tmp.path().join("research");
    tokio::fs::create_dir_all(&root).await.unwrap();
    let cancel = RunCancel::new();
    let session = ResearchSession::new(
        ResearchManager::new(&root),
        Some(WebGatherer::new(Arc::new(OneHitSearch), Arc::new(OkFetch))),
        None,
        Arc::new(NoopAnalysisEngine),
    )
    .with_cancel(cancel.clone());
    let observer = Arc::new(CancelOnFirstAnalysis {
        cancel,
        seen: std::sync::atomic::AtomicUsize::new(0),
    });
    let outcome = session
        .run(
            "gated",
            "Gated",
            &gather_config("Rust async runtime internals"),
            observer.clone(),
        )
        .await;
    assert!(
        matches!(outcome, Err(ResearchError::Cancelled)),
        "{outcome:?}"
    );
    // Let the blocking analysis task finish its remaining steps.
    tokio::time::sleep(Duration::from_millis(500)).await;
    assert_eq!(
        observer.seen.load(std::sync::atomic::Ordering::SeqCst),
        1,
        "only the event that triggered the cancel was delivered"
    );
}

/// R-20 review: a run paused on a clarifying question does not leave its item
/// `InProgress` while the question waits.
#[tokio::test]
async fn test_research_clarification_pause_restores_the_status() {
    let tmp = crate::test_temp_dir().unwrap();
    let root = tmp.path().join("research");
    tokio::fs::create_dir_all(&root).await.unwrap();
    let session = ResearchSession::new(
        ResearchManager::new(&root),
        Some(WebGatherer::new(Arc::new(OneHitSearch), Arc::new(OkFetch))),
        None,
        Arc::new(NoopAnalysisEngine),
    );
    let mut config = gather_config("rust");
    config.clarify = true;
    let outcome = session
        .run("paused", "Paused", &config, Arc::new(NoopObserver))
        .await;
    assert!(
        matches!(outcome, Err(ResearchError::NeedsClarification { .. })),
        "{outcome:?}"
    );
    let item = ResearchManager::new(&root).show("paused").await.unwrap();
    assert_eq!(item.status, ResearchStatus::Draft);
}

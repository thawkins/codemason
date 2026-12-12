//! R-19: the corpus analysis steps run off the async worker.
//!
//! Contradiction, loci, tension, digest and critic steps scan every source
//! body synchronously. Run inline they stall the tokio worker; they now run
//! on the blocking pool. Under `#[tokio::test]` every async task runs on the
//! test's own thread, so an analysis event emitted from another thread shows
//! the steps were moved off it.

use std::sync::{Arc, Mutex};
use std::thread::ThreadId;

use async_trait::async_trait;
use codemason_research::{
    AnalysisEvent, InputConfig, LocalConfig, NoopAnalysisEngine, ResearchManager, ResearchSession,
    SessionConfig, SessionEvent, SessionObserver, WebConfig, WebFetchTool, WebFetchedPage,
    WebGatherer, WebSearchHit, WebSearchTool,
};

/// Records the thread each analysis event arrives on.
#[derive(Default)]
struct AnalysisThreads {
    threads: Mutex<Vec<ThreadId>>,
}

impl SessionObserver for AnalysisThreads {
    fn on_event(&self, event: SessionEvent) {
        // The corpus steps only. Gap-fill fetches pages, so it awaits on the
        // worker, and the triple draft is built from the small digest; both
        // emit Analysis events too, now that the full tier runs them.
        if matches!(
            event,
            SessionEvent::Analysis(
                AnalysisEvent::ContradictionGraph { .. }
                    | AnalysisEvent::LociAnalysis { .. }
                    | AnalysisEvent::DepthInvestigation { .. }
                    | AnalysisEvent::CrossLocusReconcile { .. }
                    | AnalysisEvent::SourceTensions { .. }
                    | AnalysisEvent::EvidenceDigest { .. }
                    | AnalysisEvent::CorpusCritic { .. }
            )
        ) {
            self.threads
                .lock()
                .unwrap()
                .push(std::thread::current().id());
        }
    }
}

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
async fn test_research_corpus_offload_runs_analysis_off_the_worker() {
    let tmp = crate::test_temp_dir().unwrap();
    let research_root = tmp.path().join("research");
    tokio::fs::create_dir_all(&research_root).await.unwrap();

    let web = WebGatherer::new(Arc::new(OneHitSearch), Arc::new(OnePageFetch));
    let session = ResearchSession::new(
        ResearchManager::new(&research_root),
        Some(web),
        None,
        Arc::new(NoopAnalysisEngine),
    );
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
    let observer = Arc::new(AnalysisThreads::default());
    session
        .run("offload", "Offload", &config, observer.clone())
        .await
        .unwrap();

    let worker = std::thread::current().id();
    let threads = observer.threads.lock().unwrap().clone();
    assert!(!threads.is_empty(), "the run emits analysis events");
    assert!(
        threads.iter().all(|t| *t != worker),
        "analysis events came from the async worker thread"
    );
}

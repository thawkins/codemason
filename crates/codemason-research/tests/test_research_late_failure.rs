//! R-53: a run whose LLM fails after the gather keeps its gathered sources.
//!
//! R-03 (bad citation), R-06 (supervisor synthesis), R-16 (the completion
//! path) and R-21 (checkpoint and resume) are each tested on their own; this
//! drives the whole path - gather, then every LLM call failing - for the
//! tiered and supervisor modes. In both, the only LLM call after the gather
//! is the final synthesis; when it fails the run still finishes, with a
//! mechanical digest that says so, and keeps every source it gathered.

use std::collections::BTreeSet;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::{Arc, Mutex};
use std::time::Duration;

use async_trait::async_trait;
use codemason_research::{
    InputConfig, LlmAnalysisEngine, LocalConfig, ResearchManager, ResearchMode, ResearchSession,
    SessionConfig, SessionEvent, SessionObserver, Source, WebConfig, WebFetchTool, WebFetchedPage,
    WebGatherer, WebSearchHit, WebSearchTool,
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

/// Records the URL of every page the gather captured, before any synthesis.
#[derive(Default)]
struct Captured(Mutex<BTreeSet<String>>);

impl SessionObserver for Captured {
    fn on_event(&self, event: SessionEvent) {
        if let SessionEvent::WebCaptured { url, .. } = event {
            self.0.lock().unwrap().insert(url);
        }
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

    let captured = Arc::new(Captured::default());
    let outcome = session
        .run("late", "Late", &config(mode), captured.clone())
        .await
        .expect("a failed synthesis does not fail the run");

    assert!(fetch.fetches.load(Ordering::SeqCst) > 0, "the run gathered");
    assert!(mock.state().calls() > 0, "the synthesis was attempted");
    let captured = captured.0.lock().unwrap().clone();
    assert!(captured.len() > 1, "the gather captured several pages");
    let kept: BTreeSet<String> = outcome
        .sources
        .iter()
        .filter_map(|source| match source {
            Source::Web { url, .. } => Some(url.clone()),
            _ => None,
        })
        .collect();
    assert_eq!(kept, captured, "every captured page reaches the outcome");
    let kept = outcome.sources.len();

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
    let on_disk: String = std::fs::read_dir(item.join("sources"))
        .unwrap()
        .filter_map(Result::ok)
        .map(|e| std::fs::read_to_string(e.path()).unwrap_or_default())
        .collect();
    for url in &captured {
        assert!(report.contains(url.as_str()), "the report cites {url}");
        assert!(
            on_disk.contains(url.as_str()),
            "{url} is saved under sources/"
        );
    }
}

#[tokio::test]
async fn test_research_late_failure_tiered_run_keeps_its_sources() {
    late_failure_keeps_sources(ResearchMode::Tiered).await;
}

#[tokio::test]
async fn test_research_late_failure_supervisor_run_keeps_its_sources() {
    late_failure_keeps_sources(ResearchMode::Supervisor).await;
}

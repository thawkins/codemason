//! R-51: run counters - LLM requests, tokens, fetched bytes and phase times.
//!
//! The counters are process-wide, so the exact-count test relies on nextest
//! running each test in its own process (the workspace's runner).

use std::sync::Arc;
use std::sync::atomic::{AtomicU64, Ordering};
use std::time::Duration;

use async_trait::async_trait;
use codemason_research::run_counters::{GATHER_STAGE, PhaseClock, RunCounters, summary_line};
use codemason_research::session::{NoopObserver, SessionPhase};
use codemason_research::{
    LlmAnalysisEngine, ResearchManager, ResearchSession, SessionConfig, WebConfig, WebFetchTool,
    WebFetchedPage, WebGatherer, WebSearchHit, WebSearchTool,
};

#[path = "mock_llm.rs"]
mod mock_llm;
use mock_llm::{MockLlm, Reply};

/// Search that returns `n` hits naming the query, so relevance keeps them.
struct Search;

#[async_trait]
impl WebSearchTool for Search {
    async fn search(&self, query: &str, max_results: usize) -> anyhow::Result<Vec<WebSearchHit>> {
        Ok((0..max_results.min(5))
            .map(|i| WebSearchHit {
                url: format!("https://example.com/{}/{i}", query.replace(' ', "-")),
                title: format!("{query} page {i}"),
                snippet: format!("About {query}."),
                matched_query: String::new(),
                search_tool: "fake".into(),
                search_engine: "fake".into(),
                author: None,
            })
            .collect())
    }
}

/// Fetch that returns a fixed body and counts the bytes it hands back.
struct Fetch {
    bytes: AtomicU64,
}

#[async_trait]
impl WebFetchTool for Fetch {
    async fn fetch(&self, url: &str) -> anyhow::Result<WebFetchedPage> {
        let body = "Rust async runtimes schedule tasks cooperatively. ".repeat(40);
        self.bytes.fetch_add(body.len() as u64, Ordering::Relaxed);
        Ok(WebFetchedPage {
            published_at: None,
            url: url.to_string(),
            title: format!("Article {url}"),
            body: Arc::from(body),
            content_type: None,
            page_type: None,
            language: None,
            author: None,
        })
    }

    async fn fetch_with_limit(
        &self,
        url: &str,
        _max_bytes: usize,
    ) -> anyhow::Result<WebFetchedPage> {
        self.fetch(url).await
    }
}

#[tokio::test]
async fn test_run_counters_count_every_llm_request_and_fetched_byte() {
    let tmp = crate::test_temp_dir().unwrap();
    let mock = MockLlm::new()
        .with_usage(100, 20)
        .with_fallback(Reply::text("## Summary\n\nRust async runtimes [#1]."));
    let fetch = Arc::new(Fetch {
        bytes: AtomicU64::new(0),
    });
    let web = WebGatherer::new(Arc::new(Search), fetch.clone());
    let engine = LlmAnalysisEngine::new(mock.registry(), "mock", "m")
        .with_retry_backoff(Duration::from_millis(1));
    let session = ResearchSession::new(
        ResearchManager::new(tmp.path().join("research")),
        Some(web),
        None,
        Arc::new(engine),
    );
    let mut config = SessionConfig {
        web: WebConfig {
            max_web_results: 5,
            ..WebConfig::default()
        },
        clarify: false,
        ..SessionConfig::default()
    };
    config.input.topic = "Rust async runtimes".to_string();

    let before = RunCounters::snapshot();
    session
        .run(
            "rust-async",
            "Rust async runtimes",
            &config,
            Arc::new(NoopObserver),
        )
        .await
        .expect("run");
    let run = RunCounters::snapshot().since(before);

    let calls = mock.state().calls() as u64;
    assert!(calls > 0, "the run made LLM requests");
    assert_eq!(run.llm_calls, calls, "every LLM request is counted");
    assert_eq!(run.input_tokens, calls * 100);
    assert_eq!(run.output_tokens, calls * 20);
    let fetched = fetch.bytes.load(Ordering::Relaxed);
    assert!(fetched > 0, "the run fetched pages");
    assert_eq!(run.bytes_fetched, fetched, "every fetched byte is counted");
}

#[test]
fn test_run_counters_since_is_the_difference() {
    let before = RunCounters {
        llm_calls: 2,
        input_tokens: 10,
        output_tokens: 5,
        bytes_fetched: 100,
    };
    let after = RunCounters {
        llm_calls: 7,
        input_tokens: 40,
        output_tokens: 9,
        bytes_fetched: 1100,
    };
    assert_eq!(
        after.since(before),
        RunCounters {
            llm_calls: 5,
            input_tokens: 30,
            output_tokens: 4,
            bytes_fetched: 1000,
        }
    );
    assert_eq!(
        before.since(after),
        RunCounters::default(),
        "never negative"
    );
}

#[test]
fn test_phase_clock_adds_a_reentered_phase_in_first_entry_order() {
    let mut clock = PhaseClock::new();
    clock.enter(SessionPhase::Web);
    std::thread::sleep(Duration::from_millis(20));
    clock.enter(SessionPhase::Synthesize);
    std::thread::sleep(Duration::from_millis(20));
    clock.enter(SessionPhase::Web);
    std::thread::sleep(Duration::from_millis(20));
    let (total, phases) = clock.finish();
    let names: Vec<_> = phases.iter().map(|(p, _)| *p).collect();
    assert_eq!(names, vec![GATHER_STAGE, "synthesize"]);
    assert!(phases[0].1 >= Duration::from_millis(40), "{phases:?}");
    assert!(phases[1].1 >= Duration::from_millis(20), "{phases:?}");
    assert!(total >= phases[0].1 + phases[1].1);
}

#[test]
fn test_run_counters_summary_line() {
    let line = summary_line(
        Duration::from_millis(312_400),
        &[
            (GATHER_STAGE, Duration::from_millis(120_100)),
            ("synthesize", Duration::from_secs(150)),
        ],
        RunCounters {
            llm_calls: 42,
            input_tokens: 120_000,
            output_tokens: 30_000,
            bytes_fetched: 3_200_000,
        },
    );
    assert_eq!(
        line,
        "run: 312.4s (gather+analysis 120.1s, synthesize 150.0s); 42 LLM calls, \
         120000 in / 30000 out tokens; 3.2 MB fetched"
    );
}

/// Review of R-51: a provider that reports usage after its finish event still
/// has its tokens counted at every request site that drains a stream: the
/// planner, the query decomposer and the subject summary.
#[tokio::test]
async fn test_run_counters_count_usage_reported_after_finish() {
    use codemason_research::planner::{LlmPlanner, Planner};
    use codemason_research::{LlmQueryDecomposer, QueryDecomposer};

    let mock = MockLlm::new()
        .with_usage_after_finish(100, 20)
        .with_fallback(Reply::text(
            r#"{"topic": "async", "title": "Async", "questions": [], "queries": []}"#,
        ));

    let before = RunCounters::snapshot();
    // The answers need not parse: each site falls back after counting.
    let _ = LlmPlanner::new(mock.registry(), "mock", "m")
        .plan("Rust async runtimes")
        .await;
    let _ = LlmQueryDecomposer::new(mock.registry(), "mock", "m")
        .decompose("Rust async runtimes")
        .await;
    let _ = LlmAnalysisEngine::new(mock.registry(), "mock", "m")
        .summarize_subject("tokio is a runtime")
        .await;
    let run = RunCounters::snapshot().since(before);

    assert_eq!(mock.state().calls(), 3, "each site made one request");
    assert_eq!(run.input_tokens, 300, "every site counted its input tokens");
    assert_eq!(
        run.output_tokens, 60,
        "every site counted its output tokens"
    );
}

/// Review of R-51: the session announces `web` and `local` back to back and
/// then runs both gatherers together, so their announcements cannot time
/// them apart. The clock times the whole span, through `specs` and the corpus
/// analysis after it, as one stage named for that work - not as `local`.
#[test]
fn test_phase_clock_times_the_concurrent_gather_as_one_stage() {
    let mut clock = PhaseClock::new();
    clock.enter(SessionPhase::Web);
    clock.enter(SessionPhase::Local);
    std::thread::sleep(Duration::from_millis(30));
    clock.enter(SessionPhase::Specs);
    std::thread::sleep(Duration::from_millis(30));
    clock.enter(SessionPhase::Synthesize);
    let (_, stages) = clock.finish();
    let names: Vec<_> = stages.iter().map(|(s, _)| *s).collect();
    assert_eq!(names, vec![GATHER_STAGE, "synthesize"]);
    assert!(stages[0].1 >= Duration::from_millis(60), "{stages:?}");
}

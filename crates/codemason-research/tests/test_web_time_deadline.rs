//! Integration tests for the `--web-time` / `web_phase_timeout_secs`
//! web-gathering phase deadline (Milestone H-001 extension).
//!
//! The deadline is a hard limit on the whole web phase of a run: once it
//! elapses no new search or fetch starts, fetches still in flight are
//! dropped, and the run proceeds with the sources captured so far. Every web
//! pass of the run (the main gather, iterative rounds, supervisor researchers
//! and gap-fill) shares the one deadline.

use std::sync::{Arc, Mutex};
use std::time::Instant;

use codemason_research::{
    DEFAULT_WEB_PHASE_TIMEOUT_SECS, InputConfig, LocalConfig, ResearchManager, ResearchSession,
    SessionConfig, SessionEvent, SessionObserver, WebConfig, WebFetchTool, WebFetchedPage,
    WebGatherer, WebSearchHit, WebSearchTool,
};

/// Search returning `hits` immediately.
struct FakeSearch {
    hits: Vec<WebSearchHit>,
}

#[async_trait::async_trait]
impl WebSearchTool for FakeSearch {
    async fn search(&self, _query: &str, _max: usize) -> anyhow::Result<Vec<WebSearchHit>> {
        Ok(self.hits.clone())
    }
}

/// Fetch that returns instantly for `fast` URLs and otherwise returns a
/// slow-marker page after a moderate sleep (1.5 s), long enough to outlive
/// the test deadlines.
struct MixedFetch {
    fast: Vec<String>,
}

impl MixedFetch {
    fn is_fast(&self, url: &str) -> bool {
        self.fast.iter().any(|u| u == url)
    }
}

#[async_trait::async_trait]
impl WebFetchTool for MixedFetch {
    async fn fetch(&self, url: &str) -> anyhow::Result<WebFetchedPage> {
        if self.is_fast(url) {
            Ok(WebFetchedPage {
                published_at: None,
                url: url.to_string(),
                title: format!("Fast page {url}"),
                body: Arc::from("Rust async runtime details. ".repeat(30)),
                content_type: None,
                page_type: None,
                language: None,
                author: None,
            })
        } else {
            tokio::time::sleep(std::time::Duration::from_millis(1500)).await;
            Ok(WebFetchedPage {
                published_at: None,
                url: url.to_string(),
                title: "Slow page".into(),
                body: Arc::from("slow body about Rust async runtime. ".repeat(12)),
                content_type: None,
                page_type: None,
                language: None,
                author: None,
            })
        }
    }

    async fn fetch_with_limit(
        &self,
        url: &str,
        max_bytes: usize,
    ) -> anyhow::Result<WebFetchedPage> {
        let mut page = self.fetch(url).await?;
        if page.body.len() > max_bytes {
            let truncated =
                codemason_research::truncate_body_to_bytes(page.body.as_ref(), max_bytes);
            page.body = std::sync::Arc::from(truncated);
        }
        Ok(page)
    }
}

fn hit(url: &str) -> WebSearchHit {
    WebSearchHit {
        url: url.to_string(),
        title: format!("Rust async {url}"),
        snippet: "Tokio runtime async await".into(),
        matched_query: String::new(),
        search_tool: "test".into(),
        search_engine: "test".into(),
        author: None,
    }
}

/// Records every observed session event.
#[derive(Debug, Default)]
struct CaptureEvents(Mutex<Vec<SessionEvent>>);

impl SessionObserver for CaptureEvents {
    fn on_event(&self, event: SessionEvent) {
        self.0.lock().unwrap().push(event);
    }
}

/// Minimal session config: web-only, no local/spec gathering, no decomposition
/// (no LLM wired), so the fakes fully control timing.
fn web_only_cfg(deadline_secs: Option<u64>, topic: &str) -> SessionConfig {
    SessionConfig {
        input: InputConfig {
            topic: topic.into(),
            ..InputConfig::default()
        },
        web: WebConfig {
            max_web_results: 10,
            fetch_timeout_secs: 150,
            web_phase_timeout_secs: deadline_secs,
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

#[tokio::test]
async fn test_web_deadline_returns_partial_sources_and_proceeds() {
    let fast_urls = vec![
        "https://fast-one.example".to_string(),
        "https://fast-two.example".to_string(),
    ];
    let web = WebGatherer::new(
        Arc::new(FakeSearch {
            hits: vec![
                hit("https://fast-one.example"),
                hit("https://fast-two.example"),
                hit("https://slow.example"),
            ],
        }),
        Arc::new(StallingFetch {
            fast: MixedFetch { fast: fast_urls },
        }),
    );

    let tmp = crate::test_temp_dir().unwrap();
    let research_root = tmp.path().join("research");
    tokio::fs::create_dir_all(&research_root).await.unwrap();
    let manager = ResearchManager::new(&research_root);
    let session = ResearchSession::new(
        manager,
        Some(web),
        None,
        Arc::new(codemason_research::NoopAnalysisEngine),
    );
    let observer = Arc::new(CaptureEvents::default());

    let started = Instant::now();
    let outcome = session
        .run(
            "web-deadline-partial",
            "Partial",
            &web_only_cfg(Some(FAST_PAGE_DEADLINE.as_secs()), "Rust async runtime"),
            observer.clone(),
        )
        .await
        .expect("run should complete despite the deadline");

    assert!(
        started.elapsed() < std::time::Duration::from_secs(30),
        "run should stay prompt, took {:?}",
        started.elapsed()
    );

    // The deadline is a hard limit: the fast pages are kept, the slow fetch
    // still in flight when it elapses is dropped.
    let web_urls: Vec<&str> = outcome
        .sources
        .iter()
        .filter_map(|s| match s {
            codemason_research::Source::Web { url, .. } => Some(url.as_str()),
            _ => None,
        })
        .collect();
    assert_eq!(
        web_urls.len(),
        2,
        "only the two fast sources can be captured before the deadline, got {web_urls:?}"
    );
    assert!(
        !web_urls.iter().any(|u| u.contains("slow")),
        "the slow fetch must be dropped at the deadline: {web_urls:?}"
    );

    // The deadline was surfaced as a `web_deadline` RunStep diagnostic.
    {
        let events = observer.0.lock().unwrap();
        let deadline_events: Vec<_> = events
            .iter()
            .filter(|e| {
                matches!(
                    e,
                    SessionEvent::RunStep { step, .. } if step == "web_deadline"
                )
            })
            .collect();
        assert_eq!(
            deadline_events.len(),
            1,
            "exactly one web_deadline event must be emitted per gather phase (FR-004), got {deadline_events:?}"
        );
    }

    // The sources captured before the deadline survive to a written
    // RESEARCH.md.
    let research_md = crate::research_report_path(&research_root, "web-deadline-partial").await;
    assert!(
        research_md.is_file(),
        "RESEARCH.md must be written after the gather phase"
    );
    let body = tokio::fs::read_to_string(&research_md).await.unwrap();
    assert!(
        body.contains("Fast page https://fast-one.example"),
        "RESEARCH.md should cite the first captured source title; got:\n{body}"
    );
    assert!(
        body.contains("Fast page https://fast-two.example"),
        "RESEARCH.md should cite the second captured source title; got:\n{body}"
    );
    assert!(
        body.contains("## References Index"),
        "RESEARCH.md should include the References Index; got:\n{body}"
    );
}

#[tokio::test]
async fn test_default_web_phase_timeout_is_180_seconds() {
    assert_eq!(
        DEFAULT_WEB_PHASE_TIMEOUT_SECS, 180,
        "the web phase deadline default should be 180 seconds"
    );
    let cfg = SessionConfig::default();
    assert_eq!(cfg.web.web_phase_timeout_secs, Some(180));
}

#[tokio::test]
async fn test_web_time_zero_disables_the_deadline() {
    // `--web-time 0` maps to `Some(0)`, which disables the deadline: the
    // gather is free to use its per-page fetch timeouts only. With fast
    // fetches the run completes normally and no web_deadline event fires.
    let fast_urls = vec!["https://fast-one.example".to_string()];
    let web = WebGatherer::new(
        Arc::new(FakeSearch {
            hits: vec![hit("https://fast-one.example")],
        }),
        Arc::new(MixedFetch { fast: fast_urls }),
    );

    let tmp = crate::test_temp_dir().unwrap();
    let research_root = tmp.path().join("research");
    tokio::fs::create_dir_all(&research_root).await.unwrap();
    let manager = ResearchManager::new(&research_root);
    let session = ResearchSession::new(
        manager,
        Some(web),
        None,
        Arc::new(codemason_research::NoopAnalysisEngine),
    );
    let observer = Arc::new(CaptureEvents::default());

    let outcome = session
        .run(
            "web-time-zero",
            "Zero",
            &web_only_cfg(Some(0), "Rust async runtime"),
            observer.clone(),
        )
        .await
        .expect("run should complete");
    assert_eq!(
        outcome
            .sources
            .iter()
            .filter(|s| matches!(s, codemason_research::Source::Web { .. }))
            .count(),
        1
    );
    let events = observer.0.lock().unwrap();
    assert!(
        !events.iter().any(|e| matches!(
            e,
            SessionEvent::RunStep { step, .. } if step == "web_deadline"
        )),
        "no web_deadline event should fire when the deadline is disabled"
    );
}

#[test]
fn test_web_time_flag_parses_to_web_phase_timeout() {
    let cmd =
        codemason_research::ResearchCliCommand::parse("create my-topic \"A topic\" --web-time 90");
    match cmd {
        codemason_research::ResearchCliCommand::Create {
            web_phase_timeout_secs,
            ..
        } => {
            assert_eq!(web_phase_timeout_secs, Some(90));
        }
        other => panic!("expected Create, got {other:?}"),
    }

    // The legacy long form still parses.
    let cmd = codemason_research::ResearchCliCommand::parse(
        "create my-topic \"A topic\" --web-phase-timeout-secs 120",
    );
    match cmd {
        codemason_research::ResearchCliCommand::Create {
            web_phase_timeout_secs,
            ..
        } => {
            assert_eq!(web_phase_timeout_secs, Some(120));
        }
        other => panic!("expected Create, got {other:?}"),
    }

    // `--web-time 0` is preserved so the deadline can be disabled.
    let cmd =
        codemason_research::ResearchCliCommand::parse("create my-topic \"A topic\" --web-time 0");
    match cmd {
        codemason_research::ResearchCliCommand::Create {
            web_phase_timeout_secs,
            ..
        } => {
            assert_eq!(web_phase_timeout_secs, Some(0));
        }
        other => panic!("expected Create, got {other:?}"),
    }
}

/// FR-009: when the web-gather phase begins with an active deadline, a
/// `web_phase_start` RunStep notification carrying the effective deadline
/// seconds must reach the session event stream before any other deadline
/// diagnostic fires.
#[tokio::test]
async fn test_phase_start_notification_emitted_once_with_deadline() {
    let web = WebGatherer::new(
        Arc::new(FakeSearch {
            hits: vec![hit("https://fast-one.example")],
        }),
        Arc::new(MixedFetch {
            fast: vec!["https://fast-one.example".to_string()],
        }),
    );

    let tmp = crate::test_temp_dir().unwrap();
    let research_root = tmp.path().join("research");
    tokio::fs::create_dir_all(&research_root).await.unwrap();
    let manager = ResearchManager::new(&research_root);
    let session = ResearchSession::new(
        manager,
        Some(web),
        None,
        Arc::new(codemason_research::NoopAnalysisEngine),
    );
    let observer = Arc::new(CaptureEvents::default());

    session
        .run(
            "web-phase-start",
            "Start",
            &web_only_cfg(Some(45), "Rust async runtime"),
            observer.clone(),
        )
        .await
        .expect("run should complete");

    let events = observer.0.lock().unwrap();
    let starts: Vec<_> = events
        .iter()
        .filter(|e| {
            matches!(
                e,
                SessionEvent::RunStep { step, .. } if step == "web_phase_start"
            )
        })
        .collect();
    assert_eq!(
        starts.len(),
        1,
        "exactly one web_phase_start event expected, got {starts:?}"
    );
    match starts[0] {
        SessionEvent::RunStep {
            step,
            status,
            detail,
        } => {
            assert_eq!(step, "web_phase_start");
            assert_eq!(status, "in_progress");
            let detail = detail.as_deref().unwrap_or_default();
            // The event carries the *remaining* effective deadline at phase
            // start, so a 45s budget observed after session setup may report
            // 44s. Parse and range-check instead of exact-matching.
            let secs: u64 = detail
                .strip_prefix("web phase deadline: ")
                .and_then(|rest| rest.strip_suffix('s'))
                .and_then(|num| num.parse().ok())
                .unwrap_or_else(|| {
                    panic!("phase-start detail must carry deadline seconds, got {detail:?}")
                });
            assert!(
                (1..=45).contains(&secs),
                "effective deadline must be within the configured budget, got {secs}s ({detail:?})"
            );
        }
        other => panic!("expected RunStep, got {other:?}"),
    }
}

/// FR-009: with the deadline disabled (`--web-time 0`), no phase-start
/// notification is emitted - the UI must not render a countdown.
#[tokio::test]
async fn test_phase_start_notification_absent_when_deadline_disabled() {
    let web = WebGatherer::new(
        Arc::new(FakeSearch {
            hits: vec![hit("https://fast-one.example")],
        }),
        Arc::new(MixedFetch {
            fast: vec!["https://fast-one.example".to_string()],
        }),
    );

    let tmp = crate::test_temp_dir().unwrap();
    let research_root = tmp.path().join("research");
    tokio::fs::create_dir_all(&research_root).await.unwrap();
    let manager = ResearchManager::new(&research_root);
    let session = ResearchSession::new(
        manager,
        Some(web),
        None,
        Arc::new(codemason_research::NoopAnalysisEngine),
    );
    let observer = Arc::new(CaptureEvents::default());

    session
        .run(
            "web-phase-start-zero",
            "Zero",
            &web_only_cfg(Some(0), "Rust async runtime"),
            observer.clone(),
        )
        .await
        .expect("run should complete");

    let events = observer.0.lock().unwrap();
    assert!(
        !events.iter().any(|e| matches!(
            e,
            SessionEvent::RunStep { step, .. } if step == "web_phase_start"
        )),
        "no web_phase_start event should fire when the deadline is disabled, got {events:?}"
    );
}

/// FR-008 helper: a search tool that records the wall-clock time of every
/// call so tests can assert that no search was issued after the deadline.
struct CountingSearch {
    hits: Vec<WebSearchHit>,
    delay: std::time::Duration,
    call_times: Mutex<Vec<Instant>>,
}

impl CountingSearch {
    fn calls(&self) -> usize {
        self.call_times.lock().unwrap().len()
    }

    fn calls_after(&self, deadline: Instant) -> usize {
        self.call_times
            .lock()
            .unwrap()
            .iter()
            .filter(|t| **t > deadline)
            .count()
    }
}

#[async_trait::async_trait]
impl WebSearchTool for CountingSearch {
    async fn search(&self, _query: &str, _max: usize) -> anyhow::Result<Vec<WebSearchHit>> {
        self.call_times.lock().unwrap().push(Instant::now());
        if !self.delay.is_zero() {
            tokio::time::sleep(self.delay).await;
        }
        Ok(self.hits.clone())
    }
}

/// FR-008 helper: a decomposer that fans the topic out into `n` sub-queries
/// so the search stage has more work queued than the deadline allows.
struct MultiQueries(usize);

#[async_trait::async_trait]
impl codemason_research::QueryDecomposer for MultiQueries {
    async fn decompose(&self, _topic: &str) -> anyhow::Result<Vec<String>> {
        Ok((0..self.0).map(|i| format!("sub-query {i}")).collect())
    }
}

/// Helper: a fetch tool that records the wall-clock time of every call and
/// completes every page after a configurable delay.
struct CountingFetch {
    delay: std::time::Duration,
    call_times: Mutex<Vec<Instant>>,
}

impl CountingFetch {
    fn calls(&self) -> usize {
        self.call_times.lock().unwrap().len()
    }

    fn calls_after(&self, deadline: Instant) -> usize {
        self.call_times
            .lock()
            .unwrap()
            .iter()
            .filter(|t| **t > deadline)
            .count()
    }
}

#[async_trait::async_trait]
impl WebFetchTool for CountingFetch {
    async fn fetch(&self, url: &str) -> anyhow::Result<WebFetchedPage> {
        self.call_times.lock().unwrap().push(Instant::now());
        if !self.delay.is_zero() {
            tokio::time::sleep(self.delay).await;
        }
        Ok(WebFetchedPage {
            published_at: None,
            url: url.to_string(),
            title: format!("Page {url}"),
            body: Arc::from("Rust async runtime details. ".repeat(30)),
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
            let truncated =
                codemason_research::truncate_body_to_bytes(page.body.as_ref(), max_bytes);
            page.body = std::sync::Arc::from(truncated);
        }
        Ok(page)
    }
}

/// FR-008 (no new searches after the deadline): the search stage polls at
/// most `buffer_unordered(4)` sub-queries at once. With 8 sub-queries whose
/// searches each take 2 s and a 500 ms deadline, the deadline elapses while
/// the first batch is still in flight, so the loop must break before any of
/// the remaining four searches is started.
#[tokio::test]
async fn test_no_search_issued_after_deadline() {
    let search = Arc::new(CountingSearch {
        hits: vec![hit("https://fast-one.example")],
        delay: std::time::Duration::from_secs(2),
        call_times: Mutex::new(Vec::new()),
    });
    let fetch = Arc::new(CountingFetch {
        delay: std::time::Duration::ZERO,
        call_times: Mutex::new(Vec::new()),
    });
    let deadline = Instant::now() + std::time::Duration::from_millis(500);
    let web = WebGatherer::new(search.clone(), fetch.clone())
        .with_decomposer(Arc::new(MultiQueries(8)))
        .with_phase_deadline(Some(deadline));

    let started = Instant::now();
    let result = web
        .gather_with_observer("Rust async runtime", 8, None)
        .await
        .expect("deadline-truncated gather must return a partial result");
    let elapsed = started.elapsed();

    // The first search batch sleeps 2 s; the deadline (500 ms) must break
    // the loop long before any second batch could start.
    assert!(
        elapsed < std::time::Duration::from_secs(30),
        "the truncated search loop must not wait for in-flight searches, took {elapsed:?}"
    );
    // Only the initial buffer_unordered(4) batch was ever started: every
    // search call happened before the deadline, none after.
    assert_eq!(
        search.calls(),
        4,
        "only the first in-flight batch may be issued, got {} calls at {:?}",
        search.calls(),
        search.call_times.lock().unwrap()
    );
    assert_eq!(
        search.calls_after(deadline),
        0,
        "no search may be issued after the deadline"
    );
    // The truncated search stage yields no hits, so the fetch stage - which
    // only starts from search hits - must never run at all.
    assert_eq!(
        fetch.calls(),
        0,
        "no fetch may be issued when the search stage was truncated before any hit"
    );
    assert!(
        result.sources.is_empty(),
        "no sources can be captured after the deadline: {:?}",
        result.sources
    );
}

/// Fetch that returns instantly for `fast` URLs, like [`MixedFetch`], and
/// never returns for any other.
///
/// The deadline tests that keep the fast page use it with a deadline of
/// seconds rather than half a second: on a loaded machine the fast page alone
/// took longer than 500 ms to capture, so the gatherer rightly dropped it and
/// the test failed. A slow page that never arrives keeps "the slow fetch is
/// dropped at the deadline" true however long the deadline is.
struct StallingFetch {
    fast: MixedFetch,
}

#[async_trait::async_trait]
impl WebFetchTool for StallingFetch {
    async fn fetch(&self, url: &str) -> anyhow::Result<WebFetchedPage> {
        if self.fast.is_fast(url) {
            self.fast.fetch(url).await
        } else {
            std::future::pending().await
        }
    }

    async fn fetch_with_limit(
        &self,
        url: &str,
        _max_bytes: usize,
    ) -> anyhow::Result<WebFetchedPage> {
        self.fetch(url).await
    }
}

/// The deadline the fast-page tests use: long enough for the fast page to be
/// captured on a loaded machine, and the slow ones never finish before it.
const FAST_PAGE_DEADLINE: std::time::Duration = std::time::Duration::from_secs(3);

/// How long those tests may take: the deadline plus room for the scheduler.
/// A pass that waited for a slow fetch would never end at all.
const FAST_PAGE_BOUND: std::time::Duration = std::time::Duration::from_secs(10);

/// The deadline is a hard limit on the fetch stage too: a page fetched
/// before it is kept, and the fetches still in flight when it elapses are
/// dropped rather than awaited.
#[tokio::test]
async fn test_fetches_in_flight_are_dropped_at_deadline() {
    let search = Arc::new(CountingSearch {
        hits: vec![
            hit("https://fast-one.example"),
            hit("https://slow.example"),
            hit("https://slow-two.example"),
        ],
        delay: std::time::Duration::ZERO,
        call_times: Mutex::new(Vec::new()),
    });
    // The slow fetches never return; only the deadline can end the pass.
    let deadline = Instant::now() + FAST_PAGE_DEADLINE;
    let web = WebGatherer::new(
        search.clone(),
        Arc::new(StallingFetch {
            fast: MixedFetch {
                fast: vec!["https://fast-one.example".to_string()],
            },
        }),
    )
    .with_phase_deadline(Some(deadline))
    .with_fetch_timeout(std::time::Duration::from_secs(10));

    let started = Instant::now();
    let result = web
        .gather_with_observer("Rust async runtime", 5, None)
        .await
        .expect("a deadline-truncated gather returns what it captured");
    let elapsed = started.elapsed();

    assert!(
        elapsed < FAST_PAGE_BOUND,
        "the pass must end at the deadline, not wait for the slow fetches; took {elapsed:?}"
    );
    let urls: Vec<String> = result
        .sources
        .iter()
        .map(|s| s.path_or_url().to_string())
        .collect();
    assert_eq!(
        urls,
        vec!["https://fast-one.example".to_string()],
        "only the page fetched before the deadline is kept"
    );
}

/// No fetch starts once the deadline has passed: with one fetch at a time and
/// 300 ms per page, a 500 ms deadline admits two fetch starts at most.
#[tokio::test]
async fn test_no_fetch_started_after_deadline() {
    let search = Arc::new(CountingSearch {
        hits: (0..5)
            .map(|i| hit(&format!("https://page-{i}.example")))
            .collect(),
        delay: std::time::Duration::ZERO,
        call_times: Mutex::new(Vec::new()),
    });
    let fetch = Arc::new(CountingFetch {
        delay: std::time::Duration::from_millis(300),
        call_times: Mutex::new(Vec::new()),
    });
    let deadline = Instant::now() + std::time::Duration::from_millis(500);
    let web = WebGatherer::new(search.clone(), fetch.clone())
        .with_phase_deadline(Some(deadline))
        .with_fetch_concurrency(1)
        .with_fetch_timeout(std::time::Duration::from_secs(10));

    web.gather_with_observer("Rust async runtime", 5, None)
        .await
        .expect("a deadline-truncated gather returns what it captured");

    assert_eq!(
        fetch.calls_after(deadline),
        0,
        "no fetch may start after the deadline, starts at {:?}",
        fetch.call_times.lock().unwrap()
    );
    assert!(
        fetch.calls() <= 2,
        "at most two 300 ms fetches fit in 500 ms, got {}",
        fetch.calls()
    );
}

/// A search whose hits echo the query, so the relevance pre-filter keeps
/// them for whatever sub-questions the planner asks; it counts its calls.
struct EchoSearch {
    calls: Mutex<usize>,
}

#[async_trait::async_trait]
impl WebSearchTool for EchoSearch {
    async fn search(&self, query: &str, _max: usize) -> anyhow::Result<Vec<WebSearchHit>> {
        let mut calls = self.calls.lock().unwrap();
        *calls += 1;
        Ok(vec![WebSearchHit {
            url: format!("https://slow-{calls}.example"),
            title: query.to_string(),
            snippet: query.to_string(),
            matched_query: String::new(),
            search_tool: "test".into(),
            search_engine: "test".into(),
            author: None,
        }])
    }
}

/// Supervisor and competitive researchers keep to the run's web deadline: a
/// researcher whose fetches outlive it returns at the deadline instead of
/// waiting for them.
#[tokio::test]
async fn test_researcher_stops_at_the_run_web_deadline() {
    use codemason_research::{IterativeResearcherNode, ResearcherNode};

    let search = Arc::new(EchoSearch {
        calls: Mutex::new(0),
    });
    let fetch = Arc::new(CountingFetch {
        delay: std::time::Duration::from_millis(1500),
        call_times: Mutex::new(Vec::new()),
    });
    // Every fetch takes 1.5 s, three times the 500 ms deadline.
    let web = WebGatherer::new(search, fetch.clone())
        .with_fetch_timeout(std::time::Duration::from_secs(10));
    let deadline = Instant::now() + std::time::Duration::from_millis(500);
    let node =
        IterativeResearcherNode::new(Some(web), Arc::new(codemason_research::NoopAnalysisEngine))
            .with_llm_compression(false)
            .with_web_deadline(Some(deadline));

    let started = Instant::now();
    node.research(
        "r1",
        "Rust async runtime",
        Arc::new(codemason_research::NoopObserver),
    )
    .await
    .expect("a researcher past its deadline still returns its findings");

    assert!(
        fetch.calls() > 0,
        "the researcher must have started fetching"
    );
    assert!(
        started.elapsed() < std::time::Duration::from_millis(1400),
        "the researcher must stop at the deadline, took {:?}",
        started.elapsed()
    );
}

/// A supervisor run hands its researchers the run's web deadline: with every
/// fetch outliving a 1 s `--web-time`, no fetch starts after the deadline.
#[tokio::test]
async fn test_supervisor_run_keeps_to_the_web_deadline() {
    let fetch = Arc::new(CountingFetch {
        delay: std::time::Duration::from_millis(1500),
        call_times: Mutex::new(Vec::new()),
    });
    let web = WebGatherer::new(
        Arc::new(EchoSearch {
            calls: Mutex::new(0),
        }),
        fetch.clone(),
    )
    .with_fetch_timeout(std::time::Duration::from_secs(10));
    let tmp = crate::test_temp_dir().unwrap();
    let research_root = tmp.path().join("research");
    tokio::fs::create_dir_all(&research_root).await.unwrap();
    let session = ResearchSession::new(
        ResearchManager::new(&research_root),
        Some(web),
        None,
        Arc::new(codemason_research::NoopAnalysisEngine),
    );
    let config = SessionConfig {
        engine: codemason_research::RunEngineConfig {
            mode: codemason_research::ResearchMode::Supervisor,
            ..codemason_research::RunEngineConfig::default()
        },
        ..web_only_cfg(Some(1), "Rust async runtime")
    };

    let started = Instant::now();
    session
        .run(
            "web-deadline-supervisor",
            "Supervisor",
            &config,
            Arc::new(CaptureEvents::default()),
        )
        .await
        .expect("a supervisor run past its web deadline still completes");

    let starts = fetch.call_times.lock().unwrap();
    assert!(!starts.is_empty(), "the researchers must have fetched");
    // The deadline is fixed when the researchers start, after `started`, so
    // `started + 1 s` is an upper bound only with slack for the planning
    // step; 400 ms covers it while staying under one 1.5 s fetch.
    let bound = started + std::time::Duration::from_millis(1400);
    assert!(
        starts.iter().all(|t| *t <= bound),
        "no fetch may start after the run's web deadline; starts at {:?}",
        starts
            .iter()
            .map(|t| t.saturating_duration_since(started))
            .collect::<Vec<_>>()
    );
}

/// A summarizer that never finishes a page, so only the deadline ends it.
struct SlowSummarizer;

#[async_trait::async_trait]
impl codemason_research::PageSummarizer for SlowSummarizer {
    async fn summarize_page(
        &self,
        url: &str,
        _body: &str,
    ) -> anyhow::Result<codemason_research::PageSummary> {
        std::future::pending::<()>().await;
        Ok(codemason_research::PageSummary {
            url: url.to_string(),
            summary: "summary".into(),
            summarized_at: chrono::Utc::now(),
        })
    }
}

/// A page fetched and captured before the deadline is kept with its full
/// body when the deadline interrupts its summary, rather than lost with the
/// cancelled enrichment.
#[tokio::test]
async fn test_captured_page_survives_a_summary_cut_by_the_deadline() {
    let search = Arc::new(CountingSearch {
        hits: vec![hit("https://fast-one.example")],
        delay: std::time::Duration::ZERO,
        call_times: Mutex::new(Vec::new()),
    });
    let deadline = Instant::now() + FAST_PAGE_DEADLINE;
    let web = WebGatherer::new(
        search,
        Arc::new(MixedFetch {
            fast: vec!["https://fast-one.example".to_string()],
        }),
    )
    .with_summarizer(Arc::new(SlowSummarizer))
    .with_phase_deadline(Some(deadline));

    let started = Instant::now();
    let result = web
        .gather_with_observer("Rust async runtime", 5, None)
        .await
        .expect("a deadline-truncated gather returns what it captured");

    assert!(
        started.elapsed() < FAST_PAGE_BOUND,
        "the pass must end at the deadline, took {:?}",
        started.elapsed()
    );
    let urls: Vec<&str> = result.sources.iter().map(|s| s.path_or_url()).collect();
    assert_eq!(
        urls,
        ["https://fast-one.example"],
        "the captured page must be kept though its summary was cut off"
    );
}

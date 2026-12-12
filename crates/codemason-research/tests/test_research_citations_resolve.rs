//! R-54: every `[#N]` in a written report names the source it was cited for.
//!
//! R-04 (indices going stale after gap-fill and the synthesis cap) and R-07
//! (body files colliding across gather passes) are tested one at a time.
//! This runs a whole tiered session with both a gap-fill pass and a
//! synthesis cap. Each fetched page carries a unique marker, and the fake
//! model cites every source it is shown by that marker, so a citation that
//! points at the wrong source is visible in the report.

use std::collections::HashMap;
use std::sync::{Arc, Mutex};

use async_trait::async_trait;
use codemason_research::{
    InputConfig, LlmAnalysisEngine, LocalConfig, NoopObserver, ResearchManager, ResearchSession,
    SessionConfig, WebConfig, WebFetchTool, WebFetchedPage, WebGatherer, WebSearchHit,
    WebSearchTool,
};
use regex::Regex;

#[path = "mock_llm.rs"]
mod mock_llm;
use mock_llm::MockLlm;

/// Search whose hits echo the query, so relevance keeps them, with URLs
/// unique to the query, so a gap-fill search finds new pages.
struct Search;

#[async_trait]
impl WebSearchTool for Search {
    async fn search(&self, query: &str, _max: usize) -> anyhow::Result<Vec<WebSearchHit>> {
        let slug: String = query
            .chars()
            .filter(char::is_ascii_alphanumeric)
            .take(40)
            .collect();
        Ok((0..4)
            .map(|i| WebSearchHit {
                url: format!("https://example.com/{slug}/{i}"),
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

/// Fetch that puts a marker unique to the URL into each page body.
#[derive(Default)]
struct MarkedFetch {
    markers: Mutex<HashMap<String, String>>,
}

impl MarkedFetch {
    fn marker(&self, url: &str) -> String {
        let mut markers = self.markers.lock().unwrap();
        let next = format!("MARKER{:03}", markers.len() + 1);
        markers.entry(url.to_string()).or_insert(next).clone()
    }
}

#[async_trait]
impl WebFetchTool for MarkedFetch {
    async fn fetch(&self, url: &str) -> anyhow::Result<WebFetchedPage> {
        let marker = self.marker(url);
        Ok(WebFetchedPage {
            published_at: None,
            url: url.into(),
            title: format!("Rust async runtime guide {marker}"),
            body: Arc::from(format!(
                "{marker} Rust async runtimes schedule tasks cooperatively. {}",
                "Executors poll futures until they are ready. ".repeat(20)
            )),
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

/// The fake model: for a synthesis prompt, one finding per source shown,
/// naming the source's marker and citing it by the index the prompt gave it.
fn respond(prompt: &str) -> String {
    let block = Regex::new(r"(?s)#### Source \[#(\d+)\].*?(MARKER\d{3})").unwrap();
    let cited: Vec<(String, String)> = block
        .captures_iter(prompt)
        .map(|c| (c[1].to_string(), c[2].to_string()))
        .collect();
    if cited.is_empty() {
        return String::new();
    }
    let findings = cited
        .iter()
        .enumerate()
        .map(|(i, (n, marker))| format!("{}. Claim about {marker} [#{n}].", i + 1))
        .collect::<Vec<_>>()
        .join("\n");
    format!("## Summary\n\nRust async runtimes differ.\n\n## Findings\n\n{findings}\n")
}

#[tokio::test]
async fn test_research_citations_resolve_after_gap_fill_and_cap() {
    let tmp = crate::test_temp_dir().unwrap();
    let root = tmp.path().join("research");
    tokio::fs::create_dir_all(&root).await.unwrap();
    let fetch = Arc::new(MarkedFetch::default());
    let mock = MockLlm::new().with_responder(respond);
    let session = ResearchSession::new(
        ResearchManager::new(&root),
        Some(WebGatherer::new(Arc::new(Search), fetch.clone())),
        None,
        Arc::new(LlmAnalysisEngine::new(mock.registry(), "mock", "m")),
    );
    let mut config = SessionConfig {
        input: InputConfig {
            topic: "Rust async runtimes".into(),
            ..InputConfig::default()
        },
        web: WebConfig {
            max_web_results: 4,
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
    config.analysis.max_synthesis_sources = Some(3);
    config.engine.tier = codemason_research::Tier::Full;

    let outcome = session
        .run("cites", "Cites", &config, Arc::new(NoopObserver))
        .await
        .expect("run");
    let report = std::fs::read_dir(root.join("cites"))
        .unwrap()
        .filter_map(Result::ok)
        .find(|e| e.file_name().to_string_lossy().starts_with("RESEARCH-"))
        .map(|e| std::fs::read_to_string(e.path()).unwrap())
        .unwrap();
    // The References Index row for each `[#N]`: which marker its page held.
    let row = Regex::new(r"(?m)^\| (\d+) \| web \|.*?(MARKER\d{3})").unwrap();
    let index: HashMap<String, String> = row
        .captures_iter(&report)
        .map(|c| (c[1].to_string(), c[2].to_string()))
        .collect();
    let claim = Regex::new(r"Claim about (MARKER\d{3}) \[#(\d+)\]").unwrap();
    let claims: Vec<(String, String)> = claim
        .captures_iter(&report)
        .map(|c| (c[1].to_string(), c[2].to_string()))
        .collect();

    // The cap kept 3 of the first pass's 4 pages; gap-fill then added new
    // ones after them, so the report cites both passes.
    let fetched = fetch.markers.lock().unwrap().len();
    assert!(fetched > 4, "gap-fill fetched new pages ({fetched})");
    assert_eq!(outcome.sources.len(), index.len(), "{report}");
    assert!(index.len() > 3, "gap-fill sources were kept: {index:?}");
    assert_eq!(
        claims.len(),
        index.len(),
        "one claim per source: {claims:?}"
    );
    for (marker, n) in &claims {
        assert_eq!(
            index.get(n),
            Some(marker),
            "[#{n}] was cited for {marker}, but the References Index row {n} is {:?}",
            index.get(n)
        );
    }
}

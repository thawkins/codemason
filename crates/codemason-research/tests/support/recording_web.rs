//! A recording web backend and run harness for tests that check what a
//! research run searched, fetched and counted.
//!
//! Each search answers [`HITS_PER_QUERY`] hits whose URL path starts with the
//! query's slug (`alpha widgets` -> `/alpha-widgets/0`), so a test can tell
//! which pass fetched a page from its URL alone. Every page is undated, so a
//! run with `--age` excludes each one it fetches.
//!
//! Included with `#[path = "support/recording_web.rs"] mod recording_web;`;
//! `#![allow(dead_code)]` silences the helpers a given test file leaves unused.

#![allow(dead_code)]

use std::sync::{Arc, Mutex};

use async_trait::async_trait;
use codemason_research::{
    InputConfig, LocalConfig, NoopAnalysisEngine, ResearchManager, ResearchSession, RunOutcome,
    SessionConfig, SessionEvent, SessionObserver, Tier, WebConfig, WebFetchTool, WebFetchedPage,
    WebGatherer, WebSearchHit, WebSearchTool,
};

/// Hits the search returns per query: more than any pass may keep.
pub const HITS_PER_QUERY: usize = 10;

/// The URL path segment for `query`: `alpha widgets` -> `alpha-widgets`.
pub fn slug(query: &str) -> String {
    query.replace(' ', "-")
}

/// Records every query searched; answers each with [`HITS_PER_QUERY`] hits.
#[derive(Default)]
struct Search(Mutex<Vec<String>>);

#[async_trait]
impl WebSearchTool for Search {
    async fn search(&self, query: &str, _max: usize) -> anyhow::Result<Vec<WebSearchHit>> {
        self.0.lock().unwrap().push(query.to_string());
        Ok((0..HITS_PER_QUERY)
            .map(|i| WebSearchHit {
                url: format!("https://example.com/{}/{i}", slug(query)),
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

/// Records every URL fetched; every page is undated.
#[derive(Default)]
struct Fetch(Mutex<Vec<String>>);

#[async_trait]
impl WebFetchTool for Fetch {
    async fn fetch(&self, url: &str) -> anyhow::Result<WebFetchedPage> {
        self.0.lock().unwrap().push(url.to_string());
        Ok(WebFetchedPage {
            published_at: None,
            url: url.into(),
            title: "Widgets and gadgets guide".into(),
            body: Arc::from("Widgets, gadgets and gizmos are compared here. ".repeat(20)),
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

/// Records every step status the run reported, as `(step, status)`.
#[derive(Default)]
struct Steps(Mutex<Vec<(String, String)>>);

impl SessionObserver for Steps {
    fn on_event(&self, event: SessionEvent) {
        if let SessionEvent::RunStep { step, status, .. } = event {
            self.0.lock().unwrap().push((step, status));
        }
    }
}

/// What one run did.
pub struct Ran {
    /// Every query searched, in order.
    pub searched: Vec<String>,
    /// Every URL fetched, in order.
    pub fetched: Vec<String>,
    /// Every `(step, status)` the run reported.
    pub steps: Vec<(String, String)>,
    /// The run's outcome.
    pub outcome: RunOutcome,
}

impl Ran {
    /// The statuses reported for `step`, in order.
    pub fn statuses(&self, step: &str) -> Vec<String> {
        self.steps
            .iter()
            .filter(|(s, _)| s == step)
            .map(|(_, status)| status.clone())
            .collect()
    }

    /// The fetched URLs that came from a search of exactly `query`, with or
    /// without the `after:` date hint `--age` appends.
    pub fn fetches_for(&self, query: &str) -> usize {
        let prefix = format!("https://example.com/{}", slug(query));
        self.fetched
            .iter()
            .filter(|url| {
                url.strip_prefix(&prefix)
                    .is_some_and(|rest| rest.starts_with('/') || rest.starts_with("-after:"))
            })
            .count()
    }
}

/// Run `tier` over `topic` with a web budget of 3 and no local sources,
/// after `tweak` adjusts the configuration.
pub async fn run(topic: &str, tier: Tier, tweak: impl FnOnce(&mut SessionConfig)) -> Ran {
    let tmp = crate::test_temp_dir().unwrap();
    let root = tmp.path().join("research");
    tokio::fs::create_dir_all(&root).await.unwrap();
    let search = Arc::new(Search::default());
    let fetch = Arc::new(Fetch::default());
    let session = ResearchSession::new(
        ResearchManager::new(&root),
        Some(WebGatherer::new(search.clone(), fetch.clone())),
        None,
        Arc::new(NoopAnalysisEngine),
    );
    let mut config = SessionConfig {
        input: InputConfig {
            topic: topic.into(),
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
    tweak(&mut config);
    let steps = Arc::new(Steps::default());
    let outcome = session
        .run("recorded", "Recorded", &config, steps.clone())
        .await
        .expect("run");
    Ran {
        searched: search.0.lock().unwrap().clone(),
        fetched: fetch.0.lock().unwrap().clone(),
        steps: steps.0.lock().unwrap().clone(),
        outcome,
    }
}

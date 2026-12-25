//! A recording web backend and run harness for tests that check what a
//! research run searched, fetched and counted.
//!
//! Each search answers [`HITS_PER_QUERY`] hits whose URL path starts with the
//! query's slug (`alpha widgets` -> `/alpha-widgets/0`), so a test can tell
//! which pass fetched a page from its URL alone. Every page is undated, so a
//! run with `--age` excludes each one it fetches, unless the test dates them
//! through [`Setup::published_at`].
//!
//! Included with `#[path = "support/recording_web.rs"] mod recording_web;`;
//! `#![allow(dead_code)]` silences the helpers a given test file leaves unused.

#![allow(dead_code)]

use std::sync::{Arc, Mutex};

use async_trait::async_trait;
use chrono::{DateTime, Utc};
use codemason_research::{
    InputConfig, LocalConfig, NoopAnalysisEngine, QueryDecomposer, ResearchManager,
    ResearchSession, RunOutcome, SessionConfig, SessionEvent, SessionObserver, Tier, WebConfig,
    WebFetchTool, WebFetchedPage, WebGatherer, WebSearchHit, WebSearchTool,
};

/// Hits the search returns per query: more than any pass may keep.
pub const HITS_PER_QUERY: usize = 10;

/// The URL path segment for `query`: `alpha widgets` -> `alpha-widgets`.
pub fn slug(query: &str) -> String {
    query.replace(' ', "-")
}

/// Records every query searched; answers each with [`HITS_PER_QUERY`] hits, or
/// with no more than it is asked for when the second field is set.
#[derive(Default)]
struct Search(Mutex<Vec<String>>, bool);

#[async_trait]
impl WebSearchTool for Search {
    async fn search(&self, query: &str, max: usize) -> anyhow::Result<Vec<WebSearchHit>> {
        self.0.lock().unwrap().push(query.to_string());
        let hits = if self.1 {
            HITS_PER_QUERY.min(max)
        } else {
            HITS_PER_QUERY
        };
        Ok((0..hits)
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

/// Records every URL fetched; every page carries the same publication date.
#[derive(Default)]
struct Fetch(Mutex<Vec<String>>, Option<DateTime<Utc>>);

#[async_trait]
impl WebFetchTool for Fetch {
    async fn fetch(&self, url: &str) -> anyhow::Result<WebFetchedPage> {
        self.0.lock().unwrap().push(url.to_string());
        Ok(WebFetchedPage {
            published_at: self.1,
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

/// Splits any topic into `0` numbered queries, honouring the run's query cap
/// as the adapter's decomposers do.
struct Numbered(usize, Option<usize>);

#[async_trait]
impl QueryDecomposer for Numbered {
    async fn decompose(&self, _topic: &str) -> anyhow::Result<Vec<String>> {
        let count = self.1.map_or(self.0, |cap| self.0.min(cap));
        Ok((0..count).map(|i| format!("angle {i}")).collect())
    }

    fn query_limit(&self) -> Option<usize> {
        self.1
    }
}

/// What the recording backend and session do beyond the configuration.
#[derive(Default)]
pub struct Setup {
    /// Split the topic into this many queries; `None` searches the topic.
    pub queries: Option<usize>,
    /// The publication date of every page.
    pub published_at: Option<DateTime<Utc>>,
    /// The start time the run counts `--age` back from.
    pub now: Option<DateTime<Utc>>,
}

/// Records every step status the run reported, as `(step, status)`, and the
/// iterations an iterative run completed.
#[derive(Default)]
struct Steps(Mutex<Vec<(String, String)>>, Mutex<usize>);

impl SessionObserver for Steps {
    fn on_event(&self, event: SessionEvent) {
        match event {
            SessionEvent::RunStep { step, status, .. } => {
                self.0.lock().unwrap().push((step, status));
            }
            SessionEvent::IterationCompleted { .. } => *self.1.lock().unwrap() += 1,
            _ => {}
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
    /// Iterations the iterative engine completed.
    pub iterations: usize,
    /// The item's topic as read back from disk after the run.
    pub stored_topic: String,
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
    drive(config, Setup::default(), Arc::default()).await
}

/// Run `config` exactly as given, over a search backend that returns no more
/// hits than it is asked for.
pub async fn run_config(config: SessionConfig, setup: Setup) -> Ran {
    drive(config, setup, Arc::new(Search(Mutex::default(), true))).await
}

async fn drive(config: SessionConfig, setup: Setup, search: Arc<Search>) -> Ran {
    let tmp = crate::test_temp_dir().unwrap();
    let root = tmp.path().join("research");
    tokio::fs::create_dir_all(&root).await.unwrap();
    let fetch = Arc::new(Fetch(Mutex::default(), setup.published_at));
    let mut web = WebGatherer::new(search.clone(), fetch.clone());
    if let Some(queries) = setup.queries {
        let cap = (config.web.max_queries > 0).then_some(config.web.max_queries);
        web = web.with_decomposer(Arc::new(Numbered(queries, cap)));
    }
    let mut session = ResearchSession::new(
        ResearchManager::new(&root),
        Some(web),
        None,
        Arc::new(NoopAnalysisEngine),
    );
    if let Some(now) = setup.now {
        session = session.with_run_start(now);
    }
    let steps = Arc::new(Steps::default());
    let outcome = session
        .run("recorded", "Recorded", &config, steps.clone())
        .await
        .expect("run");
    let stored_topic = ResearchManager::new(&root)
        .show("recorded")
        .await
        .expect("item")
        .topic;
    Ran {
        searched: search.0.lock().unwrap().clone(),
        fetched: fetch.0.lock().unwrap().clone(),
        steps: steps.0.lock().unwrap().clone(),
        iterations: *steps.1.lock().unwrap(),
        outcome,
        stored_topic,
    }
}

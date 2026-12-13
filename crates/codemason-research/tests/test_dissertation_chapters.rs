//! Dissertation chapter partitioning in a run (FR-013).
//!
//! `--chapter-count N` reaches the run configuration, the dissertation tier's
//! `chapter_partition` step runs (it used to be skipped as a stub), and every
//! chapter's queries are searched. The other tiers search no chapter queries.
//! The chapter pass shares the run's `--max-search-calls` pool, fetches no
//! more pages than it may keep, and records its exclusions and the queries as
//! actually searched.

use std::sync::{Arc, Mutex};

use async_trait::async_trait;
use codemason_research::source_age::AgeSpan;
use codemason_research::{
    InputConfig, LocalConfig, NoopAnalysisEngine, ResearchCliCommand, ResearchManager,
    ResearchRunRequest, ResearchSession, RunOutcome, SessionConfig, SessionEvent, SessionObserver,
    Tier, WebConfig, WebFetchTool, WebFetchedPage, WebGatherer, WebSearchHit, WebSearchTool,
    build_session_config,
};

/// The topic splits into three segments, one chapter each.
const TOPIC: &str = "alpha widgets; beta gadgets; gamma gizmos";
const CHAPTER_QUERIES: [&str; 3] = ["alpha widgets", "beta gadgets", "gamma gizmos"];
/// Hits the search returns per query: more than the chapter pass may keep.
const HITS_PER_QUERY: usize = 10;

/// The URL path segment for `query`: `alpha widgets` -> `alpha-widgets`.
fn slug(query: &str) -> String {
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

/// Records every URL fetched.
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

/// Records the statuses the run reported for `chapter_partition`.
#[derive(Default)]
struct PartitionStatus(Mutex<Vec<String>>);

impl SessionObserver for PartitionStatus {
    fn on_event(&self, event: SessionEvent) {
        if let SessionEvent::RunStep { step, status, .. } = event
            && step == "chapter_partition"
        {
            self.0.lock().unwrap().push(status);
        }
    }
}

/// What one run did.
struct Ran {
    searched: Vec<String>,
    fetched: Vec<String>,
    statuses: Vec<String>,
    outcome: RunOutcome,
}

impl Ran {
    /// The fetched URLs that came from a chapter query's hits.
    fn chapter_fetches(&self) -> usize {
        self.fetched
            .iter()
            .filter(|url| {
                CHAPTER_QUERIES.iter().any(|q| {
                    // `--age` searches `alpha widgets after:...`, whose
                    // slug continues with `-after:`; the main pass's
                    // queries continue with `;` or other words.
                    let prefix = format!("https://example.com/{}", slug(q));
                    url.strip_prefix(&prefix)
                        .is_some_and(|rest| rest.starts_with('/') || rest.starts_with("-after:"))
                })
            })
            .count()
    }
}

/// Run `tier` over [`TOPIC`] with three chapters, after `tweak` adjusts the
/// configuration.
async fn run(tier: Tier, tweak: impl FnOnce(&mut SessionConfig)) -> Ran {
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
            topic: TOPIC.into(),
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
    config.engine.chapter_count = 3;
    tweak(&mut config);
    let status = Arc::new(PartitionStatus::default());
    let outcome = session
        .run("chapters", "Chapters", &config, status.clone())
        .await
        .expect("run");
    Ran {
        searched: search.0.lock().unwrap().clone(),
        fetched: fetch.0.lock().unwrap().clone(),
        statuses: status.0.lock().unwrap().clone(),
        outcome,
    }
}

#[test]
fn test_dissertation_chapters_flag_reaches_run_config() {
    let cmd = ResearchCliCommand::parse("create d --tier dissertation --chapter-count 7 topic");
    let ResearchCliCommand::Create { chapter_count, .. } = cmd else {
        panic!("expected a create command, got {cmd:?}");
    };
    assert_eq!(chapter_count, Some(7));

    let req = ResearchRunRequest {
        chapter_count: Some(7),
        ..ResearchRunRequest::new("d", "topic")
    };
    assert_eq!(build_session_config(&req, None).engine.chapter_count, 7);
    let default = build_session_config(&ResearchRunRequest::new("d", "topic"), None);
    assert_eq!(
        default.engine.chapter_count,
        codemason_research::chapter::DEFAULT_CHAPTER_COUNT
    );
}

#[test]
fn test_dissertation_chapters_flag_rejects_non_integer() {
    let cmd = ResearchCliCommand::parse("create d --chapter-count many topic");
    assert!(
        matches!(&cmd, ResearchCliCommand::Invalid(msg) if msg.contains("--chapter-count")),
        "got {cmd:?}"
    );
}

#[tokio::test]
async fn test_dissertation_chapters_partition_runs_and_searches_each_chapter() {
    let ran = run(Tier::Dissertation, |_| {}).await;
    assert_eq!(ran.statuses.last().map(String::as_str), Some("completed"));
    for query in CHAPTER_QUERIES {
        assert!(
            ran.searched.iter().any(|q| q == query),
            "chapter query {query:?} was not searched; searched: {:?}",
            ran.searched
        );
    }
}

#[tokio::test]
async fn test_dissertation_chapters_full_tier_searches_no_chapter_queries() {
    let ran = run(Tier::Full, |_| {}).await;
    assert!(
        ran.statuses.is_empty(),
        "full tier has no chapter_partition step"
    );
    for query in CHAPTER_QUERIES {
        assert!(
            !ran.searched.iter().any(|q| q == query),
            "full tier searched chapter query {query:?}"
        );
    }
}

/// `--max-search-calls` is one pool for the whole run: with none left, the
/// chapter pass searches nothing.
#[tokio::test]
async fn test_dissertation_chapters_share_the_run_search_budget() {
    let ran = run(Tier::Dissertation, |c| c.web.max_search_calls = Some(0)).await;
    for query in CHAPTER_QUERIES {
        assert!(
            !ran.searched.iter().any(|q| q == query),
            "a zero search budget still searched chapter query {query:?}"
        );
    }
}

/// The pass fetches no more pages than the run's web budget (3), not every
/// hit of every chapter query (3 x 10).
#[tokio::test]
async fn test_dissertation_chapters_fetch_no_more_than_they_keep() {
    let ran = run(Tier::Dissertation, |_| {}).await;
    let fetches = ran.chapter_fetches();
    assert!(
        (1..=3).contains(&fetches),
        "chapter pass fetched {fetches} pages for a web budget of 3"
    );
}

/// With `--age`, every fetched page here is undated and so excluded; the
/// chapter pass's exclusions count, and its queries are recorded as
/// searched, with the `after:` date hint.
#[tokio::test]
async fn test_dissertation_chapters_record_exclusions_and_searched_queries() {
    let ran = run(Tier::Dissertation, |c| {
        c.web.max_age = Some(AgeSpan::parse("30d").expect("age span"));
    })
    .await;
    let chapter_fetches = ran.chapter_fetches();
    assert!(chapter_fetches > 0, "the chapter pass fetched nothing");
    // The main pass searches the whole topic; gap-fill's queries extend it
    // with more words and are counted (or not) by gap-fill, not here.
    let main_prefix = format!("https://example.com/{}-after:", slug(TOPIC));
    let main_fetches = ran
        .fetched
        .iter()
        .filter(|url| url.starts_with(&main_prefix))
        .count();
    assert!(
        ran.outcome.excluded_count >= main_fetches + chapter_fetches,
        "excluded {} pages; the main pass fetched {main_fetches} and the chapter \
         pass {chapter_fetches}, all undated",
        ran.outcome.excluded_count
    );
    for query in CHAPTER_QUERIES {
        assert!(
            ran.outcome
                .web_queries
                .iter()
                .any(|q| q.starts_with(query) && q.contains("after:")),
            "{query:?} not recorded as searched; recorded: {:?}",
            ran.outcome.web_queries
        );
    }
}

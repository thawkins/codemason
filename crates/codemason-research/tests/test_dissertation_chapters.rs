//! Dissertation chapter partitioning in a run (FR-013).
//!
//! `--chapter-count N` reaches the run configuration, the dissertation tier's
//! `chapter_partition` step runs (it used to be skipped as a stub), and every
//! chapter's queries are searched. The other tiers search no chapter queries.

use std::sync::{Arc, Mutex};

use async_trait::async_trait;
use codemason_research::{
    InputConfig, LocalConfig, NoopAnalysisEngine, ResearchCliCommand, ResearchManager,
    ResearchRunRequest, ResearchSession, SessionConfig, SessionEvent, SessionObserver, Tier,
    WebConfig, WebFetchTool, WebFetchedPage, WebGatherer, WebSearchHit, WebSearchTool,
    build_session_config,
};

/// The topic splits into three segments, one chapter each.
const TOPIC: &str = "alpha widgets; beta gadgets; gamma gizmos";
const CHAPTER_QUERIES: [&str; 3] = ["alpha widgets", "beta gadgets", "gamma gizmos"];

/// Records every query searched.
#[derive(Default)]
struct Search(Mutex<Vec<String>>);

#[async_trait]
impl WebSearchTool for Search {
    async fn search(&self, query: &str, _max: usize) -> anyhow::Result<Vec<WebSearchHit>> {
        self.0.lock().unwrap().push(query.to_string());
        Ok(vec![WebSearchHit {
            url: format!("https://example.com/{}", query.replace(' ', "-")),
            title: format!("{query} guide"),
            snippet: format!("{query}: details."),
            matched_query: query.into(),
            search_tool: String::new(),
            search_engine: String::new(),
            author: None,
        }])
    }
}

struct Fetch;

#[async_trait]
impl WebFetchTool for Fetch {
    async fn fetch(&self, url: &str) -> anyhow::Result<WebFetchedPage> {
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

/// Run `tier` over [`TOPIC`] with three chapters; return the searched
/// queries and the `chapter_partition` statuses.
async fn run(tier: Tier) -> (Vec<String>, Vec<String>) {
    let tmp = crate::test_temp_dir().unwrap();
    let root = tmp.path().join("research");
    tokio::fs::create_dir_all(&root).await.unwrap();
    let search = Arc::new(Search::default());
    let session = ResearchSession::new(
        ResearchManager::new(&root),
        Some(WebGatherer::new(search.clone(), Arc::new(Fetch))),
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
    let status = Arc::new(PartitionStatus::default());
    session
        .run("chapters", "Chapters", &config, status.clone())
        .await
        .expect("run");
    let searched = search.0.lock().unwrap().clone();
    let statuses = status.0.lock().unwrap().clone();
    (searched, statuses)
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
    let (searched, statuses) = run(Tier::Dissertation).await;
    assert_eq!(statuses.last().map(String::as_str), Some("completed"));
    for query in CHAPTER_QUERIES {
        assert!(
            searched.iter().any(|q| q == query),
            "chapter query {query:?} was not searched; searched: {searched:?}"
        );
    }
}

#[tokio::test]
async fn test_dissertation_chapters_full_tier_searches_no_chapter_queries() {
    let (searched, statuses) = run(Tier::Full).await;
    assert!(
        statuses.is_empty(),
        "full tier has no chapter_partition step"
    );
    for query in CHAPTER_QUERIES {
        assert!(
            !searched.iter().any(|q| q == query),
            "full tier searched chapter query {query:?}"
        );
    }
}

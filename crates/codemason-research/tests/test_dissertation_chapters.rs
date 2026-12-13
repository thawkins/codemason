//! Dissertation chapter partitioning in a run (FR-013).
//!
//! `--chapter-count N` reaches the run configuration, the dissertation tier's
//! `chapter_partition` step runs (it used to be skipped as a stub), and every
//! chapter's queries are searched. The other tiers search no chapter queries.
//! The chapter pass shares the run's `--max-search-calls` pool, fetches no
//! more pages than it may keep, and records its exclusions and the queries as
//! actually searched.

#[path = "support/recording_web.rs"]
mod recording_web;

use codemason_research::source_age::AgeSpan;
use codemason_research::{ResearchCliCommand, ResearchRunRequest, Tier, build_session_config};
use recording_web::{Ran, run};

/// The topic splits into three segments, one chapter each.
const TOPIC: &str = "alpha widgets; beta gadgets; gamma gizmos";
const CHAPTER_QUERIES: [&str; 3] = ["alpha widgets", "beta gadgets", "gamma gizmos"];

/// Run `tier` over [`TOPIC`] with three chapters.
async fn run_chapters(
    tier: Tier,
    tweak: impl FnOnce(&mut codemason_research::SessionConfig),
) -> Ran {
    run(TOPIC, tier, |c| {
        c.engine.chapter_count = 3;
        tweak(c);
    })
    .await
}

/// The pages the chapter pass fetched.
fn chapter_fetches(ran: &Ran) -> usize {
    CHAPTER_QUERIES.iter().map(|q| ran.fetches_for(q)).sum()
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
    let ran = run_chapters(Tier::Dissertation, |_| {}).await;
    assert_eq!(
        ran.statuses("chapter_partition").last().map(String::as_str),
        Some("completed")
    );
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
    let ran = run_chapters(Tier::Full, |_| {}).await;
    assert!(
        ran.statuses("chapter_partition").is_empty(),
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
    let ran = run_chapters(Tier::Dissertation, |c| c.web.max_search_calls = Some(0)).await;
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
    let ran = run_chapters(Tier::Dissertation, |_| {}).await;
    let fetches = chapter_fetches(&ran);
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
    let ran = run_chapters(Tier::Dissertation, |c| {
        c.web.max_age = Some(AgeSpan::parse("30d").expect("age span"));
    })
    .await;
    let chapter_fetches = chapter_fetches(&ran);
    assert!(chapter_fetches > 0, "the chapter pass fetched nothing");
    // The main pass searches the whole topic; gap-fill's queries extend it
    // with more words and are checked in `test_gap_fill_limits`.
    let main_fetches = ran.fetches_for(TOPIC);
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

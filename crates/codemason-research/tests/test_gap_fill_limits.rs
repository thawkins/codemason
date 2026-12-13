//! The gap-fill pass keeps to the run's limits.
//!
//! Gap-fill searches follow-up queries after the corpus critic. It used to
//! attach no search budget, so `--max-search-calls` did not bound it. It
//! also fetched every hit of every query before keeping at most its budget,
//! and it dropped its exclusion count from the run's total.

#[path = "support/recording_web.rs"]
mod recording_web;

use codemason_research::Tier;
use codemason_research::source_age::AgeSpan;
use recording_web::{Ran, run};

const TOPIC: &str = "rust async runtimes";

/// The pages gap-fill fetched: everything the main pass did not (a full-tier
/// run has no other web pass).
fn gap_fetches(ran: &Ran) -> usize {
    ran.fetched.len() - ran.fetches_for(TOPIC)
}

/// Guard for the tests below: in this setup gap-fill does run and search.
#[tokio::test]
async fn test_gap_fill_limits_gap_fill_runs_in_this_setup() {
    let ran = run(TOPIC, Tier::Full, |_| {}).await;
    assert_eq!(
        ran.statuses("gap_fetch").last().map(String::as_str),
        Some("completed")
    );
    assert!(
        gap_fetches(&ran) > 0,
        "gap-fill fetched nothing: {:?}",
        ran.fetched
    );
}

/// With `--max-search-calls 0`, no pass of the run searches, gap-fill
/// included.
#[tokio::test]
async fn test_gap_fill_limits_share_the_run_search_budget() {
    let ran = run(TOPIC, Tier::Full, |c| c.web.max_search_calls = Some(0)).await;
    assert!(
        ran.searched.is_empty(),
        "a zero search budget still searched: {:?}",
        ran.searched
    );
}

/// Gap-fill keeps at most its budget (3 here) of new pages, so it fetches
/// no more than that rather than every hit (10 per query).
#[tokio::test]
async fn test_gap_fill_limits_fetch_no_more_than_they_keep() {
    let ran = run(TOPIC, Tier::Full, |_| {}).await;
    let fetches = gap_fetches(&ran);
    assert!(
        (1..=3).contains(&fetches),
        "gap-fill fetched {fetches} pages for a budget of 3"
    );
}

/// With `--age` every page here is undated and so excluded; gap-fill's
/// exclusions count toward the run's total.
#[tokio::test]
async fn test_gap_fill_limits_count_exclusions() {
    let ran = run(TOPIC, Tier::Full, |c| {
        c.web.max_age = Some(AgeSpan::parse("30d").expect("age span"));
    })
    .await;
    assert!(gap_fetches(&ran) > 0, "gap-fill fetched nothing");
    assert!(
        ran.outcome.excluded_count >= ran.fetched.len(),
        "excluded {} of {} undated pages fetched: {:?}",
        ran.outcome.excluded_count,
        ran.fetched.len(),
        ran.fetched
    );
}

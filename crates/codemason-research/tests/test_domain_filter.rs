//! Tests for the site filter (`--site`, `--exclude-site`, `--prefer-sites`):
//! the matching rules of [`codemason_research::DomainFilter`], its effect on
//! [`codemason_research::WebGatherer`], and the `create` flag parsing.

use std::sync::{Arc, Mutex};

use anyhow::Result;
use async_trait::async_trait;
use codemason_research::cli::ResearchCliCommand;
use codemason_research::domain_filter::{normalise_site, split_site_list};
use codemason_research::{
    DomainDecision, DomainFilter, WebFetchTool, WebFetchedPage, WebGatherer, WebSearchHit,
    WebSearchTool,
};

const TOPIC: &str = "rust async runtime";

#[test]
fn test_domain_filter_empty_admits_everything() {
    let filter = DomainFilter::default();
    assert!(filter.is_empty());
    assert_eq!(
        filter.decide("https://any.example/x"),
        DomainDecision::Allowed
    );
    assert_eq!(filter.query_hint("q"), "q");
}

#[test]
fn test_domain_filter_matches_subdomains_on_label_boundary() {
    let filter = DomainFilter::new(["example.com"], Vec::<String>::new(), false);
    assert_eq!(
        filter.decide("https://example.com/a"),
        DomainDecision::Allowed
    );
    assert_eq!(
        filter.decide("https://docs.example.com/a"),
        DomainDecision::Allowed
    );
    assert_eq!(
        filter.decide("https://www.example.com/a"),
        DomainDecision::Allowed
    );
    assert_eq!(
        filter.decide("https://badexample.com/a"),
        DomainDecision::Rejected
    );
    assert_eq!(filter.decide("not a url"), DomainDecision::Rejected);
}

#[test]
fn test_domain_filter_exclusion_wins_over_inclusion() {
    let filter = DomainFilter::new(["example.com"], ["ads.example.com"], false);
    assert_eq!(
        filter.decide("https://ads.example.com/x"),
        DomainDecision::Rejected
    );
    assert_eq!(
        filter.decide("https://example.com/x"),
        DomainDecision::Allowed
    );
}

#[test]
fn test_domain_filter_exclude_only_keeps_other_sites() {
    let filter = DomainFilter::new(Vec::<String>::new(), ["spam.net"], false);
    assert_eq!(
        filter.decide("https://spam.net/x"),
        DomainDecision::Rejected
    );
    assert_eq!(filter.decide("https://good.org/x"), DomainDecision::Allowed);
    assert_eq!(filter.decide("not a url"), DomainDecision::Allowed);
    assert_eq!(filter.query_hint("q"), "q", "exclude-only adds no hint");
}

#[test]
fn test_domain_filter_prefer_mode_marks_included_sites() {
    let filter = DomainFilter::new(["rust-lang.org"], Vec::<String>::new(), true);
    assert_eq!(
        filter.decide("https://blog.rust-lang.org/x"),
        DomainDecision::Preferred
    );
    assert_eq!(
        filter.decide("https://other.org/x"),
        DomainDecision::Allowed
    );
    assert_eq!(filter.query_hint("q"), "q", "prefer mode adds no hint");
}

#[test]
fn test_domain_filter_query_hint_single_and_multiple() {
    let one = DomainFilter::new(["a.com"], Vec::<String>::new(), false);
    assert_eq!(one.query_hint("rust async"), "rust async site:a.com");
    assert_eq!(
        one.query_hint("rust async site:a.com"),
        "rust async site:a.com",
        "an existing hint is not duplicated"
    );
    let two = DomainFilter::new(["a.com", "b.org"], Vec::<String>::new(), false);
    assert_eq!(two.query_hint("q"), "q (site:a.com OR site:b.org)");
}

#[test]
fn test_domain_filter_normalises_entries() {
    assert_eq!(
        normalise_site("https://WWW.Example.com/path?q=1"),
        Some("example.com".into())
    );
    assert_eq!(normalise_site("Docs.RS/crate"), Some("docs.rs".into()));
    assert_eq!(normalise_site("*.example.org"), Some("example.org".into()));
    assert_eq!(
        normalise_site("example.com:8080"),
        Some("example.com".into())
    );
    assert_eq!(normalise_site("   "), None);
    assert_eq!(
        split_site_list("a.com, b.org  c.net"),
        ["a.com", "b.org", "c.net"]
    );
    let filter = DomainFilter::new(["a.com", "A.com", "www.a.com"], Vec::<String>::new(), false);
    assert_eq!(filter.include, ["a.com"], "duplicates collapse");
}

#[test]
fn test_domain_filter_create_flags_parse() {
    let cmd = ResearchCliCommand::parse(
        "create sites rust async --site a.com,b.org --site c.net \
         --exclude-site spam.net --prefer-sites",
    );
    let ResearchCliCommand::Create {
        topic,
        domain_filter,
        ..
    } = cmd
    else {
        panic!("expected create, got {cmd:?}");
    };
    assert_eq!(topic, "rust async");
    assert_eq!(domain_filter.include, ["a.com", "b.org", "c.net"]);
    assert_eq!(domain_filter.exclude, ["spam.net"]);
    assert!(domain_filter.prefer);
}

#[test]
fn test_domain_filter_replays_from_invocation() {
    let req = codemason_research::ResearchRunRequest::from_invocation(
        "/research create sites rust async --site a.com --exclude-site b.org",
    )
    .expect("replayable");
    assert_eq!(req.domain_filter.include, ["a.com"]);
    assert_eq!(req.domain_filter.exclude, ["b.org"]);
    let config = codemason_research::build_session_config(&req, None);
    assert_eq!(config.web.domain_filter, req.domain_filter);
}

/// A search double that records each query and returns a fixed hit list.
struct RecordingSearch {
    hits: Vec<WebSearchHit>,
    queries: Mutex<Vec<String>>,
}

#[async_trait]
impl WebSearchTool for RecordingSearch {
    async fn search(&self, query: &str, _max: usize) -> Result<Vec<WebSearchHit>> {
        if let Ok(mut q) = self.queries.lock() {
            q.push(query.to_string());
        }
        Ok(self.hits.clone())
    }
}

/// A fetch double that serves a long, on-topic body for any URL.
struct AnyFetch;

#[async_trait]
impl WebFetchTool for AnyFetch {
    async fn fetch(&self, url: &str) -> Result<WebFetchedPage> {
        Ok(WebFetchedPage {
            url: url.to_string(),
            title: format!("{TOPIC} page"),
            body: Arc::from(
                "Rust async runtime scheduling throughput improvement across engines, \
                 with a reusable executor that reduces contention in production \
                 workloads and keeps tail latency flat under sustained load. The \
                 captured page body is deliberately long enough to clear the \
                 gatherer's minimum-extractable-content guard, so a rejected page \
                 can only have been dropped by the site filter under test.",
            ),
            published_at: None,
            content_type: Some("text/html; charset=utf-8".to_string()),
            page_type: None,
            language: None,
            author: None,
        })
    }

    async fn fetch_with_limit(&self, url: &str, _max_bytes: usize) -> Result<WebFetchedPage> {
        self.fetch(url).await
    }
}

fn hit(url: &str, title: &str, snippet: &str) -> WebSearchHit {
    WebSearchHit {
        url: url.to_string(),
        title: title.to_string(),
        snippet: snippet.to_string(),
        matched_query: TOPIC.to_string(),
        search_tool: "mf_search".to_string(),
        search_engine: "langsearch".to_string(),
        author: None,
    }
}

fn on_topic(url: &str) -> WebSearchHit {
    hit(
        url,
        &format!("{TOPIC} reference"),
        &format!("{TOPIC}: scheduling throughput improvements for rust async runtime code"),
    )
}

async fn gather(hits: Vec<WebSearchHit>, filter: DomainFilter) -> (Vec<String>, Vec<String>) {
    let search = Arc::new(RecordingSearch {
        hits,
        queries: Mutex::new(Vec::new()),
    });
    let result = WebGatherer::new(search.clone(), Arc::new(AnyFetch))
        .with_domain_filter(filter)
        .gather(TOPIC, 10)
        .await
        .expect("gather should succeed");
    let mut urls: Vec<String> = result.iter().map(|s| s.path_or_url().to_string()).collect();
    urls.sort();
    let queries = search.queries.lock().map(|q| q.clone()).unwrap_or_default();
    (urls, queries)
}

#[tokio::test]
async fn test_domain_filter_restrict_keeps_only_included_sites() {
    let hits = vec![
        on_topic("https://a.com/1"),
        on_topic("https://b.org/1"),
        on_topic("https://c.net/1"),
    ];
    let (urls, queries) = gather(
        hits,
        DomainFilter::new(["a.com"], Vec::<String>::new(), false),
    )
    .await;
    assert_eq!(urls, ["https://a.com/1"]);
    assert!(
        !queries.is_empty() && queries.iter().all(|q| q.ends_with("site:a.com")),
        "every query carries the site hint: {queries:?}"
    );
}

#[tokio::test]
async fn test_domain_filter_exclude_drops_listed_sites() {
    let hits = vec![on_topic("https://a.com/1"), on_topic("https://b.org/1")];
    let (urls, queries) = gather(
        hits,
        DomainFilter::new(Vec::<String>::new(), ["b.org"], false),
    )
    .await;
    assert_eq!(urls, ["https://a.com/1"]);
    assert!(queries.iter().all(|q| !q.contains("site:")));
}

#[tokio::test]
async fn test_domain_filter_prefer_keeps_off_topic_hit_from_preferred_site() {
    // Both snippets fail the lexical pre-filter; only the preferred site's hit
    // may bypass it.
    let hits = vec![
        hit("https://pref.org/1", "Garden", "unrelated gardening notes"),
        hit("https://other.org/1", "Garden", "unrelated gardening notes"),
    ];
    let (urls, _) = gather(
        hits,
        DomainFilter::new(["pref.org"], Vec::<String>::new(), true),
    )
    .await;
    assert_eq!(urls, ["https://pref.org/1"]);
}

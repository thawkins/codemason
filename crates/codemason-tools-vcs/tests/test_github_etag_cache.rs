//! Conditional GETs: a `GitHubClient` with an [`EtagCache`] sends the ETag of
//! the last response it saw for a URL as `If-None-Match`, and a `304 Not
//! Modified` is answered from the cache. GitHub does not count a 304 against
//! the rate limit, so the Auto-fix watcher's unchanged polls stop spending it.

use std::sync::Arc;

use codemason_tools_vcs::github::{EtagCache, GitHubClient};
use serde_json::json;
use wiremock::matchers::{header, method, path};
use wiremock::{Mock, MockServer, Request, ResponseTemplate};

const PULL: &str = "/repos/acme/app/pulls/7";

/// The pull request answers 200 with ETag `"e1"`, and 304 to a request that
/// already carries that ETag.
async fn mount_pull(server: &MockServer) {
    Mock::given(method("GET"))
        .and(path(PULL))
        .and(header("if-none-match", "\"e1\""))
        .respond_with(ResponseTemplate::new(304))
        .with_priority(1)
        .mount(server)
        .await;
    Mock::given(method("GET"))
        .and(path(PULL))
        .respond_with(
            ResponseTemplate::new(200)
                .insert_header("etag", "\"e1\"")
                .set_body_json(json!({ "number": 7 })),
        )
        .with_priority(2)
        .mount(server)
        .await;
}

/// The `If-None-Match` each request the server received carried.
async fn conditions(server: &MockServer) -> Vec<Option<String>> {
    server
        .received_requests()
        .await
        .expect("recorded requests")
        .iter()
        .map(|r: &Request| {
            r.headers
                .get("if-none-match")
                .and_then(|v| v.to_str().ok())
                .map(str::to_string)
        })
        .collect()
}

#[tokio::test]
async fn test_github_etag_cache_answers_a_304_from_the_cached_body() {
    let server = MockServer::start().await;
    mount_pull(&server).await;
    let cache = Arc::new(EtagCache::default());
    let client = GitHubClient::with_base_url(server.uri(), "t".to_string())
        .with_etag_cache(Arc::clone(&cache));

    assert_eq!(
        client.get(PULL).await.expect("first"),
        json!({ "number": 7 })
    );
    assert_eq!(
        client.get(PULL).await.expect("second"),
        json!({ "number": 7 }),
        "a 304 is answered with the body of the response it validated"
    );
    assert_eq!(
        conditions(&server).await,
        [None, Some("\"e1\"".to_string())],
        "the second request is conditional on the first response's ETag"
    );
}

#[tokio::test]
async fn test_github_etag_cache_is_shared_by_clients_built_later() {
    // The watcher builds a new client per request per tick; the cache is what
    // outlives them.
    let server = MockServer::start().await;
    mount_pull(&server).await;
    let cache = Arc::new(EtagCache::default());
    let first = GitHubClient::with_base_url(server.uri(), "t".to_string())
        .with_etag_cache(Arc::clone(&cache));
    first.get(PULL).await.expect("first");
    let second = GitHubClient::with_base_url(server.uri(), "t".to_string())
        .with_etag_cache(Arc::clone(&cache));
    assert_eq!(
        second.get(PULL).await.expect("second"),
        json!({ "number": 7 })
    );
    assert_eq!(conditions(&server).await[1].as_deref(), Some("\"e1\""));
}

#[tokio::test]
async fn test_github_etag_cache_is_not_shared_across_tokens() {
    // What a token may read differs; one token's cached body must never answer
    // another token's request.
    let server = MockServer::start().await;
    mount_pull(&server).await;
    let cache = Arc::new(EtagCache::default());
    GitHubClient::with_base_url(server.uri(), "a".to_string())
        .with_etag_cache(Arc::clone(&cache))
        .get(PULL)
        .await
        .expect("token a");
    GitHubClient::with_base_url(server.uri(), "b".to_string())
        .with_etag_cache(Arc::clone(&cache))
        .get(PULL)
        .await
        .expect("token b");
    assert_eq!(conditions(&server).await, [None, None]);
}

#[tokio::test]
async fn test_github_client_without_a_cache_sends_no_condition() {
    let server = MockServer::start().await;
    mount_pull(&server).await;
    let client = GitHubClient::with_base_url(server.uri(), "t".to_string());
    client.get(PULL).await.expect("first");
    client.get(PULL).await.expect("second");
    assert_eq!(conditions(&server).await, [None, None]);
}

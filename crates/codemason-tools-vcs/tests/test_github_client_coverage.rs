//! Coverage tests for `GitHubClient` request construction, error mapping, and
//! binary/readme fetch paths, driven against a local `wiremock` server.
//!
//! These exercise the client verbs and guards that the agent-facing tools call
//! indirectly: `get_bytes`, `get_bytes_limited`, `current_user`,
//! `fetch_repo_metadata`, `fetch_root_tree`, `fetch_readme`, `detect_repo`,
//! `with_token`, `client_id`, and the shared status classifier.

use std::process::Command;
use std::sync::atomic::{AtomicUsize, Ordering};

use codemason_tools_vcs::github::GitHubClient;
use wiremock::matchers::{body_partial_json, header, method, path};
use wiremock::{Mock, MockServer, ResponseTemplate};

fn client(server: &MockServer) -> GitHubClient {
    GitHubClient::with_base_url(server.uri(), "test-token".to_string())
}

#[test]
fn test_with_token_builds_and_client_id_defaults_non_empty() {
    // `with_token` builds a default-base client; the OAuth client id resolver
    // reads `CODEMASON_GITHUB_CLIENT_ID` with a compiled fallback. Asserting the
    // fallback is non-empty covers that branch without any network access.
    let c = GitHubClient::with_token("ghp_example".to_string());
    assert!(
        !GitHubClient::client_id().is_empty(),
        "client id must never be empty"
    );
    drop(c);
}

#[tokio::test]
async fn test_get_relative_path_appends_to_base_url() {
    let server = MockServer::start().await;
    Mock::given(method("GET"))
        .and(path("/user"))
        .and(header("authorization", "Bearer test-token"))
        .respond_with(ResponseTemplate::new(200).set_body_json(serde_json::json!({"login": "me"})))
        .mount(&server)
        .await;

    let c = client(&server);
    let user = c.current_user().await.unwrap();
    assert_eq!(user["login"], "me");
}

#[tokio::test]
async fn test_get_absolute_url_used_verbatim() {
    let server = MockServer::start().await;
    let abs = format!("{}/custom/path", server.uri());
    Mock::given(method("GET"))
        .and(path("/custom/path"))
        .respond_with(ResponseTemplate::new(200).set_body_json(serde_json::json!({"ok": true})))
        .mount(&server)
        .await;

    let c = client(&server);
    let v = c.get(&abs).await.unwrap();
    assert_eq!(v["ok"], true);
}

#[tokio::test]
async fn test_check_status_rate_limited_429() {
    let server = MockServer::start().await;
    Mock::given(method("GET"))
        .and(path("/rate"))
        .respond_with(
            ResponseTemplate::new(429)
                .insert_header("x-ratelimit-remaining", "0")
                .insert_header("retry-after", "120"),
        )
        .mount(&server)
        .await;

    let c = client(&server);
    let error = c.get("/rate").await.unwrap_err();
    assert!(error.to_string().contains("rate limit"), "got: {error}");
    // The wait travels as data rather than as prose inside the message, so a
    // caller can sleep exactly as long as the forge asked instead of polling
    // back into the same refusal.
    let limited = error
        .downcast_ref::<codemason_tools_vcs::vcs_error::RateLimited>()
        .expect("a rate-limited call reports its own error type");
    assert_eq!(
        limited.retry_after(),
        Some(std::time::Duration::from_secs(120)),
        "Retry-After is carried as a duration"
    );
}

#[tokio::test]
async fn test_check_status_permission_denied_403_without_quota() {
    let server = MockServer::start().await;
    Mock::given(method("GET"))
        .and(path("/forbidden"))
        .respond_with(ResponseTemplate::new(403))
        .mount(&server)
        .await;

    let c = client(&server);
    let err = c.get("/forbidden").await.unwrap_err().to_string();
    assert!(err.contains("permission denied"), "got: {err}");
}

#[tokio::test]
async fn test_check_status_unauthorized_401() {
    let server = MockServer::start().await;
    Mock::given(method("GET"))
        .and(path("/unauth"))
        .respond_with(ResponseTemplate::new(401))
        .mount(&server)
        .await;

    let c = client(&server);
    let err = c.get("/unauth").await.unwrap_err().to_string();
    assert!(err.contains("authentication failed"), "got: {err}");
}

/// A 422 is carried as its own error type with the client's usual wording, so a
/// caller can act on the refusal (prreview FR-024) without matching message text.
#[tokio::test]
async fn test_post_422_reports_unprocessable_with_unchanged_display() {
    let server = MockServer::start().await;
    Mock::given(method("POST"))
        .and(path("/repos/acme/app/pulls/7/reviews"))
        .respond_with(
            ResponseTemplate::new(422)
                .set_body_json(serde_json::json!({"message": "Unprocessable Entity"})),
        )
        .mount(&server)
        .await;

    let c = client(&server);
    let error = c
        .post(
            "/repos/acme/app/pulls/7/reviews",
            &serde_json::json!({"event": "COMMENT"}),
        )
        .await
        .unwrap_err();
    assert!(
        codemason_tools_vcs::vcs_error::is_unprocessable(&error),
        "a 422 must downcast to Unprocessable, got: {error}"
    );
    assert!(
        error.to_string().starts_with(
            "GitHub API error 422 Unprocessable Entity for /repos/acme/app/pulls/7/reviews: "
        ),
        "the Display text is unchanged, got: {error}"
    );
}

/// A 500 is not a 422: it stays an ordinary error, so a caller does not retry
/// the request the way a review post retries its rejected inline comments.
#[tokio::test]
async fn test_post_500_is_not_unprocessable() {
    let server = MockServer::start().await;
    Mock::given(method("POST"))
        .and(path("/repos/acme/app/pulls/7/reviews"))
        .respond_with(ResponseTemplate::new(500))
        .mount(&server)
        .await;

    let c = client(&server);
    let error = c
        .post(
            "/repos/acme/app/pulls/7/reviews",
            &serde_json::json!({"event": "COMMENT"}),
        )
        .await
        .unwrap_err();
    assert!(
        !codemason_tools_vcs::vcs_error::is_unprocessable(&error),
        "a 500 is not a 422, got: {error}"
    );
}

/// GitHub answers a bodyless `GET /graphql` with the whole introspection
/// schema rather than an error, so the client must POST a query.
#[tokio::test]
async fn test_graphql_posts_the_query_and_returns_data() {
    let server = MockServer::start().await;
    Mock::given(method("POST"))
        .and(path("/graphql"))
        .and(body_partial_json(serde_json::json!({
            "query": "query($owner: String!) { repository(owner: $owner) { name } }",
            "variables": { "owner": "acme" }
        })))
        .respond_with(
            ResponseTemplate::new(200)
                .set_body_json(serde_json::json!({ "data": { "repository": { "name": "app" } } })),
        )
        .mount(&server)
        .await;

    let c = client(&server);
    let body = c
        .graphql(
            "query($owner: String!) { repository(owner: $owner) { name } }",
            &serde_json::json!({ "owner": "acme" }),
        )
        .await
        .expect("graphql");
    assert_eq!(body["data"]["repository"]["name"], "app");
}

/// GraphQL reports a query failure in an `errors` array while still answering
/// HTTP 200, so the client must surface it rather than return the body for the
/// caller to read `data` out of and find `null`.
#[tokio::test]
async fn test_graphql_errors_are_reported_not_read_as_absent_data() {
    let server = MockServer::start().await;
    Mock::given(method("POST"))
        .and(path("/graphql"))
        .respond_with(ResponseTemplate::new(200).set_body_json(serde_json::json!({
            "data": null,
            "errors": [{ "message": "Could not resolve to a Repository" }]
        })))
        .mount(&server)
        .await;

    let c = client(&server);
    let err = c
        .graphql("query { viewer { login } }", &serde_json::json!({}))
        .await
        .unwrap_err()
        .to_string();
    assert!(
        err.contains("Could not resolve to a Repository"),
        "the GraphQL error message must reach the caller: {err}"
    );
}

/// `github.com` serves GraphQL beside its REST root; GitHub Enterprise serves
/// REST under `/api/v3` and GraphQL at `/api/graphql`.
#[test]
fn test_graphql_url_follows_the_rest_root() {
    let dotcom = GitHubClient::with_base_url("https://api.github.com".to_string(), "t".to_string());
    assert_eq!(dotcom.graphql_url(), "https://api.github.com/graphql");

    let enterprise =
        GitHubClient::with_base_url("https://ghe.example/api/v3".to_string(), "t".to_string());
    assert_eq!(enterprise.graphql_url(), "https://ghe.example/api/graphql");
}

#[tokio::test]
async fn test_handle_response_generic_non_success_body() {
    let server = MockServer::start().await;
    Mock::given(method("GET"))
        .and(path("/boom"))
        .respond_with(ResponseTemplate::new(500).set_body_string("kaboom"))
        .mount(&server)
        .await;

    let c = client(&server);
    let err = c.get("/boom").await.unwrap_err().to_string();
    assert!(err.contains("500"), "got: {err}");
    assert!(err.contains("kaboom"), "got: {err}");
}

// --- get_bytes -------------------------------------------------------------

#[tokio::test]
async fn test_get_bytes_success() {
    let server = MockServer::start().await;
    Mock::given(method("GET"))
        .and(path("/raw/file"))
        .respond_with(ResponseTemplate::new(200).set_body_bytes(b"hello-bytes".to_vec()))
        .mount(&server)
        .await;

    let c = client(&server);
    let bytes = c.get_bytes("/raw/file").await.unwrap();
    assert_eq!(bytes, b"hello-bytes");
}

#[tokio::test]
async fn test_get_bytes_refuses_cross_origin() {
    let server = MockServer::start().await;
    let c = client(&server);
    let err = c
        .get_bytes("https://evil.example.com/steal")
        .await
        .unwrap_err()
        .to_string();
    assert!(err.contains("cross-origin"), "got: {err}");
}

#[tokio::test]
async fn test_get_bytes_non_success_status() {
    let server = MockServer::start().await;
    Mock::given(method("GET"))
        .and(path("/raw/missing"))
        .respond_with(ResponseTemplate::new(404).set_body_string("nope"))
        .mount(&server)
        .await;

    let c = client(&server);
    let err = c.get_bytes("/raw/missing").await.unwrap_err().to_string();
    assert!(err.contains("404"), "got: {err}");
}

// --- get_bytes_limited -----------------------------------------------------

#[tokio::test]
async fn test_get_bytes_limited_success() {
    let server = MockServer::start().await;
    Mock::given(method("GET"))
        .and(path("/limited/ok"))
        .respond_with(ResponseTemplate::new(200).set_body_bytes(b"12345".to_vec()))
        .mount(&server)
        .await;

    let c = client(&server);
    let bytes = c.get_bytes_limited("/limited/ok", 100).await.unwrap();
    assert_eq!(bytes, b"12345");
}

#[tokio::test]
async fn test_get_bytes_limited_exceeds_cap() {
    let server = MockServer::start().await;
    Mock::given(method("GET"))
        .and(path("/limited/big"))
        .respond_with(ResponseTemplate::new(200).set_body_bytes(vec![b'x'; 64]))
        .mount(&server)
        .await;

    let c = client(&server);
    let err = c
        .get_bytes_limited("/limited/big", 8)
        .await
        .unwrap_err()
        .to_string();
    assert!(err.contains("exceeded"), "got: {err}");
}

#[tokio::test]
async fn test_get_bytes_limited_follows_a_signed_redirect_without_credentials() {
    // An Actions log download answers 302 to a signed URL on object storage:
    // another origin, and one that needs no credential because the signature is
    // in the URL. The shared client refuses that hop, so the download is made as
    // a second request that must carry no credential at all (PR #198 review).
    let api = MockServer::start().await;
    let storage = MockServer::start().await;
    // Anything carrying the token is answered 401, so a credential that leaked
    // into the follow-up shows up as a failure rather than as a silent success.
    Mock::given(method("GET"))
        .and(header("authorization", "Bearer test-token"))
        .respond_with(ResponseTemplate::new(401).set_body_string("credential leaked"))
        .with_priority(1)
        .mount(&storage)
        .await;
    Mock::given(method("GET"))
        .and(path("/signed/logs"))
        .respond_with(ResponseTemplate::new(200).set_body_bytes(b"the log".to_vec()))
        .with_priority(2)
        .mount(&storage)
        .await;
    Mock::given(method("GET"))
        .and(path("/repos/acme/app/actions/jobs/7/logs"))
        .and(header("authorization", "Bearer test-token"))
        .respond_with(
            ResponseTemplate::new(302)
                .insert_header("location", format!("{}/signed/logs", storage.uri())),
        )
        .mount(&api)
        .await;

    let c = client(&api);
    let bytes = c
        .get_bytes_limited("/repos/acme/app/actions/jobs/7/logs", 1024)
        .await
        .expect("a signed redirect is followed");
    assert_eq!(bytes, b"the log");
}

#[tokio::test]
async fn test_get_bytes_limited_refuses_a_non_http_redirect() {
    let api = MockServer::start().await;
    Mock::given(method("GET"))
        .and(path("/repos/acme/app/actions/jobs/7/logs"))
        .respond_with(ResponseTemplate::new(302).insert_header("location", "file:///etc/passwd"))
        .mount(&api)
        .await;

    let c = client(&api);
    let err = c
        .get_bytes_limited("/repos/acme/app/actions/jobs/7/logs", 1024)
        .await
        .expect_err("a non-HTTP redirect target is refused")
        .to_string();
    assert!(err.contains("non-HTTP"), "got: {err}");
}

#[tokio::test]
async fn test_get_bytes_limited_refuses_cross_origin() {
    let server = MockServer::start().await;
    let c = client(&server);
    let err = c
        .get_bytes_limited("http://10.0.0.1/internal", 1024)
        .await
        .unwrap_err()
        .to_string();
    assert!(err.contains("cross-origin"), "got: {err}");
}

// --- typed repo fetches ----------------------------------------------------

#[tokio::test]
async fn test_fetch_repo_metadata_success() {
    let server = MockServer::start().await;
    Mock::given(method("GET"))
        .and(path("/repos/octocat/Hello-World"))
        .respond_with(ResponseTemplate::new(200).set_body_json(serde_json::json!({
            "description": "demo",
            "language": "Rust",
            "topics": ["a", "b"],
            "stargazers_count": 7,
            "default_branch": "main"
        })))
        .mount(&server)
        .await;

    let c = client(&server);
    let md = c
        .fetch_repo_metadata("octocat", "Hello-World")
        .await
        .unwrap();
    assert_eq!(md.description, "demo");
    assert_eq!(md.language, "Rust");
    assert_eq!(md.topics, vec!["a".to_string(), "b".to_string()]);
    assert_eq!(md.stargazers_count, 7);
    assert_eq!(md.default_branch, "main");
}

#[tokio::test]
async fn test_fetch_repo_metadata_rejects_path_traversal_segment() {
    let server = MockServer::start().await;
    let c = client(&server);
    let err = c
        .fetch_repo_metadata("bad owner", "repo")
        .await
        .unwrap_err()
        .to_string();
    assert!(err.contains("Invalid GitHub owner"), "got: {err}");

    let err2 = c
        .fetch_repo_metadata("owner", "repo/extra")
        .await
        .unwrap_err()
        .to_string();
    assert!(err2.contains("Invalid GitHub repo"), "got: {err2}");
}

#[tokio::test]
async fn test_fetch_root_tree_success_and_guards() {
    let server = MockServer::start().await;
    Mock::given(method("GET"))
        .and(path("/repos/o/r/contents"))
        .respond_with(ResponseTemplate::new(200).set_body_json(serde_json::json!([
            {"name": "README.md", "type": "file"},
            {"name": "src", "type": "dir"}
        ])))
        .mount(&server)
        .await;

    let c = client(&server);
    let tree = c.fetch_root_tree("o", "r").await.unwrap();
    assert_eq!(tree, vec!["README.md".to_string(), "src".to_string()]);

    let err = c.fetch_root_tree("", "r").await.unwrap_err().to_string();
    assert!(err.contains("Invalid GitHub owner"), "got: {err}");
}

#[tokio::test]
async fn test_fetch_readme_404_returns_none() {
    let server = MockServer::start().await;
    Mock::given(method("GET"))
        .and(path("/repos/o/r/readme"))
        .respond_with(ResponseTemplate::new(404))
        .mount(&server)
        .await;

    let c = client(&server);
    assert!(c.fetch_readme("o", "r").await.unwrap().is_none());
}

#[tokio::test]
async fn test_fetch_readme_success_via_download_url() {
    // TL-09: as on github.com, `download_url` names a foreign host
    // (raw.githubusercontent.com) that the client must not follow; the raw
    // README is served by the API origin for the raw media type.
    let server = MockServer::start().await;
    Mock::given(method("GET"))
        .and(path("/repos/o/r/readme"))
        .and(header("accept", "application/vnd.github.raw"))
        .respond_with(ResponseTemplate::new(200).set_body_string("# Hello"))
        .with_priority(1)
        .mount(&server)
        .await;
    Mock::given(method("GET"))
        .and(path("/repos/o/r/readme"))
        .respond_with(ResponseTemplate::new(200).set_body_json(serde_json::json!({
            "download_url": "https://raw.githubusercontent.com/o/r/HEAD/README.md"
        })))
        .mount(&server)
        .await;

    let c = client(&server);
    let readme = c.fetch_readme("o", "r").await.unwrap();
    assert_eq!(readme.as_deref(), Some("# Hello"));
}

#[tokio::test]
async fn test_fetch_readme_missing_download_url_errors() {
    let server = MockServer::start().await;
    Mock::given(method("GET"))
        .and(path("/repos/o/r/readme"))
        .respond_with(
            ResponseTemplate::new(200).set_body_json(serde_json::json!({"name": "README"})),
        )
        .mount(&server)
        .await;

    let c = client(&server);
    let err = c.fetch_readme("o", "r").await.unwrap_err().to_string();
    assert!(err.contains("download_url"), "got: {err}");
}

// --- detect_repo -----------------------------------------------------------

fn git_in(dir: &std::path::Path, args: &[&str]) {
    let status = Command::new("git")
        .args(args)
        .current_dir(dir)
        .output()
        .expect("run git");
    assert!(status.status.success(), "git {args:?} failed");
}

static UNIQUE: AtomicUsize = AtomicUsize::new(0);

#[test]
fn test_detect_repo_parses_ssh_and_https_remotes() {
    let n = UNIQUE.fetch_add(1, Ordering::SeqCst);
    let dir = crate::test_temp_root().join(format!("vcs_detect_{}_{n}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).unwrap();
    git_in(&dir, &["init"]);
    git_in(
        &dir,
        &[
            "remote",
            "add",
            "origin",
            "git@github.com:octocat/Hello-World.git",
        ],
    );

    let detected = GitHubClient::detect_repo(&dir);
    assert_eq!(
        detected,
        Some(("octocat".to_string(), "Hello-World".to_string()))
    );

    git_in(
        &dir,
        &[
            "remote",
            "set-url",
            "origin",
            "https://github.com/foo/bar.git",
        ],
    );
    let detected = GitHubClient::detect_repo(&dir);
    assert_eq!(detected, Some(("foo".to_string(), "bar".to_string())));

    // A non-GitHub remote yields None.
    git_in(
        &dir,
        &["remote", "set-url", "origin", "https://example.com/x/y.git"],
    );
    assert_eq!(GitHubClient::detect_repo(&dir), None);

    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn test_detect_repo_with_hosts_accepts_a_configured_enterprise_host() {
    let n = UNIQUE.fetch_add(1, Ordering::SeqCst);
    let dir = crate::test_temp_root().join(format!("vcs_detect_ghe_{}_{n}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).unwrap();
    git_in(&dir, &["init"]);
    git_in(
        &dir,
        &[
            "remote",
            "add",
            "origin",
            "git@github.example.com:acme/widget.git",
        ],
    );

    // Without the configured host the remote is not a github.com URL.
    assert_eq!(GitHubClient::detect_repo(&dir), None);
    let hosts = vec![codemason_config::GitHubHost {
        host: "github.example.com".to_string(),
        api_url: "https://github.example.com/api/v3".to_string(),
    }];
    assert_eq!(
        GitHubClient::detect_repo_with_hosts(&dir, &hosts),
        Some(("acme".to_string(), "widget".to_string())),
        "a configured enterprise host is recognised, matching the forge filter"
    );
    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn test_detect_repo_no_repo_returns_none() {
    let n = UNIQUE.fetch_add(1, Ordering::SeqCst);
    // System temp dir on purpose: this test needs a directory outside any git
    // repository or project, and target/temp is inside the workspace.
    let dir = std::env::temp_dir().join(format!("vcs_norepo_{}_{n}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).unwrap();
    assert_eq!(GitHubClient::detect_repo(&dir), None);
    let _ = std::fs::remove_dir_all(&dir);
}

// --- 2026-12-15 medium scan: repo segment guard and remote validation -------

#[tokio::test]
async fn test_repo_segment_guard_rejects_dot_and_leading_dash() {
    let server = MockServer::start().await;
    let c = client(&server);
    for (owner, repo) in [
        ("..", "user"),
        (".", "user"),
        ("-owner", "repo"),
        ("owner", ".."),
        ("owner", "-repo"),
    ] {
        let err = c
            .fetch_repo_metadata(owner, repo)
            .await
            .unwrap_err()
            .to_string();
        assert!(
            err.contains("Invalid GitHub"),
            "{owner}/{repo} must be refused, got: {err}"
        );
    }
    // The identifier parser rejects the same segments.
    assert_eq!(GitHubClient::parse_repo_url("../x"), None);
    assert_eq!(GitHubClient::parse_repo_url("-o/r"), None);
    assert!(GitHubClient::validate_repo_input("../x").is_err());
}

#[test]
fn test_detect_repo_rejects_traversal_and_query_remotes() {
    let n = UNIQUE.fetch_add(1, Ordering::SeqCst);
    let dir = crate::test_temp_root().join(format!("vcs_detect_bad_{}_{n}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).unwrap();
    git_in(&dir, &["init"]);
    git_in(
        &dir,
        &[
            "remote",
            "add",
            "origin",
            "https://github.com/octocat/Hello-World.git",
        ],
    );

    for url in [
        "https://github.com/../user.git",
        "https://github.com/o/x/../../user.git",
        "https://github.com/o/re?po.git",
        "https://github.com/-o/r.git",
    ] {
        git_in(&dir, &["remote", "set-url", "origin", url]);
        assert_eq!(
            GitHubClient::detect_repo(&dir),
            None,
            "remote {url} must not yield an owner/repo"
        );

        // The shared helper every GitHub tool calls refuses it too.
        let ctx = codemason_tools_vcs::ToolContext {
            session_id: "test".to_string(),
            working_dir: dir.clone(),
            storage: None,
            config: None,
        };
        assert!(
            codemason_tools_vcs::github::helpers::detect_repo(&ctx).is_err(),
            "helpers::detect_repo must refuse remote {url}"
        );
    }

    let _ = std::fs::remove_dir_all(&dir);
}

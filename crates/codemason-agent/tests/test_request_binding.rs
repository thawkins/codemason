//! Request lookup, session binding and GitHub Enterprise routing (spec
//! SESSIONMENU M4, T4.1-T4.3), against a local mock GitHub/GitLab API.

#![allow(unsafe_code)] // Rust 2024: env::set_var/remove_var are unsafe.

use codemason_agent::project::requests::{
    BindOutcome, BindTarget, PullRequestCounts, RequestSource, RequestState, bind_session,
    get_request, open_requests_for_branch,
};
use codemason_agent::project::{ProjectRemote, RemoteKind, parse_remote_url_with_hosts};
use codemason_config::GitHubHost;
use codemason_storage::{SessionKind, Storage};
use codemason_tools_vcs::github::client::GitHubClient;
use codemason_tools_vcs::gitlab::GitLabClient;
use serde_json::{Value, json};
use wiremock::matchers::{header, method, path, query_param};
use wiremock::{Mock, MockServer, ResponseTemplate};

fn remote(kind: RemoteKind, host: &str, repo_path: &str) -> ProjectRemote {
    ProjectRemote {
        kind,
        host: host.to_string(),
        path: repo_path.to_string(),
        url: String::new(),
        remote_name: "origin".to_string(),
        default_branch: Some("main".to_string()),
    }
}

fn ghes_hosts() -> Vec<GitHubHost> {
    vec![GitHubHost {
        host: "github.example.com".to_string(),
        api_url: "https://github.example.com/api/v3".to_string(),
    }]
}

fn github_pull(number: u64, branch: &str, head_repo: &str) -> Value {
    json!({
        "number": number,
        "state": "open",
        "title": format!("PR {number}"),
        "html_url": format!("https://github.com/acme/app/pull/{number}"),
        "merged_at": null,
        "head": { "ref": branch, "repo": { "full_name": head_repo } }
    })
}

#[test]
fn test_request_binding_noun_per_forge() {
    let pr = RemoteKind::GitHub.noun();
    assert_eq!((pr.short, pr.long, pr.sigil), ("PR", "pull request", '#'));
    let mr = RemoteKind::GitLab.noun();
    assert_eq!((mr.short, mr.long, mr.sigil), ("MR", "merge request", '!'));
}

#[test]
fn test_request_binding_enterprise_host_is_github() {
    let hosts = ghes_hosts();
    for url in [
        "git@github.example.com:acme/app.git",
        "https://github.example.com/acme/app.git",
        "ssh://git@github.example.com:2222/acme/app.git",
    ] {
        let remote = parse_remote_url_with_hosts(url, "origin", None, &hosts)
            .unwrap_or_else(|| panic!("{url} is a configured GitHub host"));
        assert_eq!(remote.kind, RemoteKind::GitHub, "{url}");
        assert_eq!(remote.path, "acme/app", "{url}");
    }
    assert!(
        parse_remote_url_with_hosts("git@github.example.com:acme/app.git", "origin", None, &[])
            .is_none(),
        "an unconfigured host stays unknown"
    );
}

#[tokio::test]
async fn test_request_binding_github_open_requests_for_branch() {
    let server = MockServer::start().await;
    Mock::given(method("GET"))
        .and(path("/repos/acme/app/pulls"))
        .and(query_param("state", "open"))
        .and(query_param("head", "acme:feature/x"))
        .and(header("authorization", "Bearer test-token"))
        .respond_with(ResponseTemplate::new(200).set_body_json(json!([
            github_pull(4, "feature/x", "acme/app"),
            github_pull(5, "feature/x", "someone/fork"),
        ])))
        .expect(1)
        .mount(&server)
        .await;
    let source = RequestSource::GitHub(GitHubClient::with_base_url(
        server.uri(),
        "test-token".to_string(),
    ));

    let open = open_requests_for_branch(
        &source,
        &remote(RemoteKind::GitHub, "github.com", "acme/app"),
        "feature/x",
    )
    .await
    .expect("lookup");
    assert_eq!(
        open.len(),
        1,
        "a fork's branch of the same name is left out"
    );
    assert_eq!(open[0].number, 4);
    assert_eq!(open[0].state, RequestState::Open);
    assert_eq!(open[0].source_branch, "feature/x");
}

#[tokio::test]
async fn test_request_binding_github_enterprise_api_prefix() {
    let server = MockServer::start().await;
    let mut merged = github_pull(9, "fix", "acme/app");
    merged["state"] = json!("closed");
    merged["merged_at"] = json!("2026-01-01T00:00:00Z");
    Mock::given(method("GET"))
        .and(path("/api/v3/repos/acme/app/pulls/9"))
        .respond_with(ResponseTemplate::new(200).set_body_json(merged))
        .expect(1)
        .mount(&server)
        .await;
    let source = RequestSource::GitHub(GitHubClient::with_base_url(
        format!("{}/api/v3", server.uri()),
        "ghe-token".to_string(),
    ));

    let info = get_request(
        &source,
        &remote(RemoteKind::GitHub, "github.example.com", "acme/app"),
        9,
    )
    .await
    .expect("request");
    assert_eq!(info.number, 9);
    assert_eq!(info.state, RequestState::Merged);
}

#[tokio::test]
async fn test_request_binding_gitlab_self_managed_get_request() {
    let server = MockServer::start().await;
    Mock::given(method("GET"))
        .and(path(
            "/api/v4/projects/group%2Fsub%2Fproject/merge_requests/12",
        ))
        .and(header("PRIVATE-TOKEN", "glpat-test"))
        .respond_with(ResponseTemplate::new(200).set_body_json(json!({
            "iid": 12, "state": "closed", "title": "Tidy",
            "web_url": "https://gitlab.example.com/group/sub/project/-/merge_requests/12",
            "source_branch": "tidy"
        })))
        .expect(1)
        .mount(&server)
        .await;
    let source = RequestSource::GitLab(GitLabClient::with_credentials(
        server.uri(),
        "glpat-test".to_string(),
    ));

    let info = get_request(
        &source,
        &remote(
            RemoteKind::GitLab,
            "gitlab.example.com",
            "group/sub/project",
        ),
        12,
    )
    .await
    .expect("request");
    assert_eq!(info.state, RequestState::Closed);
    assert_eq!(info.title, "Tidy");
    assert_eq!(info.source_branch, "tidy");
}

#[tokio::test]
async fn test_request_binding_bind_branch_stores_on_top_level_session() {
    let server = MockServer::start().await;
    Mock::given(method("GET"))
        .and(path("/api/v4/projects/group%2Fproject/merge_requests"))
        .and(query_param("state", "opened"))
        .and(query_param("source_branch", "feature/y"))
        .respond_with(ResponseTemplate::new(200).set_body_json(json!([{
            "iid": 3, "state": "opened", "title": "Y",
            "web_url": "https://gitlab.example.com/group/project/-/merge_requests/3",
            "source_branch": "feature/y", "source_project_id": 1, "target_project_id": 1
        }])))
        .mount(&server)
        .await;
    let source = RequestSource::GitLab(GitLabClient::with_credentials(
        server.uri(),
        "glpat-test".to_string(),
    ));
    let storage = Storage::open_in_memory().expect("storage");
    storage
        .create_session("lead", "/nonexistent/bind")
        .expect("lead");
    storage
        .create_session_with(
            "child",
            "/nonexistent/bind",
            Some("lead"),
            SessionKind::Subagent,
        )
        .expect("child");
    let gitlab = remote(RemoteKind::GitLab, "gitlab.example.com", "group/project");

    let outcome = bind_session(
        &storage,
        "child",
        &source,
        &gitlab,
        BindTarget::Branch("feature/y".to_string()),
        false,
    )
    .await
    .expect("bind");
    assert!(matches!(outcome, BindOutcome::Bound(ref info) if info.number == 3));
    let bound = storage
        .session_request("lead")
        .expect("read")
        .expect("bound to the top-level session");
    assert_eq!(bound.forge, "gitlab");
    assert_eq!(bound.host, "gitlab.example.com");
    assert_eq!(bound.repo, "group/project");
    assert_eq!(bound.head_branch, "feature/y");
    assert_eq!(bound.state, "open");
    assert!(storage.session_request("child").expect("read").is_none());
}

#[tokio::test]
async fn test_request_binding_bind_branch_none_or_several_binds_nothing() {
    let server = MockServer::start().await;
    Mock::given(method("GET"))
        .and(path("/repos/acme/app/pulls"))
        .and(query_param("head", "acme:empty"))
        .respond_with(ResponseTemplate::new(200).set_body_json(json!([])))
        .mount(&server)
        .await;
    Mock::given(method("GET"))
        .and(path("/repos/acme/app/pulls"))
        .and(query_param("head", "acme:busy"))
        .respond_with(ResponseTemplate::new(200).set_body_json(json!([
            github_pull(1, "busy", "acme/app"),
            github_pull(2, "busy", "acme/app"),
        ])))
        .mount(&server)
        .await;
    let source = RequestSource::GitHub(GitHubClient::with_base_url(
        server.uri(),
        "test-token".to_string(),
    ));
    let storage = Storage::open_in_memory().expect("storage");
    storage.create_session("s", "/nonexistent/bind").expect("s");
    let github = remote(RemoteKind::GitHub, "github.com", "acme/app");

    let none = bind_session(
        &storage,
        "s",
        &source,
        &github,
        BindTarget::Branch("empty".into()),
        false,
    )
    .await
    .expect("lookup");
    assert_eq!(none, BindOutcome::NoneOpen);
    let several = bind_session(
        &storage,
        "s",
        &source,
        &github,
        BindTarget::Branch("busy".into()),
        false,
    )
    .await
    .expect("lookup");
    assert!(matches!(several, BindOutcome::Several(ref open) if open.len() == 2));
    assert!(storage.session_request("s").expect("read").is_none());
}

#[test]
fn test_request_binding_enterprise_host_uses_only_enterprise_token() {
    let _env = crate::global_env_lock();
    let storage = std::sync::Arc::new(Storage::open_in_memory().expect("storage"));
    let events = std::sync::Arc::new(codemason_agent::event::EventBus::default());
    let service = PullRequestCounts::new(storage, events).with_github_hosts(ghes_hosts());
    let enterprise = remote(RemoteKind::GitHub, "github.example.com", "acme/app");
    let unknown = remote(RemoteKind::GitHub, "github.other.example", "acme/app");
    let saved: Vec<(&str, Option<String>)> = ["GH_ENTERPRISE_TOKEN", "GITHUB_ENTERPRISE_TOKEN"]
        .iter()
        .map(|k| (*k, std::env::var(k).ok()))
        .collect();

    unsafe {
        std::env::remove_var("GH_ENTERPRISE_TOKEN");
        std::env::remove_var("GITHUB_ENTERPRISE_TOKEN");
    }
    let without = service.source_for(&enterprise);
    unsafe { std::env::set_var("GITHUB_ENTERPRISE_TOKEN", "ghe-test") };
    let with = service.source_for(&enterprise);
    let other_host = service.source_for(&unknown);
    for (key, value) in saved {
        match value {
            Some(v) => unsafe { std::env::set_var(key, v) },
            None => unsafe { std::env::remove_var(key) },
        }
    }

    assert!(
        without.is_none(),
        "the github.com token is never sent to an enterprise host"
    );
    assert!(matches!(with, Some(RequestSource::GitHub(_))));
    assert!(other_host.is_none(), "an unconfigured host gets no client");
}

#[test]
fn test_request_binding_github_clients_share_one_etag_cache() {
    // `source_for` builds a new client per call; the Auto-fix watcher calls it
    // per request per poll. The conditional-GET cache lives on the service, so
    // a client built for the next poll sends the ETag the last one saw.
    let _env = crate::global_env_lock();
    let runtime = tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build()
        .expect("runtime");
    let server = runtime.block_on(MockServer::start());
    runtime.block_on(async {
        Mock::given(method("GET"))
            .and(path("/repos/acme/app/pulls/7"))
            .and(header("if-none-match", "\"e1\""))
            .respond_with(ResponseTemplate::new(304))
            .with_priority(1)
            .mount(&server)
            .await;
        Mock::given(method("GET"))
            .and(path("/repos/acme/app/pulls/7"))
            .respond_with(
                ResponseTemplate::new(200)
                    .insert_header("etag", "\"e1\"")
                    .set_body_json(json!({ "number": 7 })),
            )
            .with_priority(2)
            .mount(&server)
            .await;
    });
    let storage = std::sync::Arc::new(Storage::open_in_memory().expect("storage"));
    let events = std::sync::Arc::new(codemason_agent::event::EventBus::default());
    let service = PullRequestCounts::new(storage, events).with_github_hosts(vec![GitHubHost {
        host: "github.example.com".to_string(),
        api_url: server.uri(),
    }]);
    let enterprise = remote(RemoteKind::GitHub, "github.example.com", "acme/app");
    let saved = std::env::var("GITHUB_ENTERPRISE_TOKEN").ok();
    unsafe { std::env::set_var("GITHUB_ENTERPRISE_TOKEN", "ghe-test") };
    let first = service.source_for(&enterprise);
    let second = service.source_for(&enterprise);
    match saved {
        Some(v) => unsafe { std::env::set_var("GITHUB_ENTERPRISE_TOKEN", v) },
        None => unsafe { std::env::remove_var("GITHUB_ENTERPRISE_TOKEN") },
    }
    let (Some(RequestSource::GitHub(first)), Some(RequestSource::GitHub(second))) = (first, second)
    else {
        panic!("an enterprise host with a token gets GitHub clients");
    };
    runtime.block_on(async {
        first.get("/repos/acme/app/pulls/7").await.expect("first");
        second.get("/repos/acme/app/pulls/7").await.expect("second");
    });
    let requests = runtime
        .block_on(server.received_requests())
        .expect("recorded");
    assert_eq!(
        requests[1]
            .headers
            .get("if-none-match")
            .and_then(|v| v.to_str().ok()),
        Some("\"e1\""),
        "the second client reuses the first one's ETag"
    );
}

/// An open GitHub pull request at head `sha` whose check runs and commit
/// statuses are all green, served by `server`.
async fn mount_open_pull_with_green_checks(server: &MockServer, sha: &str) {
    let mut pull = github_pull(7, "fix", "acme/app");
    pull["head"]["sha"] = json!(sha);
    pull["mergeable"] = json!(true);
    Mock::given(method("GET"))
        .and(path("/repos/acme/app/pulls/7"))
        .respond_with(ResponseTemplate::new(200).set_body_json(pull))
        .mount(server)
        .await;
    Mock::given(method("GET"))
        .and(path(format!("/repos/acme/app/commits/{sha}/check-runs")))
        .respond_with(ResponseTemplate::new(200).set_body_json(json!({ "check_runs": [] })))
        .mount(server)
        .await;
    Mock::given(method("GET"))
        .and(path(format!("/repos/acme/app/commits/{sha}/statuses")))
        .respond_with(ResponseTemplate::new(200).set_body_json(json!([])))
        .mount(server)
        .await;
}

#[tokio::test]
async fn test_request_binding_github_ci_read_failure_keeps_the_request() {
    // A token without the Checks permission is refused the check-run list.
    // The pull request itself was read, so the lookup must still answer it.
    let server = MockServer::start().await;
    mount_open_pull_with_green_checks(&server, "abc").await;
    Mock::given(method("GET"))
        .and(path("/repos/acme/app/commits/abc/check-runs"))
        .respond_with(ResponseTemplate::new(403).set_body_string("Resource not accessible"))
        .with_priority(1)
        .mount(&server)
        .await;
    let source = RequestSource::GitHub(GitHubClient::with_base_url(
        server.uri(),
        "token".to_string(),
    ));
    let info = get_request(
        &source,
        &remote(RemoteKind::GitHub, "github.com", "acme/app"),
        7,
    )
    .await
    .expect("an unreadable check list does not lose the request");
    assert_eq!(info.number, 7);
    assert!(!info.problem.ci_failed);
    assert!(!info.ci_known, "a refused check list is not a passing one");
    assert!(
        info.problem_to_store().is_none(),
        "a refresh must keep the failure the row already reports rather than \
         store `ci_failed: false` it never read"
    );
}

#[tokio::test]
async fn test_request_binding_github_malformed_check_list_is_not_a_clean_ci() {
    // A 200 whose body is not the list we asked for is a malformed answer, not
    // an empty one: the request still answers, but its CI is unknown, so the
    // history refresh must not overwrite a known failure with the clean
    // default.
    let server = MockServer::start().await;
    let mut pull = github_pull(7, "fix", "acme/app");
    pull["head"]["sha"] = json!("abc");
    pull["mergeable"] = json!(true);
    Mock::given(method("GET"))
        .and(path("/repos/acme/app/pulls/7"))
        .respond_with(ResponseTemplate::new(200).set_body_json(pull))
        .mount(&server)
        .await;
    Mock::given(method("GET"))
        .and(path("/repos/acme/app/commits/abc/check-runs"))
        .respond_with(ResponseTemplate::new(200).set_body_json(json!({ "nope": [] })))
        .mount(&server)
        .await;
    let source = RequestSource::GitHub(GitHubClient::with_base_url(
        server.uri(),
        "token".to_string(),
    ));
    let info = get_request(
        &source,
        &remote(RemoteKind::GitHub, "github.com", "acme/app"),
        7,
    )
    .await
    .expect("a malformed check list does not lose the request");
    assert_eq!(info.number, 7);
    assert!(!info.ci_known, "a malformed list is not a CI verdict");
    assert!(info.problem_to_store().is_none());

    // A conflict is read from the pull request itself, so it is still stored:
    // that row is drawn red whether or not its checks could be read.
    let conflicted = codemason_agent::project::requests::RequestInfo {
        problem: codemason_storage::RequestProblem {
            conflict: true,
            ci_failed: false,
        },
        ..info
    };
    assert_eq!(
        conflicted.problem_to_store().map(|p| p.conflict),
        Some(true)
    );
}

#[tokio::test]
async fn test_request_binding_github_startup_failure_is_failed_ci() {
    // A workflow that never starts a job leaves no check run, only a suite
    // concluded `startup_failure`; the watcher wakes the session for it, so
    // the badge must report it too.
    let server = MockServer::start().await;
    mount_open_pull_with_green_checks(&server, "abc").await;
    Mock::given(method("GET"))
        .and(path("/repos/acme/app/commits/abc/check-suites"))
        .respond_with(ResponseTemplate::new(200).set_body_json(json!({
            "check_suites": [
                { "id": 1, "status": "completed", "conclusion": "startup_failure" }
            ]
        })))
        .mount(&server)
        .await;
    let source = RequestSource::GitHub(GitHubClient::with_base_url(
        server.uri(),
        "token".to_string(),
    ));
    let info = get_request(
        &source,
        &remote(RemoteKind::GitHub, "github.com", "acme/app"),
        7,
    )
    .await
    .expect("request");
    assert!(info.problem.ci_failed);
}

#[tokio::test]
async fn test_request_binding_github_open_requests_after_a_repo_rename() {
    // `origin` still names acme/app; GitHub redirects and answers with the
    // repository's new name. The pull request is from the repository itself
    // (its head and base repo are one), so it must still be found; a fork's
    // stays out.
    let server = MockServer::start().await;
    let renamed = |number: u64, head_id: u64, head_name: &str| {
        let mut pull = github_pull(number, "fix", head_name);
        pull["head"]["repo"]["id"] = json!(head_id);
        pull["base"] = json!({ "ref": "main", "repo": { "id": 1, "full_name": "acme/app-v2" } });
        pull
    };
    Mock::given(method("GET"))
        .and(path("/repos/acme/app/pulls"))
        .respond_with(ResponseTemplate::new(200).set_body_json(json!([
            renamed(4, 1, "acme/app-v2"),
            renamed(5, 2, "someone/app-v2"),
        ])))
        .mount(&server)
        .await;
    let source = RequestSource::GitHub(GitHubClient::with_base_url(
        server.uri(),
        "test-token".to_string(),
    ));
    let open = open_requests_for_branch(
        &source,
        &remote(RemoteKind::GitHub, "github.com", "acme/app"),
        "fix",
    )
    .await
    .expect("lookup");
    assert_eq!(open.iter().map(|r| r.number).collect::<Vec<_>>(), [4]);
}

#[tokio::test]
async fn test_request_binding_github_open_requests_after_a_rename_without_ids() {
    // The same rename, from a response that carries no repository ids: only the
    // names are left, and head and base agree on the new one. Comparing the
    // head with `origin`'s old `owner/name` found nothing here, so the
    // repository's own request was dropped.
    let server = MockServer::start().await;
    let named = |number: u64, head_name: &str| {
        let mut pull = github_pull(number, "fix", head_name);
        pull["base"] = json!({ "ref": "main", "repo": { "full_name": "acme/app-v2" } });
        pull
    };
    Mock::given(method("GET"))
        .and(path("/repos/acme/app/pulls"))
        .respond_with(
            ResponseTemplate::new(200)
                .set_body_json(json!(
                    [named(4, "acme/app-v2"), named(5, "someone/app-v2"),]
                )),
        )
        .mount(&server)
        .await;
    let source = RequestSource::GitHub(GitHubClient::with_base_url(
        server.uri(),
        "test-token".to_string(),
    ));
    let open = open_requests_for_branch(
        &source,
        &remote(RemoteKind::GitHub, "github.com", "acme/app"),
        "fix",
    )
    .await
    .expect("lookup");
    assert_eq!(open.iter().map(|r| r.number).collect::<Vec<_>>(), [4]);
}

#[tokio::test]
async fn test_request_binding_github_ci_lists_page_with_one_query_string() {
    // The paginated list helper appends `per_page`/`page` itself. A path that
    // already ended in `?` used to gain a second separator, so the CI reads
    // went out as `.../check-suites?&per_page=100&page=1` - the empty parameter
    // and the parameters after it are not where the API expects them. A
    // wiremock `query_param` matcher cannot see the difference, so this pins
    // the URL that was actually sent.
    let server = MockServer::start().await;
    mount_open_pull_with_green_checks(&server, "abc").await;
    Mock::given(method("GET"))
        .and(path("/repos/acme/app/commits/abc/check-suites"))
        .respond_with(ResponseTemplate::new(200).set_body_json(json!({ "check_suites": [] })))
        .mount(&server)
        .await;
    let source = RequestSource::GitHub(GitHubClient::with_base_url(
        server.uri(),
        "token".to_string(),
    ));
    get_request(
        &source,
        &remote(RemoteKind::GitHub, "github.com", "acme/app"),
        7,
    )
    .await
    .expect("request");

    let sent: Vec<(String, Option<String>)> = server
        .received_requests()
        .await
        .expect("requests")
        .iter()
        .map(|r| (r.url.path().to_string(), r.url.query().map(str::to_string)))
        .collect();
    for (path, query) in [
        (
            "/repos/acme/app/commits/abc/check-runs",
            "filter=latest&per_page=100&page=1",
        ),
        (
            "/repos/acme/app/commits/abc/check-suites",
            "per_page=100&page=1",
        ),
        (
            "/repos/acme/app/commits/abc/statuses",
            "per_page=100&page=1",
        ),
    ] {
        assert!(
            sent.iter()
                .any(|(p, q)| p == path && q.as_deref() == Some(query)),
            "{path} was not read as `{path}?{query}`: {sent:?}"
        );
    }
}

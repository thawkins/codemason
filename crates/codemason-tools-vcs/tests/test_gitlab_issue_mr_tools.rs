//! Execute-path coverage for the GitLab issue and merge-request tools.
//!
//! The finding set F296/F295 asked for execute-path tests for `gitlab_*_issue`
//! and `gitlab_*_mr` (including the `sha` merge precondition), and
//! F168/F292/F294 for the percent-encoding of the list filters. Each tool is
//! driven against a local `wiremock` server so the request path, query, method
//! and body are pinned together with the rendered output.
//!
//! The client is configured through the environment (`GITLAB_URL` +
//! `GITLAB_TOKEN`), as production does. Every test holds
//! `crate::global_env_lock()` across the awaited call (serialisation of the
//! process-global environment, not parallelism).

// Holds the crate-wide env lock across the body on purpose: it serialises the
// `GITLAB_*` environment against every other test in this binary.
#![allow(clippy::await_holding_lock)]

use std::process::Command;
use std::sync::Arc;

use codemason_tools_vcs::ToolContext;
use codemason_tools_vcs::gitlab::{
    GitLabCloseIssueTool, GitLabCreateIssueTool, GitLabCreateMrTool, GitLabGetIssueTool,
    GitLabListIssuesTool, GitLabListMrsTool, GitLabMergeMrTool, Tool,
};
use codemason_tools_vcs::storage::StorageBackend;
use serde_json::{Value, json};
use tempfile::TempDir;
use wiremock::matchers::{method, path};
use wiremock::{Mock, MockServer, ResponseTemplate};

const TOKEN: &str = "glpat-issue-mr-test";
const ENC: &str = "group%2Fproject";

/// Minimal in-memory credential/settings store (always empty: the tests
/// configure GitLab through the environment instead).
#[derive(Default)]
struct EmptyStore;

impl StorageBackend for EmptyStore {
    fn get_provider_auth(&self, _provider_id: &str) -> anyhow::Result<Option<String>> {
        Ok(None)
    }
    fn set_provider_auth(&self, _provider_id: &str, _api_key: &str) -> anyhow::Result<()> {
        Ok(())
    }
    fn delete_provider_auth(&self, _provider_id: &str) -> anyhow::Result<()> {
        Ok(())
    }
    fn get_setting(&self, _key: &str) -> anyhow::Result<Option<String>> {
        Ok(None)
    }
    fn set_setting(&self, _key: &str, _value: &str) -> anyhow::Result<()> {
        Ok(())
    }
    fn delete_setting(&self, _key: &str) -> anyhow::Result<()> {
        Ok(())
    }
}

/// RAII guard restoring the named environment variables on drop.
struct EnvRestore(Vec<(&'static str, Option<String>)>);

impl EnvRestore {
    fn apply(changes: &[(&'static str, Option<String>)]) -> Self {
        let mut saved = Vec::new();
        for (name, value) in changes {
            let previous = std::env::var(name).ok();
            // SAFETY: test-only; `global_env_lock` serialises all callers.
            #[allow(unsafe_code)]
            unsafe {
                match value.clone() {
                    Some(v) => std::env::set_var(name, v),
                    None => std::env::remove_var(name),
                }
            }
            saved.push((*name, previous));
        }
        Self(saved)
    }
}

impl Drop for EnvRestore {
    fn drop(&mut self) {
        for (name, previous) in self.0.drain(..) {
            // SAFETY: test-only; see `apply`.
            #[allow(unsafe_code)]
            unsafe {
                match previous {
                    Some(v) => std::env::set_var(name, v),
                    None => std::env::remove_var(name),
                }
            }
        }
    }
}

/// Run `git` in `dir`, asserting success.
fn git(dir: &std::path::Path, args: &[&str]) {
    let output = Command::new("git")
        .args(args)
        .current_dir(dir)
        .output()
        .expect("git runs");
    assert!(
        output.status.success(),
        "git {args:?} failed: {}",
        String::from_utf8_lossy(&output.stderr)
    );
}

/// Build a repo whose `origin` remote is a GitLab URL and point the client at
/// `server`. Returns the context, the environment guard and the temp dir (keep
/// all alive for the whole test) and must be called under `global_env_lock()`.
fn context_for(server: &MockServer) -> (ToolContext, EnvRestore, TempDir) {
    let dir = crate::test_temp_dir().expect("tempdir");
    git(dir.path(), &["init", "-q"]);
    git(dir.path(), &["config", "user.email", "test@example.com"]);
    git(dir.path(), &["config", "user.name", "Test User"]);
    git(dir.path(), &["checkout", "-q", "-b", "main"]);
    std::fs::write(dir.path().join("README.md"), "# Hello").unwrap();
    git(dir.path(), &["add", "README.md"]);
    git(dir.path(), &["commit", "-q", "-m", "Initial commit"]);
    git(
        dir.path(),
        &[
            "remote",
            "add",
            "origin",
            "https://gitlab.example.com/group/project.git",
        ],
    );
    let working_dir = dir.path().to_path_buf();
    let env = EnvRestore::apply(&[
        ("GITLAB_URL", Some(server.uri())),
        ("GITLAB_TOKEN", Some(TOKEN.to_string())),
        ("GITLAB_USERNAME", Some("issue-tester".to_string())),
    ]);
    let ctx = ToolContext {
        session_id: "test-session".to_string(),
        working_dir,
        storage: Some(Arc::new(EmptyStore)),
        config: None,
    };
    (ctx, env, dir)
}

fn request_body(request: &wiremock::Request) -> Value {
    serde_json::from_slice(&request.body).expect("JSON request body")
}

// ---------------------------------------------------------------------------
// Issue tools (F296)
// ---------------------------------------------------------------------------

#[tokio::test]
async fn test_gitlab_list_issues_encodes_labels_in_query() {
    let _lock = crate::global_env_lock();
    let server = MockServer::start().await;
    Mock::given(method("GET"))
        .and(path(format!("/api/v4/projects/{ENC}/issues")))
        .respond_with(ResponseTemplate::new(200).set_body_json(json!([])))
        .mount(&server)
        .await;

    let (ctx, _env, _dir) = context_for(&server);
    GitLabListIssuesTool
        .execute(
            json!({"labels": "bug&per_page=100#frag", "state": "opened"}),
            &ctx,
        )
        .await
        .expect("list issues");

    let requests = server.received_requests().await.expect("requests");
    assert_eq!(requests.len(), 1);
    let query = requests[0].url.query().unwrap_or_default();
    assert!(
        query.contains("labels=bug%26per_page%3D100%23frag"),
        "labels must be percent-encoded: {query}"
    );
    assert_eq!(
        query.matches("per_page=").count(),
        1,
        "the label value must not inject another per_page: {query}"
    );
}

#[tokio::test]
async fn test_gitlab_create_issue_sends_valid_assignee_ids() {
    let _lock = crate::global_env_lock();
    let server = MockServer::start().await;
    Mock::given(method("POST"))
        .and(path(format!("/api/v4/projects/{ENC}/issues")))
        .respond_with(ResponseTemplate::new(201).set_body_json(json!({
            "iid": 9,
            "web_url": "https://gitlab.example.com/group/project/-/issues/9"
        })))
        .mount(&server)
        .await;

    let (ctx, _env, _dir) = context_for(&server);
    let out = GitLabCreateIssueTool
        .execute(
            json!({"title": "Broken", "assignee_ids": "1, 2", "labels": "bug"}),
            &ctx,
        )
        .await
        .expect("create issue");

    assert!(out.content.contains("Created issue #9"), "{}", out.content);
    let requests = server.received_requests().await.expect("requests");
    let body = request_body(&requests[0]);
    assert_eq!(body["assignee_ids"], json!([1, 2]));
    assert_eq!(body["labels"], json!("bug"));
}

#[tokio::test]
async fn test_gitlab_create_issue_refuses_non_numeric_assignee_id() {
    let _lock = crate::global_env_lock();
    let server = MockServer::start().await;

    let (ctx, _env, _dir) = context_for(&server);
    let err = GitLabCreateIssueTool
        .execute(json!({"title": "Broken", "assignee_ids": "1,abc"}), &ctx)
        .await
        .expect_err("a non-numeric assignee id must be refused");
    assert!(
        err.to_string().contains("abc"),
        "the error must name the bad token, got: {err}"
    );
    assert!(
        server
            .received_requests()
            .await
            .expect("requests")
            .is_empty(),
        "no request may be sent when an id is invalid"
    );
}

#[tokio::test]
async fn test_gitlab_close_issue_posts_comment_before_closing() {
    let _lock = crate::global_env_lock();
    let server = MockServer::start().await;
    Mock::given(method("POST"))
        .and(path(format!("/api/v4/projects/{ENC}/issues/5/notes")))
        .respond_with(ResponseTemplate::new(201).set_body_json(json!({"id": 77})))
        .mount(&server)
        .await;
    Mock::given(method("PUT"))
        .and(path(format!("/api/v4/projects/{ENC}/issues/5")))
        .respond_with(ResponseTemplate::new(200).set_body_json(json!({"state": "closed"})))
        .mount(&server)
        .await;

    let (ctx, _env, _dir) = context_for(&server);
    let out = GitLabCloseIssueTool
        .execute(json!({"iid": 5, "comment": "closing it"}), &ctx)
        .await
        .expect("close issue");
    assert!(out.content.contains("closed"), "{}", out.content);

    let requests = server.received_requests().await.expect("requests");
    assert_eq!(requests.len(), 2, "comment then close");
    assert_eq!(requests[0].method.as_str(), "POST");
    assert!(
        requests[0].url.path().ends_with("/issues/5/notes"),
        "note first: {}",
        requests[0].url
    );
    assert_eq!(request_body(&requests[0])["body"], json!("closing it"));
    assert_eq!(requests[1].method.as_str(), "PUT");
    assert_eq!(
        request_body(&requests[1])["state_event"],
        json!("close"),
        "the close must follow the note"
    );
}

#[tokio::test]
async fn test_gitlab_get_issue_filters_system_notes() {
    let _lock = crate::global_env_lock();
    let server = MockServer::start().await;
    Mock::given(method("GET"))
        .and(path(format!("/api/v4/projects/{ENC}/issues/5")))
        .respond_with(ResponseTemplate::new(200).set_body_json(json!({
            "title": "Bug",
            "state": "opened",
            "description": "details",
            "author": {"username": "alice"},
            "web_url": "https://gitlab.example.com/group/project/-/issues/5",
            "labels": ["bug"],
            "assignees": [{"username": "bob"}]
        })))
        .mount(&server)
        .await;
    Mock::given(method("GET"))
        .and(path(format!("/api/v4/projects/{ENC}/issues/5/notes")))
        .respond_with(ResponseTemplate::new(200).set_body_json(json!([
            {"system": false, "author": {"username": "bob"}, "created_at": "2026-01-01", "body": "a real note"},
            {"system": true, "author": {"username": "gitlab-bot"}, "created_at": "2026-01-02", "body": "changed status"},
            {"author": {"username": "noflag-bot"}, "created_at": "2026-01-03", "body": "no system flag"}
        ])))
        .mount(&server)
        .await;

    let (ctx, _env, _dir) = context_for(&server);
    let out = GitLabGetIssueTool
        .execute(json!({"iid": 5}), &ctx)
        .await
        .expect("get issue");

    assert!(out.content.contains("a real note"), "{}", out.content);
    assert!(
        !out.content.contains("changed status"),
        "system notes must be filtered: {}",
        out.content
    );
    assert!(
        !out.content.contains("noflag-bot"),
        "a note without system=false is treated as system: {}",
        out.content
    );
    assert!(out.content.contains("## Notes (1)"), "{}", out.content);
}

// ---------------------------------------------------------------------------
// Merge-request tools (F295)
// ---------------------------------------------------------------------------

#[tokio::test]
async fn test_gitlab_merge_mr_sends_sha_only_when_supplied() {
    let _lock = crate::global_env_lock();
    let server = MockServer::start().await;
    Mock::given(method("PUT"))
        .and(path(format!(
            "/api/v4/projects/{ENC}/merge_requests/7/merge"
        )))
        .respond_with(ResponseTemplate::new(200).set_body_json(json!({"iid": 7})))
        .mount(&server)
        .await;

    let (ctx, _env, _dir) = context_for(&server);
    GitLabMergeMrTool
        .execute(
            json!({"iid": 7, "sha": "abc123def456", "squash": true}),
            &ctx,
        )
        .await
        .expect("merge with sha");
    GitLabMergeMrTool
        .execute(json!({"iid": 7}), &ctx)
        .await
        .expect("merge without sha");

    let requests = server.received_requests().await.expect("requests");
    assert_eq!(requests.len(), 2);
    let with_sha = request_body(&requests[0]);
    assert_eq!(
        with_sha["sha"],
        json!("abc123def456"),
        "the merge precondition must be sent: {with_sha}"
    );
    assert_eq!(with_sha["squash"], json!(true));
    let without_sha = request_body(&requests[1]);
    assert!(
        without_sha.get("sha").is_none(),
        "an absent sha must not be invented: {without_sha}"
    );
}

#[tokio::test]
async fn test_gitlab_list_mrs_encodes_target_branch() {
    let _lock = crate::global_env_lock();
    let server = MockServer::start().await;
    Mock::given(method("GET"))
        .and(path(format!("/api/v4/projects/{ENC}/merge_requests")))
        .respond_with(ResponseTemplate::new(200).set_body_json(json!([])))
        .mount(&server)
        .await;

    let (ctx, _env, _dir) = context_for(&server);
    GitLabListMrsTool
        .execute(
            json!({"target_branch": "fix&state=all#x", "state": "opened"}),
            &ctx,
        )
        .await
        .expect("list mrs");

    let requests = server.received_requests().await.expect("requests");
    assert_eq!(requests.len(), 1);
    let query = requests[0].url.query().unwrap_or_default();
    assert!(
        query.contains("target_branch=fix%26state%3Dall%23x"),
        "target_branch must be percent-encoded: {query}"
    );
    assert!(
        !query.contains("&state=all"),
        "the branch value must not inject a state parameter: {query}"
    );
}

#[tokio::test]
async fn test_gitlab_create_mr_uses_the_branch_name_not_heads_prefix() {
    let _lock = crate::global_env_lock();
    let server = MockServer::start().await;
    Mock::given(method("POST"))
        .and(path(format!("/api/v4/projects/{ENC}/merge_requests")))
        .respond_with(ResponseTemplate::new(201).set_body_json(json!({
            "iid": 3,
            "title": "My change",
            "web_url": "https://gitlab.example.com/group/project/-/merge_requests/3"
        })))
        .mount(&server)
        .await;

    let (ctx, _env, _dir) = context_for(&server);
    // A branch and a tag with the same name: `rev-parse --abbrev-ref HEAD`
    // would print `heads/fix` here.
    git(&ctx.working_dir, &["checkout", "-q", "-b", "fix"]);
    std::fs::write(ctx.working_dir.join("fix.txt"), "fix").unwrap();
    git(&ctx.working_dir, &["add", "fix.txt"]);
    git(&ctx.working_dir, &["commit", "-q", "-m", "Fix"]);
    git(&ctx.working_dir, &["tag", "fix"]);

    GitLabCreateMrTool
        .execute(json!({"title": "My change"}), &ctx)
        .await
        .expect("create mr");

    let requests = server.received_requests().await.expect("requests");
    assert_eq!(
        request_body(&requests[0])["source_branch"],
        json!("fix"),
        "the source branch must be the plain branch name"
    );
}

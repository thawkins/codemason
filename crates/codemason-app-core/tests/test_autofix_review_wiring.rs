//! Automatic first reviews reach the Auto-fix watcher (spec `prreview` T-015;
//! FR-012, FR-019).
//!
//! The watcher starts the review itself (`codemason_agent::autofix`), but only
//! when the front end that starts it hands over a reviewer and the switch that
//! turns automatic reviews on. `App::start_autofix_watcher` and
//! `start_headless_autofix` are the two places a watcher is built, so both are
//! started here over a bound, unreviewed pull request and the review that only
//! a reviewer could have claimed is waited for. No external network call is
//! made: the forge is a local mock on `127.0.0.1`, and `vcs.github.hosts` points
//! the enterprise client at it.
//!
//! The reviewing provider is deliberately one that is not registered, so the
//! review stops at the provider check right after its claim instead of calling
//! a model: what is under test is that the watcher starts a review at all.
//!
//! `enter_project` holds the binary-wide env lock for the whole test and
//! isolates cwd and `XDG_CONFIG_HOME`; the enterprise token is set under that
//! same lock and restored on drop. Env mutation is `unsafe` in edition 2024, so
//! this target opts back in (contained to the isolation harness).

#![allow(unsafe_code)]
#![cfg(test)]
#![allow(clippy::await_holding_lock)]

mod slash_support;
mod support;

use std::net::SocketAddr;
use std::path::Path;
use std::sync::{Arc, Mutex};
use std::time::Duration;

use axum::Router;
use axum::extract::State;
use axum::http::Uri;
use axum::response::IntoResponse;
use axum::routing::{get, post};
use codemason_agent::project::{ProjectRemote, RemoteKind};
use codemason_agent::task::AgentManager;
use codemason_app_core::app::{App, start_headless_autofix};
use codemason_storage::{PrReview, PrReviewState, SessionRequest, Storage};

use slash_support::enter_project;

/// The pull request these tests are bound to, in `acme/app` at the mock host.
const PR_NUMBER: u64 = 12;

/// The provider the reviewing model names: not registered anywhere, so the
/// review ends at the provider check that follows its claim.
const UNREGISTERED_PROVIDER: &str = "nosuch";

/// Sets a process-global environment variable for the test and restores it on
/// drop. The caller holds the binary-wide env lock (`enter_project`).
struct ScopedEnv {
    key: &'static str,
    saved: Option<String>,
}

impl ScopedEnv {
    /// Sets `key` to `value`, remembering the previous value.
    fn set(key: &'static str, value: &str) -> Self {
        let saved = std::env::var(key).ok();
        // SAFETY: the caller holds the binary-wide env lock.
        unsafe { std::env::set_var(key, value) };
        Self { key, saved }
    }
}

impl Drop for ScopedEnv {
    fn drop(&mut self) {
        match self.saved.take() {
            // SAFETY: the caller holds the binary-wide env lock.
            Some(value) => unsafe { std::env::set_var(self.key, value) },
            // SAFETY: the caller holds the binary-wide env lock.
            None => unsafe { std::env::remove_var(self.key) },
        }
    }
}

/// State the mock forge shares with the test: the paths it was asked for.
#[derive(Clone)]
struct ForgeState {
    seen: Arc<Mutex<Vec<String>>>,
}

impl ForgeState {
    /// Records the path of a request the mock received.
    fn record(&self, uri: &Uri) {
        self.seen
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .push(uri.path().to_string());
    }
}

/// A local mock GitHub server: one open pull request of `acme/app` and nothing
/// outstanding on it, so the watcher's poll finds the request reviewable.
struct MockForge {
    addr: SocketAddr,
    seen: Arc<Mutex<Vec<String>>>,
}

impl MockForge {
    /// Whether the forge was asked for `path`.
    fn saw(&self, path: &str) -> bool {
        self.seen
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .iter()
            .any(|seen| seen == path)
    }
}

/// Starts the mock GitHub server answering what a watcher poll and a review
/// preparation read.
async fn spawn_forge() -> MockForge {
    async fn pull(State(state): State<ForgeState>, uri: Uri) -> impl IntoResponse {
        state.record(&uri);
        axum::Json(serde_json::json!({
            "number": PR_NUMBER,
            "state": "open",
            "merged": false,
            "merged_at": null,
            "draft": false,
            "title": "Fix the thing",
            "body": "The change.",
            "html_url": format!("https://github.com/acme/app/pull/{PR_NUMBER}"),
            "head": {
                "ref": "fix",
                "sha": "1111111111111111111111111111111111111111",
                "repo": { "full_name": "acme/app" }
            },
            "base": {
                "ref": "main",
                "sha": "2222222222222222222222222222222222222222",
                "repo": { "full_name": "acme/app" }
            },
            "mergeable": true,
            "mergeable_state": "clean",
            // Old enough that an empty CI picture is "this repository has no CI"
            // rather than "the commit's CI has not registered yet".
            "updated_at": "2020-01-01T00:00:00Z"
        }))
    }

    async fn empty_list(State(state): State<ForgeState>, uri: Uri) -> impl IntoResponse {
        state.record(&uri);
        axum::Json(serde_json::json!([]))
    }

    async fn empty_checks(State(state): State<ForgeState>, uri: Uri) -> impl IntoResponse {
        state.record(&uri);
        axum::Json(serde_json::json!({ "check_runs": [] }))
    }

    async fn empty_suites(State(state): State<ForgeState>, uri: Uri) -> impl IntoResponse {
        state.record(&uri);
        axum::Json(serde_json::json!({ "check_suites": [] }))
    }

    async fn user(State(state): State<ForgeState>, uri: Uri) -> impl IntoResponse {
        state.record(&uri);
        axum::Json(serde_json::json!({ "login": "bot" }))
    }

    async fn threads(State(state): State<ForgeState>, uri: Uri) -> impl IntoResponse {
        state.record(&uri);
        axum::Json(serde_json::json!({
            "data": { "repository": { "pullRequest": {
                "reviewThreads": {
                    "pageInfo": { "hasNextPage": false, "endCursor": null },
                    "nodes": []
                }
            } } }
        }))
    }

    let seen = Arc::new(Mutex::new(Vec::new()));
    let state = ForgeState {
        seen: Arc::clone(&seen),
    };
    let router = Router::new()
        .route("/repos/acme/app/pulls/12", get(pull))
        .route("/repos/acme/app/pulls/12/files", get(empty_list))
        .route("/repos/acme/app/pulls/12/comments", get(empty_list))
        .route("/repos/acme/app/pulls/12/reviews", get(empty_list))
        .route("/repos/acme/app/issues/12/comments", get(empty_list))
        .route(
            "/repos/acme/app/commits/{sha}/check-runs",
            get(empty_checks),
        )
        .route(
            "/repos/acme/app/commits/{sha}/check-suites",
            get(empty_suites),
        )
        .route("/repos/acme/app/commits/{sha}/statuses", get(empty_list))
        .route("/user", get(user))
        .route("/graphql", post(threads))
        .with_state(state);
    let listener = tokio::net::TcpListener::bind(("127.0.0.1", 0))
        .await
        .expect("bind mock GitHub server");
    let addr = listener.local_addr().expect("mock server addr");
    tokio::spawn(async move {
        let _ = axum::serve(listener, router).await; // INTENTIONAL: test server lifetime
    });
    MockForge { addr, seen }
}

/// The user-global config that turns automatic reviews on, points GitHub
/// Enterprise at `addr`, and names a model no provider answers to.
fn automatic_review_config(addr: SocketAddr) -> String {
    serde_json::json!({
        "vcs": {
            "review": {
                "enabled": true,
                "model": {"provider_id": UNREGISTERED_PROVIDER, "model_id": "model"}
            },
            "github": {"hosts": [{
                "host": addr.to_string(),
                "api_url": format!("http://{addr}"),
            }]}
        }
    })
    .to_string()
}

/// A scratch git checkout unique to `name` with `origin` set to `url`.
fn checkout_with_origin(name: &str, url: &str) -> std::path::PathBuf {
    let dir = support::scratch_checkout("autofix_review_wiring", name);
    let status = std::process::Command::new("git")
        .args(["remote", "add", "origin", url])
        .current_dir(&dir)
        .env("GIT_CONFIG_GLOBAL", "/dev/null")
        .env("GIT_CONFIG_SYSTEM", "/dev/null")
        .status()
        .expect("git remote add");
    assert!(status.success(), "git remote add origin {url}");
    dir
}

/// Gives `app`'s processor an `AgentManager`, which a review is run through.
fn attach_agent_manager(app: &App) {
    let manager = Arc::new(AgentManager::new(
        Arc::clone(&app.event_bus),
        Arc::clone(&app.session_processor),
        4,
        300,
    ));
    let _ = app.session_processor.agent_manager.set(manager); // INTENTIONAL: test wiring
}

/// Creates a session over `checkout`, binds it to pull request [`PR_NUMBER`] of
/// `acme/app` at `addr` with Auto-fix on, and stores the project's GitHub
/// remote (the reviewer fetches the pull request's commits from it).
fn bind_pull_request(app: &App, checkout: &Path, addr: SocketAddr) {
    let session = app
        .session_processor
        .session_manager
        .create_session(checkout.to_path_buf())
        .expect("the bound session");
    app.storage
        .set_session_request(&SessionRequest {
            session_id: session.id.clone(),
            forge: "github".to_string(),
            host: addr.to_string(),
            repo: "acme/app".to_string(),
            number: PR_NUMBER,
            title: "Fix the thing".to_string(),
            web_url: format!("https://{addr}/acme/app/pull/{PR_NUMBER}"),
            head_branch: "fix".to_string(),
            state: "open".to_string(),
        })
        .expect("bind the request");
    assert!(
        app.storage
            .set_session_autofix(&session.id, true)
            .expect("turn Auto-fix on"),
        "Auto-fix is on for the bound session"
    );
    let project_id = app
        .storage
        .session_project_id(&session.id)
        .expect("project lookup")
        .expect("the session belongs to a project");
    let remote = ProjectRemote {
        kind: RemoteKind::GitHub,
        host: addr.to_string(),
        path: "acme/app".to_string(),
        url: format!("https://{addr}/acme/app.git"),
        remote_name: "origin".to_string(),
        default_branch: Some("main".to_string()),
    };
    app.storage
        .set_project_remote(&project_id, Some(&remote.to_row()))
        .expect("the project's remote");
}

/// Waits for the review of pull request [`PR_NUMBER`] at `addr` to end, and
/// returns the row it ended with.
async fn wait_for_settled_review(storage: &Storage, addr: SocketAddr) -> PrReview {
    let host = addr.to_string();
    for _ in 0..1000 {
        let row = storage
            .last_pr_review(&host, "acme/app", PR_NUMBER)
            .expect("read the recorded reviews");
        if let Some(row) = row
            && row.state != PrReviewState::Running
        {
            return row;
        }
        tokio::time::sleep(Duration::from_millis(10)).await;
    }
    panic!("no review of #{PR_NUMBER} ended within 10 seconds");
}

/// Asserts the row is the review this test's watcher started: claimed and then
/// failed on the provider that is not registered.
fn assert_review_was_started(row: &PrReview) {
    assert_eq!(
        row.state,
        PrReviewState::Failed,
        "the review was claimed and ended, not left running: {}",
        row.detail
    );
    assert!(
        row.detail.contains("not registered"),
        "the review reached the provider check that follows its claim, so it really \
         started: {}",
        row.detail
    );
    assert_eq!(
        row.model,
        format!("{UNREGISTERED_PROVIDER}/model"),
        "FR-019: an automatic review runs on the model `vcs.review.model` names"
    );
}

#[tokio::test]
async fn test_autofix_watcher_starts_the_automatic_review_of_an_unreviewed_pull_request() {
    // FR-012: the watcher the window starts is given the reviewer, so a bound
    // open pull request from the same repository that nobody has reviewed is
    // reviewed without the user asking.
    let (_guard, _env, temp) = enter_project("{}");
    let forge = spawn_forge().await;
    let _global =
        support::GlobalConfigGuard::install(temp.path(), &automatic_review_config(forge.addr));
    let _token = ScopedEnv::set("GITHUB_ENTERPRISE_TOKEN", "ghe-test");
    // Built after the config is in place, so the app's request counts know the
    // mock host and the watcher has its credentials.
    let mut app = support::make_app();
    let checkout = checkout_with_origin(
        "app_watcher",
        &format!("https://{}/acme/app.git", forge.addr),
    );
    bind_pull_request(&app, &checkout, forge.addr);
    attach_agent_manager(&app);

    app.start_autofix_watcher();
    let row = wait_for_settled_review(&app.storage, forge.addr).await;
    assert_review_was_started(&row);
    assert!(
        forge.saw(&format!("/repos/acme/app/pulls/{PR_NUMBER}/files")),
        "the reviewer read the pull request's changed files; nothing else asks for them"
    );
}

#[tokio::test]
async fn test_headless_autofix_starts_the_automatic_review_of_an_unreviewed_pull_request() {
    // FR-012 without a window: `cdmn run` and `cdmn serve` build no `App`, so
    // the watcher they start must be given a reviewer of its own.
    let (_guard, _env, temp) = enter_project("{}");
    let forge = spawn_forge().await;
    let config_json = automatic_review_config(forge.addr);
    let _global = support::GlobalConfigGuard::install(temp.path(), &config_json);
    let _token = ScopedEnv::set("GITHUB_ENTERPRISE_TOKEN", "ghe-test");
    let app = support::make_app();
    let checkout = checkout_with_origin(
        "headless_review",
        &format!("https://{}/acme/app.git", forge.addr),
    );
    bind_pull_request(&app, &checkout, forge.addr);
    attach_agent_manager(&app);

    // The configuration a headless front end loaded at startup.
    let config: codemason_config::Config =
        serde_json::from_str(&config_json).expect("valid config JSON");
    let _handles = start_headless_autofix(
        Arc::clone(&app.storage),
        Arc::clone(&app.event_bus),
        &config,
        &app.session_processor,
    )
    .expect("an async runtime is present, so the watcher starts");

    let row = wait_for_settled_review(&app.storage, forge.addr).await;
    assert_review_was_started(&row);
    assert!(
        forge.saw(&format!("/repos/acme/app/pulls/{PR_NUMBER}/files")),
        "the reviewer read the pull request's changed files; nothing else asks for them"
    );
}

#[tokio::test]
async fn test_autofix_watcher_starts_no_review_when_the_feature_is_off() {
    // The switch is handed over with the reviewer, and it is honoured: with
    // `vcs.review.enabled` off a bound pull request is polled but not reviewed
    // (FR-016). The watch list is polled either way, so the heartbeat proves the
    // watcher ran.
    let (_guard, _env, temp) = enter_project("{}");
    let forge = spawn_forge().await;
    let config_json = serde_json::json!({
        "vcs": {
            "review": {"enabled": false},
            "github": {"hosts": [{
                "host": forge.addr.to_string(),
                "api_url": format!("http://{}", forge.addr),
            }]}
        }
    })
    .to_string();
    let _global = support::GlobalConfigGuard::install(temp.path(), &config_json);
    let _token = ScopedEnv::set("GITHUB_ENTERPRISE_TOKEN", "ghe-test");
    let mut app = support::make_app();
    let checkout = checkout_with_origin(
        "review_off",
        &format!("https://{}/acme/app.git", forge.addr),
    );
    bind_pull_request(&app, &checkout, forge.addr);
    attach_agent_manager(&app);

    app.start_autofix_watcher();
    // The poll asks for the pull request itself; it must never reach the
    // reviewer's changed-files read.
    let deadline = tokio::time::Instant::now() + Duration::from_secs(5);
    while tokio::time::Instant::now() < deadline
        && !forge.saw(&format!("/repos/acme/app/pulls/{PR_NUMBER}"))
    {
        tokio::time::sleep(Duration::from_millis(10)).await;
    }
    assert!(
        forge.saw(&format!("/repos/acme/app/pulls/{PR_NUMBER}")),
        "the watcher polled the bound request"
    );
    // Give a review that should not have been started the chance to ask for the
    // changed files before asserting that it did not.
    tokio::time::sleep(Duration::from_millis(250)).await;
    assert!(
        !forge.saw(&format!("/repos/acme/app/pulls/{PR_NUMBER}/files")),
        "no review was started while vcs.review.enabled is off"
    );
    assert!(
        app.storage
            .last_pr_review(&forge.addr.to_string(), "acme/app", PR_NUMBER)
            .expect("read")
            .is_none(),
        "no review row was claimed while the feature is off"
    );
}

#[tokio::test]
async fn test_a_watcher_started_before_the_agent_manager_has_no_reviewer() {
    // **Merge it** asks whether the running watcher can start an automatic
    // review (spec `prreview` FR-033). A watcher started before the agent
    // manager is running is handed no reviewer, and attaching the manager later
    // does not give it one: the review engine answering afterwards must not be
    // taken for the watcher being able to review.
    let (_guard, _env, temp) = enter_project("{}");
    let forge = spawn_forge().await;
    let _global =
        support::GlobalConfigGuard::install(temp.path(), &automatic_review_config(forge.addr));
    let _token = ScopedEnv::set("GITHUB_ENTERPRISE_TOKEN", "ghe-test");
    let mut app = support::make_app();

    app.start_autofix_watcher();
    assert!(
        !app.autofix_reviewer_wired,
        "no reviewer was wired into a watcher started before the agent manager"
    );
    assert!(app.autofix_wake.is_some(), "the watcher is running");

    attach_agent_manager(&app);
    assert!(
        !app.autofix_reviewer_wired,
        "the running watcher still has no reviewer, so it reviews nothing"
    );
}

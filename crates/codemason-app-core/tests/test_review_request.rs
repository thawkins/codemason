//! `/review [<number or URL>]`: the on-demand review request (spec `prreview`
//! T-011; FR-010, FR-014, FR-016, FR-017, FR-019, FR-025).
//!
//! The refusals need no network. The tests that let a review reach the forge
//! start a local mock GitHub server on `127.0.0.1` and point `vcs.github.hosts`
//! at it, so no external network call is made and no `github.com` token is used.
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

use codemason_agent::event::Event;
use codemason_agent::task::AgentManager;
use codemason_app_core::app::{App, UiCommand};
use codemason_app_core::status_text;
use codemason_storage::{PrReviewClaimMode, PrReviewState, SessionRequest};

use slash_support::{app_with_session, enter_project};

/// The model the focused session runs on when no reviewing model is configured.
const MAIN_MODEL: &str = "anthropic/claude-sonnet-4";

/// The text of the last chat message.
fn last_text(app: &App) -> String {
    app.session
        .messages
        .last()
        .map(|m| m.text_content())
        .unwrap_or_default()
}

/// An app whose focused session is open and runs on [`MAIN_MODEL`].
fn app_on_main_model() -> App {
    let mut app = app_with_session();
    app.session.selected_model = Some(MAIN_MODEL.to_string());
    app
}

/// Wire an `AgentManager` into `app`'s processor without opening another
/// session, so the focused session and its model stay as the test set them.
fn attach_agent_manager(app: &App) {
    let manager = Arc::new(AgentManager::new(
        Arc::clone(&app.event_bus),
        Arc::clone(&app.session_processor),
        4,
        5,
    ));
    let _ = app.session_processor.agent_manager.set(manager); // INTENTIONAL: test wiring
}

/// A scratch git checkout unique to `name` with `origin` set to `url`.
fn checkout_with_origin(name: &str, url: &str) -> std::path::PathBuf {
    let dir = support::scratch_checkout("review_request", name);
    add_origin(&dir, url);
    dir
}

/// Adds `origin` `url` to the checkout at `dir`.
fn add_origin(dir: &Path, url: &str) {
    let status = std::process::Command::new("git")
        .args(["remote", "add", "origin", url])
        .current_dir(dir)
        .env("GIT_CONFIG_GLOBAL", "/dev/null")
        .env("GIT_CONFIG_SYSTEM", "/dev/null")
        .status()
        .expect("git remote add");
    assert!(status.success(), "git remote add origin {url}");
}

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

    /// Removes `key` for the test, remembering the previous value.
    fn remove(key: &'static str) -> Self {
        let saved = std::env::var(key).ok();
        // SAFETY: the caller holds the binary-wide env lock.
        unsafe { std::env::remove_var(key) };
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

/// State shared by the mock server's handlers.
#[derive(Clone)]
struct PullState {
    seen: Arc<Mutex<Vec<String>>>,
    gate: Arc<tokio::sync::Notify>,
}

/// A local mock GitHub server answering one pull request of `acme/app`, the
/// paths it was asked for, and the gate that holds its answer until the test
/// has seen `/review` return.
struct MockPull {
    addr: SocketAddr,
    seen: Arc<Mutex<Vec<String>>>,
    gate: Arc<tokio::sync::Notify>,
}

/// Starts a mock GitHub server whose pull request #12 of `acme/app` is in
/// `state` (`open` carries the head/base commits the review reads).
async fn spawn_pull_server(state: &'static str) -> MockPull {
    use axum::extract::State;
    use axum::response::IntoResponse;
    use axum::routing::get;

    async fn pull(State(state): State<PullState>, uri: axum::http::Uri) -> impl IntoResponse {
        state
            .seen
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .push(uri.path().to_string());
        state.gate.notified().await;
        axum::Json(serde_json::json!({
            "number": 12,
            "state": "open",
            "merged": false,
            "title": "Fix the thing",
            "body": "The change.",
            "head": {
                "sha": "1111111111111111111111111111111111111111",
                "ref": "fix"
            },
            "base": {
                "sha": "2222222222222222222222222222222222222222",
                "ref": "main"
            }
        }))
    }

    async fn files(State(state): State<PullState>, uri: axum::http::Uri) -> impl IntoResponse {
        state
            .seen
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .push(uri.path().to_string());
        axum::Json(serde_json::json!([]))
    }

    async fn closed(
        State((state, pull_state)): State<(PullState, &'static str)>,
        uri: axum::http::Uri,
    ) -> impl IntoResponse {
        state
            .seen
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .push(uri.path().to_string());
        state.gate.notified().await;
        axum::Json(serde_json::json!({
            "number": 12,
            "state": pull_state,
            "merged": false,
            "title": "Already closed",
            "body": ""
        }))
    }

    let seen = Arc::new(Mutex::new(Vec::new()));
    let gate = Arc::new(tokio::sync::Notify::new());
    let pull_state = PullState {
        seen: Arc::clone(&seen),
        gate: Arc::clone(&gate),
    };
    let router = if state == "open" {
        axum::Router::new()
            .route("/repos/acme/app/pulls/12", get(pull))
            .route("/repos/acme/app/pulls/12/files", get(files))
            .with_state(pull_state)
    } else {
        axum::Router::new()
            .route("/repos/acme/app/pulls/12", get(closed))
            .with_state((pull_state, state))
    };
    let listener = tokio::net::TcpListener::bind(("127.0.0.1", 0))
        .await
        .expect("bind mock GitHub server");
    let addr = listener.local_addr().expect("mock server addr");
    tokio::spawn(async move {
        let _ = axum::serve(listener, router).await; // INTENTIONAL: test server lifetime
    });
    MockPull { addr, seen, gate }
}

/// The user-global config that turns reviews on and points GitHub Enterprise
/// at `addr`.
fn review_on_config(addr: SocketAddr) -> String {
    serde_json::json!({
        "vcs": {
            "review": {"enabled": true},
            "github": {"hosts": [{
                "host": addr.to_string(),
                "api_url": format!("http://{addr}"),
            }]},
        }
    })
    .to_string()
}

/// Waits for the `AgentNotice` in `session_id` that contains `needle`.
async fn wait_for_notice(
    rx: &mut tokio::sync::broadcast::Receiver<Event>,
    session_id: &str,
    needle: &str,
) -> String {
    let deadline = tokio::time::Instant::now() + std::time::Duration::from_secs(20);
    loop {
        let remaining = deadline.saturating_duration_since(tokio::time::Instant::now());
        let received = match tokio::time::timeout(remaining, rx.recv()).await {
            Ok(received) => received,
            Err(elapsed) => {
                panic!("no notice containing {needle:?} arrived within 20 seconds: {elapsed}")
            }
        };
        match received {
            Ok(Event::AgentNotice {
                session_id: id,
                message,
            }) if id == session_id && message.contains(needle) => return message,
            Ok(_) => {}
            Err(tokio::sync::broadcast::error::RecvError::Lagged(_)) => {}
            Err(e) => panic!("event bus closed before the notice arrived: {e}"),
        }
    }
}

#[tokio::test]
async fn test_review_request_without_a_remote_reports_it() {
    let (_guard, _env, temp) = enter_project("{}");
    let _global =
        support::GlobalConfigGuard::install(temp.path(), r#"{"vcs":{"review":{"enabled":true}}}"#);
    let mut app = app_on_main_model();
    // A real git checkout with no origin: the fixture directory's placeholder
    // `.git` would let git discover this repository's own remote instead.
    app.session.directory = support::scratch_checkout("review_request", "no_remote");

    app.execute_slash_command("/review 12").await;
    let text = last_text(&app);
    assert!(
        text.contains("has no GitHub remote"),
        "a project without a remote is refused before any review starts: {text}"
    );
    assert!(text.contains("[err]"), "{text}");
}

#[tokio::test]
async fn test_review_request_without_a_binding_names_the_number_form() {
    let (_guard, _env, temp) = enter_project("{}");
    let _global =
        support::GlobalConfigGuard::install(temp.path(), r#"{"vcs":{"review":{"enabled":true}}}"#);
    let mut app = app_on_main_model();
    app.session.directory = checkout_with_origin("unbound", "https://github.com/acme/app.git");

    // FR-010: with no argument and no binding, the reply names `/review <number>`.
    app.execute_slash_command("/review").await;
    let text = last_text(&app);
    assert!(
        text.contains("not bound to a pull request"),
        "an unbound session is told it has no bound pull request: {text}"
    );
    assert!(text.contains("`/review <number>`"), "{text}");
}

#[tokio::test]
async fn test_review_request_without_credentials_reports_it_and_asks_nothing() {
    let (_guard, _env, temp) = enter_project("{}");
    let mock = spawn_pull_server("open").await;
    let _global = support::GlobalConfigGuard::install(temp.path(), &review_on_config(mock.addr));
    // An enterprise host uses only its own token: neither a github.com token nor
    // the `gh` CLI is ever sent to it, so with none set there are no credentials.
    let _saved = ScopedEnv::remove("GITHUB_ENTERPRISE_TOKEN");
    let _saved_legacy = ScopedEnv::remove("GH_ENTERPRISE_TOKEN");
    let mut app = app_on_main_model();
    app.session.directory =
        checkout_with_origin("no_creds", &format!("https://{}/acme/app.git", mock.addr));

    app.execute_slash_command("/review 12").await;
    let text = last_text(&app);
    assert!(
        text.contains(&format!("no github credentials for {}", mock.addr)),
        "no credentials is reported, not a silent no-op: {text}"
    );
    assert!(
        mock.seen
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .is_empty(),
        "no request reaches the forge without credentials"
    );
    assert!(
        app.storage
            .last_pr_review(&mock.addr.to_string(), "acme/app", 12)
            .expect("read")
            .is_none(),
        "no review row is written without credentials"
    );
}

#[tokio::test]
async fn test_review_request_url_of_another_repository_is_refused() {
    let (_guard, _env, temp) = enter_project("{}");
    let _global =
        support::GlobalConfigGuard::install(temp.path(), r#"{"vcs":{"review":{"enabled":true}}}"#);
    let mut app = app_on_main_model();
    app.session.directory = checkout_with_origin("other_url", "https://github.com/acme/app.git");

    app.execute_slash_command("/review https://github.com/other/app/pull/3")
        .await;
    let text = last_text(&app);
    assert!(
        text.contains("is not a pull request of acme/app"),
        "a URL of another repository is refused: {text}"
    );
    assert!(text.contains("[err]"), "{text}");
}

#[tokio::test]
async fn test_review_request_on_a_gitlab_remote_is_refused() {
    let (_guard, _env, temp) = enter_project("{}");
    let _global =
        support::GlobalConfigGuard::install(temp.path(), r#"{"vcs":{"review":{"enabled":true}}}"#);
    let mut app = app_on_main_model();
    app.session.directory =
        checkout_with_origin("gitlab", "https://gitlab.example.com/group/project.git");

    app.execute_slash_command("/review 12").await;
    let text = last_text(&app);
    assert!(
        text.contains("merge request !12 is a GitLab request"),
        "a GitLab merge request is refused (FR-025): {text}"
    );
    assert!(
        app.storage
            .last_pr_review("gitlab.example.com", "group/project", 12)
            .expect("read")
            .is_none(),
        "a refused GitLab request leaves no review row"
    );

    // The same refusal comes from a binding when no number is given.
    let session_id = app.session.session_id.clone().expect("session id");
    app.storage
        .set_session_request(&SessionRequest {
            session_id,
            forge: "gitlab".to_string(),
            host: "gitlab.example.com".to_string(),
            repo: "group/project".to_string(),
            number: 5,
            title: "Fix the thing".to_string(),
            web_url: "https://gitlab.example.com/group/project/-/merge_requests/5".to_string(),
            head_branch: "fix".to_string(),
            state: "open".to_string(),
        })
        .expect("bind session");
    app.execute_slash_command("/review").await;
    let text = last_text(&app);
    assert!(
        text.contains("merge request !5 is a GitLab request"),
        "a bound GitLab merge request is refused too: {text}"
    );
}

#[tokio::test]
async fn test_review_request_bound_to_another_repository_is_refused() {
    let (_guard, _env, temp) = enter_project("{}");
    let _global =
        support::GlobalConfigGuard::install(temp.path(), r#"{"vcs":{"review":{"enabled":true}}}"#);
    let mut app = app_on_main_model();
    app.session.directory = checkout_with_origin("bound_other", "https://github.com/acme/app.git");
    let session_id = app.session.session_id.clone().expect("session id");
    app.storage
        .set_session_request(&SessionRequest {
            session_id,
            forge: "github".to_string(),
            host: "github.com".to_string(),
            repo: "other/app".to_string(),
            number: 9,
            title: "Elsewhere".to_string(),
            web_url: "https://github.com/other/app/pull/9".to_string(),
            head_branch: "fix".to_string(),
            state: "open".to_string(),
        })
        .expect("bind session");

    app.execute_slash_command("/review").await;
    let text = last_text(&app);
    assert!(
        text.contains("PR #9 of other/app"),
        "the bound request is named: {text}"
    );
    assert!(
        text.contains("not a pull request of acme/app"),
        "a binding of another repository is refused rather than reviewed against this checkout: \
         {text}"
    );
}

/// Executes `/review 12` against `app` whose session is a scratch checkout at
/// `checkout`, and waits for the notice containing `needle` that the review
/// publishes when it ends.
///
/// The mock forge holds its answer until `gate` is notified, which happens only
/// after `/review` has returned: a review run on the caller's thread would hang
/// here and fail the test instead of passing by timing.
async fn run_review_against(
    app: &mut App,
    checkout: std::path::PathBuf,
    needle: &str,
    gate: Arc<tokio::sync::Notify>,
) -> String {
    app.session.directory = checkout;
    attach_agent_manager(app);
    let session_id = app.session.session_id.clone().expect("session id");
    let mut rx = app.event_bus.subscribe();
    tokio::time::timeout(
        std::time::Duration::from_secs(5),
        app.execute_slash_command("/review 12"),
    )
    .await
    .expect("/review returned without waiting for the forge");
    let reply = last_text(app);
    assert!(
        reply.contains("Reviewing PR #12 of acme/app"),
        "the immediate reply names the request: {reply}"
    );
    gate.notify_one();
    // The command returned at once (the review runs on its own task); the
    // notice lands when the review ends.
    wait_for_notice(&mut rx, &session_id, needle).await
}

#[tokio::test]
async fn test_review_request_runs_off_the_ui_thread_and_reports_a_closed_pull_request() {
    let (_guard, _env, temp) = enter_project("{}");
    let mock = spawn_pull_server("closed").await;
    let _global = support::GlobalConfigGuard::install(temp.path(), &review_on_config(mock.addr));
    let mut app = app_on_main_model();
    let checkout = checkout_with_origin("closed", &format!("https://{}/acme/app.git", mock.addr));
    let _token = ScopedEnv::set("GITHUB_ENTERPRISE_TOKEN", "ghe-test");

    let notice = run_review_against(
        &mut app,
        checkout,
        "review not started",
        Arc::clone(&mock.gate),
    )
    .await;
    assert!(
        notice.contains("review not started"),
        "a closed pull request is not started and the notice says so: {notice}"
    );
    assert!(notice.contains("not open"), "{notice}");
    assert!(
        mock.seen
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .iter()
            .any(|path| path == "/repos/acme/app/pulls/12"),
        "the review's own task asked the forge for the pull request"
    );
    assert!(
        app.storage
            .last_pr_review(&mock.addr.to_string(), "acme/app", 12)
            .expect("read")
            .is_none(),
        "nothing is claimed for a request that cannot be reviewed"
    );
}

#[tokio::test]
async fn test_review_request_runs_on_the_session_model_and_records_the_claim() {
    let (_guard, _env, temp) = enter_project("{}");
    let mock = spawn_pull_server("open").await;
    let _global = support::GlobalConfigGuard::install(temp.path(), &review_on_config(mock.addr));
    let mut app = app_on_main_model();
    let checkout = checkout_with_origin("open", &format!("https://{}/acme/app.git", mock.addr));
    let _token = ScopedEnv::set("GITHUB_ENTERPRISE_TOKEN", "ghe-test");

    let notice =
        run_review_against(&mut app, checkout, "review failed", Arc::clone(&mock.gate)).await;
    // FR-019: with no `vcs.review.model`, the review claimed on the session's
    // own model. It then fails before running because that provider has no key
    // (FR-026), and the notice names `/review 12` as the way to try again.
    assert!(
        notice.contains("review failed"),
        "the claimed review that could not run reports the failure: {notice}"
    );
    assert!(notice.contains("has no usable key"), "{notice}");
    assert!(
        notice.contains("Run `/review 12` to try again."),
        "{notice}"
    );
    let row = app
        .storage
        .last_pr_review(&mock.addr.to_string(), "acme/app", 12)
        .expect("read")
        .expect("the review was claimed and recorded");
    assert_eq!(row.state, PrReviewState::Failed);
    assert_eq!(
        row.model, MAIN_MODEL,
        "the main model of the focused session is the model in effect"
    );
}

#[tokio::test]
async fn test_review_request_refuses_a_pull_request_already_running() {
    let (_guard, _env, temp) = enter_project("{}");
    let mock = spawn_pull_server("open").await;
    let _global = support::GlobalConfigGuard::install(temp.path(), &review_on_config(mock.addr));
    let mut app = app_on_main_model();
    let checkout = checkout_with_origin("running", &format!("https://{}/acme/app.git", mock.addr));
    let _token = ScopedEnv::set("GITHUB_ENTERPRISE_TOKEN", "ghe-test");

    // FR-017: another review of the same pull request is already running.
    app.storage
        .claim_pr_review(
            &mock.addr.to_string(),
            "acme/app",
            12,
            "1111111111111111111111111111111111111111",
            "anthropic/claude-sonnet-4",
            PrReviewClaimMode::OnDemand,
        )
        .expect("claim")
        .expect("the first review claims the pull request");

    let notice = run_review_against(
        &mut app,
        checkout,
        "review not started",
        Arc::clone(&mock.gate),
    )
    .await;
    assert!(
        notice.contains("a review of pull request #12 is already running"),
        "a second review is refused, not queued: {notice}"
    );
}

#[tokio::test]
async fn test_review_request_takes_over_a_review_whose_process_is_gone() {
    let (_guard, _env, temp) = enter_project("{}");
    let mock = spawn_pull_server("open").await;
    let _global = support::GlobalConfigGuard::install(temp.path(), &review_on_config(mock.addr));
    let mut app = app_on_main_model();
    let checkout =
        checkout_with_origin("dead_owner", &format!("https://{}/acme/app.git", mock.addr));
    let _token = ScopedEnv::set("GITHUB_ENTERPRISE_TOKEN", "ghe-test");

    // FR-017: a running row left behind by a process that has ended (a crash or
    // a kill) is abandoned at once, not refused for the rest of the window.
    let stale = app
        .storage
        .claim_pr_review(
            &mock.addr.to_string(),
            "acme/app",
            12,
            "1111111111111111111111111111111111111111",
            "anthropic/claude-sonnet-4",
            PrReviewClaimMode::OnDemand,
        )
        .expect("claim")
        .expect("the pull request is free");
    let (prefix, _) = stale
        .owner
        .rsplit_once(':')
        .expect("the owner identity has a start time");
    app.storage
        .set_pr_review_owner_for_test(
            &mock.addr.to_string(),
            "acme/app",
            12,
            &stale.started_at,
            &format!("{prefix}:1"),
        )
        .expect("rewrite the owner to a dead process");

    let notice =
        run_review_against(&mut app, checkout, "review failed", Arc::clone(&mock.gate)).await;
    assert!(
        notice.contains("has no usable key"),
        "the dead review was taken over and the new one ran: {notice}"
    );
    let row = app
        .storage
        .last_pr_review(&mock.addr.to_string(), "acme/app", 12)
        .expect("read")
        .expect("a row is recorded");
    assert_ne!(
        row.started_at, stale.started_at,
        "the dead claim was replaced by a fresh one"
    );
}

/// Binds `app`'s focused session to pull request `number` of `repo` on `host`.
fn bind(app: &App, host: &str, repo: &str, number: u64) {
    let session_id = app.session.session_id.clone().expect("session id");
    app.storage
        .set_session_request(&SessionRequest {
            session_id,
            forge: "github".to_string(),
            host: host.to_string(),
            repo: repo.to_string(),
            number,
            title: "A change".to_string(),
            web_url: format!("https://{host}/{repo}/pull/{number}"),
            head_branch: "fix".to_string(),
            state: "open".to_string(),
        })
        .expect("bind session");
}

#[tokio::test]
async fn test_review_it_command_turns_reviews_on_and_reviews_the_bound_request() {
    let (_guard, _env, temp) = enter_project("{}");
    let mock = spawn_pull_server("open").await;
    let _global = support::GlobalConfigGuard::install(
        temp.path(),
        &serde_json::json!({
            "vcs": {
                "github": {"hosts": [{
                    "host": mock.addr.to_string(),
                    "api_url": format!("http://{}", mock.addr),
                }]},
            }
        })
        .to_string(),
    );
    let _token = ScopedEnv::set("GITHUB_ENTERPRISE_TOKEN", "ghe-test");
    let mut app = app_on_main_model();
    app.session.directory =
        checkout_with_origin("off_ribbon", &format!("https://{}/acme/app.git", mock.addr));
    bind(&app, &mock.addr.to_string(), "acme/app", 12);
    attach_agent_manager(&app);
    let session_id = app.session.session_id.clone().expect("session id");
    let mut rx = app.event_bus.subscribe();

    // Review it is a deliberate request to review, so with reviews off it
    // saves the switch as on first and then runs the review, instead of
    // answering with the `/review on` hint a typed `/review` request gives.
    tokio::time::timeout(
        std::time::Duration::from_secs(5),
        app.run_ui_command(UiCommand::ReviewIt),
    )
    .await
    .expect("Review it returned without waiting for the forge");

    let transcript = app
        .session
        .messages
        .iter()
        .map(|m| m.text_content())
        .collect::<Vec<_>>()
        .join("\n");
    assert!(
        transcript.contains("PR review is **on**"),
        "turning reviews on is reported: {transcript}"
    );
    let reply = last_text(&app);
    assert!(
        reply.contains("Reviewing PR #12 of acme/app"),
        "the review starts after reviews are turned on: {reply}"
    );
    assert_eq!(app.status, status_text::review("request"));
    let written = std::fs::read_to_string(temp.path().join(".config/codemason/codemason.json"))
        .expect("global config written");
    let config: serde_json::Value = serde_json::from_str(&written).expect("config json");
    assert_eq!(
        config["vcs"]["review"]["enabled"],
        serde_json::json!(true),
        "the switch is saved to the user-global config: {written}"
    );

    mock.gate.notify_one();
    let notice = wait_for_notice(&mut rx, &session_id, "review failed").await;
    assert!(notice.contains("has no usable key"), "{notice}");
}

#[tokio::test]
async fn test_review_it_command_reviews_the_bound_request() {
    let (_guard, _env, temp) = enter_project("{}");
    let mock = spawn_pull_server("open").await;
    let _global = support::GlobalConfigGuard::install(temp.path(), &review_on_config(mock.addr));
    let _token = ScopedEnv::set("GITHUB_ENTERPRISE_TOKEN", "ghe-test");
    let mut app = app_on_main_model();
    app.session.directory = checkout_with_origin(
        "bound_ribbon",
        &format!("https://{}/acme/app.git", mock.addr),
    );
    bind(&app, &mock.addr.to_string(), "acme/app", 12);
    attach_agent_manager(&app);
    let session_id = app.session.session_id.clone().expect("session id");
    let mut rx = app.event_bus.subscribe();

    // The mock holds its answer until the gate is notified, so a press that
    // waited for the forge would hang here and fail the test.
    tokio::time::timeout(
        std::time::Duration::from_secs(5),
        app.run_ui_command(UiCommand::ReviewIt),
    )
    .await
    .expect("Review it returned without waiting for the forge");
    let reply = last_text(&app);
    assert!(
        reply.contains("Reviewing PR #12 of acme/app"),
        "the immediate reply names the bound request: {reply}"
    );
    assert_eq!(app.status, status_text::review("request"));
    mock.gate.notify_one();
    let notice = wait_for_notice(&mut rx, &session_id, "review failed").await;
    assert!(notice.contains("has no usable key"), "{notice}");
    let row = app
        .storage
        .last_pr_review(&mock.addr.to_string(), "acme/app", 12)
        .expect("read")
        .expect("the review was claimed and recorded");
    assert_eq!(row.state, PrReviewState::Failed);
    assert_eq!(row.model, MAIN_MODEL);
}

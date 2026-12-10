//! Tests for the Agent ribbon's **Check it** entry
//! (`codemason_app_core::app::UiCommand::CheckIt`): it asks the focused session
//! to check the pull request (or merge request) that session is bound to.
//!
//! Every refusal - no session, no binding, an unreadable binding, a request that
//! is no longer open - must raise the alert box instead of injecting a turn, and
//! must leave the session untouched. An accepted press injects one fixed
//! instruction and says which request it is about.

#[path = "support/mod.rs"]
mod support;

use codemason_app_core::app::App;
use codemason_app_core::app::UiCommand;
use codemason_app_core::app::check_it::{
    CHECK_IT_NOTICE_TITLE, CHECK_IT_PROMPT, CHECK_IT_REFUSED_TITLE, check_it_notice,
};
use codemason_storage::SessionRequest;

/// An app with one focused session in the scratch tree, bound to `request`.
fn app_bound_to(request: Option<SessionRequest>) -> App {
    let mut app = support::make_app();
    let dir = std::path::Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("../../target/temp/check_it")
        .join("session");
    let _ = std::fs::remove_dir_all(&dir); // INTENTIONAL: the fixture may not exist yet
    std::fs::create_dir_all(&dir).expect("fixture dir");
    let session = app
        .session_processor
        .session_manager
        .create_session(dir.clone())
        .expect("session");
    app.session.session_id = Some(session.id.clone());
    app.session.directory = dir.clone();
    app.cwd_path = dir;
    if let Some(request) = request {
        app.storage
            .bind_session_request(
                &SessionRequest {
                    session_id: session.id,
                    ..request
                },
                false,
            )
            .expect("bind");
    }
    app
}

/// The request a session is bound to, in `state`.
fn request(state: &str) -> SessionRequest {
    SessionRequest {
        session_id: String::new(),
        forge: "github".to_string(),
        host: "github.com".to_string(),
        repo: "owner/name".to_string(),
        number: 12,
        title: "Add the check entry".to_string(),
        web_url: "https://github.com/owner/name/pull/12".to_string(),
        head_branch: "feature/check-it".to_string(),
        state: state.to_string(),
    }
}

/// The alert box currently on screen: `(title, body)`.
fn alert(app: &App) -> (String, String) {
    assert!(app.notice_open, "no alert box was raised: {:?}", app.status);
    (app.notice_title.clone(), app.notice_message.clone())
}

#[tokio::test]
async fn test_check_it_alerts_when_no_session_is_open() {
    let mut app = support::make_app();
    app.session.session_id = None;

    app.run_ui_command(UiCommand::CheckIt).await;

    let (title, body) = alert(&app);
    assert_eq!(title, CHECK_IT_REFUSED_TITLE);
    assert!(body.contains("No session is open"), "{body}");
}

#[tokio::test]
async fn test_check_it_alerts_when_the_session_has_no_request() {
    let mut app = app_bound_to(None);

    app.run_ui_command(UiCommand::CheckIt).await;

    let (title, body) = alert(&app);
    assert_eq!(title, CHECK_IT_REFUSED_TITLE);
    assert!(body.contains("not bound to a pull request"), "{body}");
    // The alert names the entry that opens and binds one, so the answer is
    // actionable rather than only a refusal.
    assert!(body.contains("Wrap it"), "{body}");
    assert!(app.session.messages.is_empty(), "no turn was started");
    assert_eq!(app.input_queue_len(), 0, "nothing was queued");
}

#[tokio::test]
async fn test_check_it_refuses_a_request_that_is_not_open() {
    for state in ["merged", "closed"] {
        let mut app = app_bound_to(Some(request(state)));

        app.run_ui_command(UiCommand::CheckIt).await;

        let (title, body) = alert(&app);
        assert_eq!(title, CHECK_IT_REFUSED_TITLE);
        assert!(body.contains("PR #12"), "{body}");
        assert!(body.contains(state), "the state is named: {body}");
        assert!(body.contains("nothing to check"), "{body}");
        assert!(app.session.messages.is_empty(), "no turn was started");
        assert_eq!(app.input_queue_len(), 0, "nothing was queued");
    }
}

#[tokio::test]
async fn test_check_it_injects_the_check_prompt_and_says_so() {
    let mut app = app_bound_to(Some(request("open")));
    // INTENTIONAL: the prompt is what the session records; the turn it opens has
    // no provider in this fixture and reports that on its own.
    app.session.selected_model = Some("unregistered-test-model".to_string());
    let before = app.session.messages.len();

    app.run_ui_command(UiCommand::CheckIt).await;

    let last = app.session.messages.last().expect("the injected message");
    assert_eq!(app.session.messages.len(), before + 1);
    assert_eq!(last.text_content(), CHECK_IT_PROMPT);
    // The instruction is the app's, not the reader's: it never joins the input
    // history that Up/Down recall walks.
    assert!(
        !app.input_history.iter().any(|h| h == CHECK_IT_PROMPT),
        "the injected instruction is not a recalled prompt"
    );
    // The press also says what it started, naming the request it is about.
    let (title, body) = alert(&app);
    assert_eq!(title, CHECK_IT_NOTICE_TITLE);
    assert_eq!(body, check_it_notice(&request("open")));
    assert!(
        body.contains("PR #12") && body.contains("owner/name"),
        "{body}"
    );
    assert_eq!(
        app.notice_detail.as_deref(),
        Some("https://github.com/owner/name/pull/12"),
        "the alert carries the request's URL"
    );
}

#[tokio::test]
async fn test_check_it_queues_behind_a_running_turn() {
    let mut app = app_bound_to(Some(request("open")));
    app.session.is_processing = true;
    let before = app.session.messages.len();

    app.run_ui_command(UiCommand::CheckIt).await;

    assert_eq!(app.input_queue_len(), 1, "the instruction is queued");
    assert_eq!(app.session.messages.len(), before, "no turn was started");
    let queued = app.session.input_queue.front().expect("queued entry");
    assert_eq!(queued.text, CHECK_IT_PROMPT);
    // The press still says what it did, so the queued check is not silent.
    let (title, _) = alert(&app);
    assert_eq!(title, CHECK_IT_NOTICE_TITLE);
}

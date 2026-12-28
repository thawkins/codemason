//! Tests for the Agent ribbon's **Check it** entry
//! (`codemason_app_core::app::UiCommand::CheckIt`): it asks the focused session
//! to check the pull request (or merge request) that session is bound to.
//!
//! Every refusal - no session, no binding, an unreadable binding, a request that
//! is not open, a forge that cannot be asked, a full input queue - must raise the
//! alert box instead of injecting a turn, and must leave the session untouched.
//! An accepted press injects one fixed instruction and says which request it is
//! about.
//!
//! The press reads the request from its forge on the runtime, so the accepted
//! path is driven here the way `test_merge_it` drives **Merge it**: the finished
//! verdict is deposited in `App::check_it_check` and applied by
//! `App::poll_check_it_result`, which is the seam the UI thread uses.

#[path = "support/mod.rs"]
mod support;

use codemason_app_core::app::App;
use codemason_app_core::app::UiCommand;
use codemason_app_core::app::check_it::{
    CHECK_IT_NOTICE_TITLE, CHECK_IT_PROMPT, CHECK_IT_REFUSED_TITLE, CheckItCheck, CheckItResult,
    check_it_notice,
};
use codemason_app_core::app::{MessageOrigin, QueuedInput};
use codemason_app_core::status_text;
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

/// The request a session is bound to, on `host`, in `state`.
///
/// A host nothing can have credentials for is how a test says "this forge cannot
/// be asked" without depending on whether the machine running it happens to have
/// a token for `github.com`.
fn request_on(host: &str, state: &str) -> SessionRequest {
    SessionRequest {
        host: host.to_string(),
        ..request(state)
    }
}

/// Rebind the focused session to `state`, as a forge that moved on would leave
/// the row for a session that never rebinds it by hand.
fn rebind(app: &App, state: &str) {
    let session_id = app.session.session_id.clone().expect("session");
    app.storage
        .bind_session_request(
            &SessionRequest {
                session_id,
                ..request(state)
            },
            false,
        )
        .expect("rebind");
}

/// The alert box currently on screen: `(title, body)`.
fn alert(app: &App) -> (String, String) {
    assert!(app.notice_open, "no alert box was raised: {:?}", app.status);
    (app.notice_title.clone(), app.notice_message.clone())
}

/// Stand in for the worker a press spawned: deposit its finished verdict for the
/// focused session.
fn deposit(app: &App, result: CheckItResult) {
    let session_id = app.session.session_id.clone().expect("session");
    let mut guard = app.check_it_check.lock().expect("check_it_check");
    *guard = Some(CheckItCheck { session_id, result });
}

/// The verdict an accepted press produces for the bound request.
fn accepted() -> CheckItResult {
    CheckItResult::Accepted {
        notice: check_it_notice(&request("open")),
        url: "https://github.com/owner/name/pull/12".to_string(),
    }
}

/// Push a **Check it** instruction onto the input queue, as a press taken while
/// a turn was running would.
fn queue_check(app: &mut App) {
    app.session.input_queue.push_back(QueuedInput {
        text: CHECK_IT_PROMPT.to_string(),
        image_paths: Vec::new(),
        origin: MessageOrigin::CheckIt,
    });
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
    // The binding itself already says the request is closed, so the press
    // refuses without a round trip: there is nothing for the forge to add.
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
async fn test_check_it_refuses_a_request_it_cannot_read_from_the_forge() {
    // The binding reads `open`, so the press has to ask the forge - and nothing
    // can have credentials for this host. The press must refuse rather than start
    // a check the model would have to guess at.
    let mut app = app_bound_to(Some(request_on("github.example.invalid", "open")));

    app.run_ui_command(UiCommand::CheckIt).await;

    let (title, body) = alert(&app);
    assert_eq!(title, CHECK_IT_REFUSED_TITLE);
    assert!(
        body.contains("credentials"),
        "the refusal names the missing credentials: {body}"
    );
    assert!(
        body.contains("github.example.invalid"),
        "the refusal names the host it could not ask: {body}"
    );
    assert!(app.session.messages.is_empty(), "no turn was started");
    assert_eq!(app.input_queue_len(), 0, "nothing was queued");
}

#[tokio::test]
async fn test_check_it_injects_the_check_prompt_and_says_so() {
    let mut app = app_bound_to(Some(request("open")));
    // INTENTIONAL: the prompt is what the session records; the turn it opens has
    // no provider in this fixture and reports that on its own.
    app.session.selected_model = Some("unregistered-test-model".to_string());
    let before = app.session.messages.len();
    deposit(&app, accepted());

    assert!(app.poll_check_it_result(), "the finished press is applied");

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
    deposit(&app, accepted());

    app.poll_check_it_result();

    assert_eq!(app.input_queue_len(), 1, "the instruction is queued");
    assert_eq!(app.session.messages.len(), before, "no turn was started");
    let queued = app.session.input_queue.front().expect("queued entry");
    assert_eq!(queued.text, CHECK_IT_PROMPT);
    // The press still says what it did, so the queued check is not silent.
    let (title, _) = alert(&app);
    assert_eq!(title, CHECK_IT_NOTICE_TITLE);
}

#[tokio::test]
async fn test_check_it_refuses_when_the_queue_is_full() {
    // A full queue means the instruction was neither started nor queued, so the
    // press must not claim a check is on its way.
    let mut app = app_bound_to(Some(request("open")));
    app.session.is_processing = true;
    app.input_queue_capacity = 1;
    queue_check(&mut app);
    let before = app.session.messages.len();
    deposit(&app, accepted());

    app.poll_check_it_result();

    let (title, body) = alert(&app);
    assert_eq!(title, CHECK_IT_REFUSED_TITLE);
    assert!(body.contains("queue is full"), "{body}");
    assert_eq!(app.input_queue_len(), 1, "no second entry was queued");
    assert_eq!(app.session.messages.len(), before, "no turn was started");
    assert_eq!(
        app.status,
        status_text::turn_queue_full("check it"),
        "the status line says the same, got {:?}",
        app.status
    );
}

#[tokio::test]
async fn test_check_it_alerts_when_the_forge_says_the_request_closed() {
    // The binding still reads `open`, so the forge is what finds it merged. The
    // press refuses on the forge's answer, not on the row it already had.
    let mut app = app_bound_to(Some(request("open")));
    deposit(
        &app,
        CheckItResult::Refuse {
            message: "PR #12 in owner/name is merged, so there is nothing to check.".to_string(),
        },
    );

    app.poll_check_it_result();

    let (title, body) = alert(&app);
    assert_eq!(title, CHECK_IT_REFUSED_TITLE);
    assert!(body.contains("is merged"), "{body}");
    assert!(app.session.messages.is_empty(), "no turn was started");
    assert_eq!(app.input_queue_len(), 0, "nothing was queued");
}

#[tokio::test]
async fn test_check_it_drops_a_verdict_that_lands_after_a_session_switch() {
    // The verdict belongs to the session that was focused when it was pressed:
    // applied to another one it would name a request that session is not bound
    // to, or start a check there.
    let mut app = app_bound_to(Some(request("open")));
    let before = app.session.messages.len();
    deposit(&app, accepted());
    app.session.session_id = Some("another-session".to_string());

    assert!(
        app.poll_check_it_result(),
        "the finished press was taken off the slot"
    );

    assert!(
        !app.notice_open,
        "the verdict is not raised over the session the reader moved to"
    );
    assert_eq!(app.session.messages.len(), before, "no turn was started");
    assert_eq!(app.input_queue_len(), 0);
}

#[tokio::test]
async fn test_check_it_counts_the_running_press_as_outstanding_work() {
    // The slot is `None` while the worker reads the forge, so a second press must
    // be recognised by the worker's own handle on the slot; otherwise two presses
    // run competing reads and the window, seeing nothing outstanding, may stop
    // waking before either verdict is applied.
    let app = app_bound_to(Some(request("open")));
    assert!(
        !app.has_pending_work(),
        "an idle app has nothing to wait for"
    );

    // Stand in for the spawned press: the worker's clone is the only thing that
    // keeps the slot alive while it runs.
    let worker = std::sync::Arc::clone(&app.check_it_check);
    assert!(
        app.has_pending_work(),
        "a press holding the slot is work the pass is waiting on"
    );
    drop(worker);
    assert!(
        !app.has_pending_work(),
        "with the worker gone and nothing deposited, the app may sleep"
    );
}

#[tokio::test]
async fn test_check_it_drops_a_queued_instruction_when_the_request_closes() {
    // The press read the request from its forge before queueing, but the turn it
    // waited behind can have merged it: the queued instruction is dropped instead
    // of asking for a check of a request that is no longer open.
    let mut app = app_bound_to(Some(request("open")));
    queue_check(&mut app);
    rebind(&app, "merged");
    let before = app.session.messages.len();

    app.advance_input_queue().await;

    assert_eq!(
        app.input_queue_len(),
        0,
        "the dropped entry is not requeued"
    );
    assert_eq!(app.session.messages.len(), before, "no turn was started");
    assert!(
        app.status.starts_with(&status_text::check_it_dropped("")) && app.status.contains("merged"),
        "the drop says the request closed, got {:?}",
        app.status
    );
}

#[tokio::test]
async fn test_check_it_runs_a_queued_instruction_that_is_still_open() {
    // The guard above must not drop an instruction whose request is still there.
    let mut app = app_bound_to(Some(request("open")));
    // INTENTIONAL: the turn has no provider in this fixture and reports that on
    // its own; what is under test is that it is dispatched at all.
    app.session.selected_model = Some("unregistered-test-model".to_string());
    queue_check(&mut app);
    let before = app.session.messages.len();

    app.advance_input_queue().await;

    assert_eq!(app.input_queue_len(), 0, "the entry left the queue");
    let last = app.session.messages.last().expect("the injected message");
    assert_eq!(app.session.messages.len(), before + 1);
    assert_eq!(last.text_content(), CHECK_IT_PROMPT);
}

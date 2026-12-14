//! Tests for the Agent ribbon's **Merge it** entry
//! (`codemason_app_core::app::UiCommand::MergeIt`): it merges the pull request
//! (or merge request) the focused session is bound to, but only once that
//! request is open and its forge reports it green and mergeable.
//!
//! Two layers are covered. [`merge_verdict`] is a pure function of the forge's
//! snapshot, so every refusal and the one acceptance are tested against a
//! snapshot built here, with no network and no forge; the acceptance carries the
//! checked commit, which is what the merge pins itself to. The press itself is
//! tested on the answers that need no round trip at all - no session, no
//! binding, no credentials - each of which must raise the alert box rather than
//! do nothing, and must leave the session untouched.

#[path = "support/mod.rs"]
mod support;

use crate::term_events::{CrosstermAppExt, KeyCode, KeyEvent, KeyModifiers, handle_key};
use codemason_agent::autofix::{Snapshot, TriggerItem, TriggerKind};
use codemason_agent::project::requests::RequestState;
use codemason_app_core::app::UiCommand;
use codemason_app_core::app::merge_it::{MERGE_IT_CONFIRM_TITLE, merge_it_confirm_body};
use codemason_app_core::app::merge_it::{
    MERGE_IT_REFUSED_TITLE, MergeVerdict, merge_report, merge_verdict, short_sha,
};
use codemason_app_core::input::InputAction;
use codemason_storage::SessionRequest;

use codemason_app_core::app::App;

/// A snapshot of a request in `state` that its forge calls ready (`ready`),
/// holding one item of each `kind` it reports.
///
/// The counts matter only where a kind is listed at all: an empty list is the
/// forge saying it found nothing of that kind, so it is left out of `items`,
/// exactly as a poll builds it.
fn snapshot(state: RequestState, ready: bool, kinds: &[TriggerKind]) -> Snapshot {
    Snapshot {
        state,
        title: "Add the merge entry".to_string(),
        head_sha: "0123456789abcdef".to_string(),
        source_branch: "feature/merge-it".to_string(),
        items: kinds
            .iter()
            .map(|kind| {
                (
                    *kind,
                    vec![TriggerItem {
                        id: format!("{}:1", kind.as_str()),
                        text: "an item".to_string(),
                        log: None,
                    }],
                )
            })
            .collect(),
        ready,
        same_repo: true,
        not_ready_reason: None,
        status: Default::default(),
    }
}

/// The alert box's body when `verdict` is a refusal.
fn refusal(verdict: &MergeVerdict) -> String {
    match verdict {
        MergeVerdict::Refuse { message } => message.clone(),
        MergeVerdict::Ready { head_sha } => {
            panic!("expected a refusal, got a merge at {head_sha}")
        }
    }
}

#[test]
fn test_merge_verdict_merges_only_an_open_ready_request() {
    let verdict = merge_verdict("PR #12", &snapshot(RequestState::Open, true, &[]));
    let MergeVerdict::Ready { head_sha } = verdict else {
        panic!("a ready request is merged, got {verdict:?}");
    };
    // The commit the check looked at travels with the decision: the merge sends
    // it to the forge as the precondition, so a push that landed after the check
    // is refused instead of merged unseen.
    assert_eq!(head_sha, "0123456789abcdef");
}

#[test]
fn test_merge_verdict_refuses_a_request_that_is_not_open() {
    for (state, word) in [
        (RequestState::Merged, "merged"),
        (RequestState::Closed, "closed"),
    ] {
        // The forge says `ready` here too: a merged request is not mergeable
        // however green it is, so the state is checked first.
        let message = refusal(&merge_verdict("MR !7", &snapshot(state, true, &[])));
        assert!(message.contains(word), "{message}");
        assert!(message.contains("MR !7"), "{message}");
        assert!(message.contains("nothing to merge"), "{message}");
    }
}

#[test]
fn test_merge_verdict_names_what_holds_the_request_back() {
    for (kind, words) in [
        (TriggerKind::Ci, "a check is failing"),
        (TriggerKind::Conflict, "it conflicts with its target branch"),
        (TriggerKind::Review, "a review thread is unresolved"),
    ] {
        let message = refusal(&merge_verdict(
            "PR #12",
            &snapshot(RequestState::Open, false, &[kind]),
        ));
        assert!(message.contains(words), "{kind:?} says {message}");
        assert!(message.contains("PR #12"), "{message}");
    }
}

#[test]
fn test_merge_verdict_refuses_a_request_whose_checks_have_not_finished() {
    // Not ready, and the poll found nothing to blame: a check is still running.
    // The answer says it does not know rather than inventing a cause.
    let message = refusal(&merge_verdict(
        "PR #12",
        &snapshot(RequestState::Open, false, &[]),
    ));
    assert!(message.contains("checks have not finished"), "{message}");
}

#[test]
fn test_merge_verdict_prefers_the_forges_own_structural_reason() {
    let mut snap = snapshot(RequestState::Open, false, &[]);
    snap.not_ready_reason =
        Some("a pipeline is required for the head commit and none has run".to_string());
    let message = refusal(&merge_verdict("MR !7", &snap));
    assert!(message.contains("a pipeline is required"), "{message}");
    assert!(!message.contains("checks have not finished"), "{message}");
}

#[test]
fn test_merge_report_names_the_commit_that_landed() {
    // The turn says the merge is already done, so the session does not go
    // looking for a tool to run, and it names the commit and the request.
    let report = merge_report(
        "PR #12",
        "https://example.invalid/pr/12",
        "0123456789abcdef",
        None,
    );
    assert!(report.starts_with("Merged PR #12 at 0123456."), "{report}");
    assert!(report.contains("https://example.invalid/pr/12"), "{report}");
    assert!(report.contains("0123456789abcdef"), "{report}");
    assert!(report.contains("nothing left to merge"), "{report}");
    // It is not the wrap-up instruction, which sits beside it in the ribbon.
    assert!(!report.contains("Commit the changes"), "{report}");
    // No tool is named: there is nothing for the session to call.
    assert!(!report.contains("github_merge_pr"), "{report}");
    assert!(!report.contains("gitlab_merge_mr"), "{report}");
}

#[test]
fn test_merge_report_carries_a_clean_up_note() {
    let report = merge_report(
        "PR #12",
        "https://example.invalid/pr/12",
        "0123456789abcdef",
        Some("branch `feature/merge-it` not deleted: forbidden"),
    );
    assert!(report.contains("not deleted"), "{report}");
}

#[test]
fn test_short_sha_shows_seven_characters() {
    assert_eq!(short_sha("0123456789abcdef"), "0123456");
    // A hash shorter than the cut is shown whole rather than panicking.
    assert_eq!(short_sha("abc"), "abc");
}

/// An app with one focused session in the scratch tree, bound to `request`.
fn app_bound_to(request: Option<SessionRequest>) -> App {
    let mut app = support::make_app();
    let dir = std::path::Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("../../target/temp/merge_it")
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

/// A request on a host that can never have credentials, so the press stops
/// before any round trip: the GitHub client is built only for `github.com` or a
/// configured enterprise host, and this is neither.
fn unreadable_request() -> SessionRequest {
    SessionRequest {
        session_id: String::new(),
        forge: "github".to_string(),
        host: "github.example.invalid".to_string(),
        repo: "owner/name".to_string(),
        number: 12,
        title: "Add the merge entry".to_string(),
        web_url: "https://github.example.invalid/owner/name/pull/12".to_string(),
        head_branch: "feature/merge-it".to_string(),
        state: "open".to_string(),
    }
}

/// The alert box currently on screen: `(title, body)`.
fn alert(app: &App) -> (String, String) {
    assert!(app.notice_open, "no alert box was raised: {:?}", app.status);
    (app.notice_title.clone(), app.notice_message.clone())
}

#[tokio::test]
async fn test_merge_it_alerts_when_no_session_is_open() {
    let mut app = support::make_app();
    app.session.session_id = None;

    app.run_ui_command(UiCommand::MergeIt).await;

    let (title, body) = alert(&app);
    assert_eq!(title, MERGE_IT_REFUSED_TITLE);
    assert!(body.contains("No session is open"), "{body}");
}

#[tokio::test]
async fn test_merge_it_alerts_when_the_session_has_no_request() {
    let mut app = app_bound_to(None);

    app.run_ui_command(UiCommand::MergeIt).await;

    let (title, body) = alert(&app);
    assert_eq!(title, MERGE_IT_REFUSED_TITLE);
    assert!(body.contains("not bound to a pull request"), "{body}");
    // The alert names the entry that binds one, so the answer is actionable.
    assert!(body.contains("Wrap it"), "{body}");
    // Nothing was sent: the session's transcript and queue are untouched.
    assert!(app.session.messages.is_empty(), "no turn was started");
    assert_eq!(app.input_queue_len(), 0, "nothing was queued");
}

#[tokio::test]
async fn test_merge_it_alerts_when_the_request_cannot_be_read() {
    // A bound request whose forge has no credentials cannot be checked, so the
    // merge is refused rather than run blind.
    let mut app = app_bound_to(Some(unreadable_request()));

    app.run_ui_command(UiCommand::MergeIt).await;

    let (title, body) = alert(&app);
    assert_eq!(title, MERGE_IT_REFUSED_TITLE);
    assert!(body.contains("github.example.invalid"), "{body}");
}

/// A key press with no modifiers.
fn key(code: KeyCode) -> KeyEvent {
    KeyEvent::new(code, KeyModifiers::NONE)
}

/// Open the **Merge it** confirmation on `request` in `app`'s focused session.
fn ask_to_merge(app: &mut App, request: SessionRequest) {
    let session_id = app.session.session_id.clone().unwrap_or_default();
    app.open_merge_it_confirm(session_id, request);
}

#[test]
fn test_the_confirmation_arms_with_cancel_selected_and_merges_nothing() {
    let mut app = app_bound_to(None);

    ask_to_merge(&mut app, unreadable_request());

    assert!(app.merge_it_confirm_open(), "the press must ask first");
    assert!(
        !app.merge_it_confirm_is_yes(),
        "Cancel is the default answer, so a stray Enter merges nothing"
    );
    // The question is a modal: no character may reach the input buffer behind it.
    assert!(app.is_input_locked(), "the confirmation takes the keyboard");
    // Nothing was sent: no alert box, no turn, no queued input.
    assert!(
        !app.notice_open,
        "asking is not a refusal: {:?}",
        app.status
    );
    assert!(app.session.messages.is_empty(), "no turn was started");
    assert_eq!(app.input_queue_len(), 0, "nothing was queued");
}

#[test]
fn test_the_confirmation_body_names_the_request_and_its_branch() {
    let body = merge_it_confirm_body(&unreadable_request());

    assert!(body.contains("PR #12"), "{body}");
    assert!(body.contains("owner/name"), "{body}");
    assert!(body.contains("feature/merge-it"), "{body}");
    assert!(MERGE_IT_CONFIRM_TITLE.ends_with('?'), "it asks a question");
}

#[tokio::test]
async fn test_enter_on_the_default_answer_cancels_the_merge() {
    let mut app = app_bound_to(None);
    ask_to_merge(&mut app, unreadable_request());

    // `Cancel` is selected, so Enter produces the cancel action and the merge
    // never runs (spec `agentui` FR-069's rule for a destructive dialog).
    let action = handle_key(&mut app, key(KeyCode::Enter)).await;
    assert!(
        matches!(action, Some(InputAction::CancelMergeIt)),
        "Enter on the default answer must cancel, got {action:?}"
    );

    // Right moves the choice to `Merge`, and Enter then merges.
    let action = handle_key(&mut app, key(KeyCode::Right)).await;
    assert!(
        action.is_none(),
        "moving the choice acts on nothing, got {action:?}"
    );
    assert!(app.merge_it_confirm_is_yes(), "Right selects Merge");
    let action = handle_key(&mut app, key(KeyCode::Enter)).await;
    assert!(
        matches!(action, Some(InputAction::ConfirmMergeIt)),
        "Enter on Merge must confirm, got {action:?}"
    );

    let action = handle_key(&mut app, key(KeyCode::Esc)).await;
    assert!(
        matches!(action, Some(InputAction::CancelMergeIt)),
        "Esc must cancel, got {action:?}"
    );
}

#[tokio::test]
async fn test_cancelling_closes_the_dialog_and_merges_nothing() {
    let mut app = app_bound_to(None);
    ask_to_merge(&mut app, unreadable_request());

    app.handle_key_event(key(KeyCode::Esc)).await;

    assert!(!app.merge_it_confirm_open(), "Esc dismisses the question");
    assert!(!app.notice_open, "cancelling is not a refusal");
    assert!(app.session.messages.is_empty(), "no turn was started");
    assert_eq!(app.input_queue_len(), 0, "nothing was queued");
}

#[tokio::test]
async fn test_a_finishing_run_cannot_turn_cancel_into_a_merge() {
    // A run that finishes while the question is open puts the run-cost banner
    // up, and the banner used to swallow the first non-character key. The GUI's
    // `Cancel` button answers by moving the choice itself first: with `Merge`
    // selected it sends `Right` then `Enter`. So a banner that used up that
    // `Right` left `Merge` selected, and the `Enter` behind it merged the
    // request the click was cancelling.
    let mut app = app_bound_to(None);
    ask_to_merge(&mut app, unreadable_request());
    app.handle_key_event(key(KeyCode::Right)).await;
    assert!(app.merge_it_confirm_is_yes(), "Merge is selected");

    app.session.run_cost_banner = Some("run complete".to_string());
    app.session.run_cost_banner_at = Some(std::time::Instant::now());

    // The `Right` the `Cancel` button sends must reach the dialog, not be used
    // up dismissing the banner.
    app.handle_key_event(key(KeyCode::Right)).await;
    assert!(
        !app.merge_it_confirm_is_yes(),
        "the Cancel button's Right must move the answer, not dismiss the banner"
    );

    app.handle_key_event(key(KeyCode::Enter)).await;

    assert!(
        !app.merge_it_confirm_open(),
        "the answer closes the question"
    );
    assert!(
        !app.notice_open,
        "a click on Cancel must not run the merge path: {:?}",
        app.status
    );
    assert!(app.session.messages.is_empty(), "no turn was started");
    assert_eq!(app.input_queue_len(), 0, "nothing was queued");
}

#[tokio::test]
async fn test_merging_lands_the_request_the_dialog_named() {
    // The session is bound to nothing here, so a merge that re-read the binding
    // would say exactly that. The confirmation named a request instead, and that
    // is the one the answer acts on: what the reader confirmed is what merges.
    let mut app = app_bound_to(None);
    ask_to_merge(&mut app, unreadable_request());

    app.handle_key_event(key(KeyCode::Right)).await;
    app.handle_key_event(key(KeyCode::Enter)).await;

    assert!(
        !app.merge_it_confirm_open(),
        "the answer closes the question"
    );
    let (title, body) = alert(&app);
    assert_eq!(title, MERGE_IT_REFUSED_TITLE);
    assert!(
        body.contains("github.example.invalid"),
        "the named request's forge was the one asked about: {body}"
    );
}

#[tokio::test]
async fn test_merge_it_counts_the_running_press_as_outstanding_work() {
    // The slot is `None` while the worker reads the forge and merges, so a
    // second press must be recognised by the worker's own handle on the slot;
    // otherwise two presses run competing checks and the window, seeing nothing
    // outstanding, may stop waking before either result is applied.
    let app = app_bound_to(None);
    assert!(
        !app.has_pending_work(),
        "an idle app has nothing to wait for"
    );

    // Stand in for the spawned press: the worker's clone is the only thing that
    // keeps the slot alive while it runs.
    let worker = std::sync::Arc::clone(&app.merge_it_check);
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

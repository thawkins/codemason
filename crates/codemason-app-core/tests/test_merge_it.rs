//! Tests for the Agent ribbon's **Merge it** entry
//! (`codemason_app_core::app::UiCommand::MergeIt`): it asks the focused session
//! to merge the pull request (or merge request) it is bound to, but only once
//! that request is open and its forge reports it green and mergeable.
//!
//! Two layers are covered. [`merge_verdict`] is a pure function of the forge's
//! snapshot, so every refusal and the one acceptance are tested against a
//! snapshot built here, with no network and no forge. The press itself is tested
//! on the answers that need no round trip at all - no session, no binding, no
//! credentials - each of which must raise the alert box rather than do nothing,
//! and must leave the session untouched.

#[path = "support/mod.rs"]
mod support;

use codemason_agent::autofix::{Snapshot, TriggerItem, TriggerKind};
use codemason_agent::project::requests::RequestState;
use codemason_app_core::app::UiCommand;
use codemason_app_core::app::merge_it::{
    MERGE_IT_REFUSED_TITLE, MergeVerdict, merge_instruction, merge_verdict,
};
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
    }
}

/// The alert box's body when `verdict` is a refusal.
fn refusal(verdict: &MergeVerdict) -> String {
    match verdict {
        MergeVerdict::Refuse { message } => message.clone(),
        MergeVerdict::Merge { prompt } => {
            panic!("expected a refusal, got the instruction {prompt:?}")
        }
    }
}

#[test]
fn test_merge_verdict_merges_only_an_open_ready_request() {
    let verdict = merge_verdict(
        "PR #12",
        "https://github.com/o/r/pull/12",
        &snapshot(RequestState::Open, true, &[]),
    );
    let MergeVerdict::Merge { prompt } = verdict else {
        panic!("a ready request is merged, got {verdict:?}");
    };
    // The instruction names the request that was checked, not whichever one the
    // session happens to have used last.
    assert!(prompt.contains("PR #12"), "{prompt}");
    assert!(
        prompt.contains("https://github.com/o/r/pull/12"),
        "the instruction names the request's URL so the session cannot pick \
         another one: {prompt}"
    );
    // It names the tool that merges, and what to do if the forge says no.
    assert!(prompt.contains("github_merge_pr"), "{prompt}");
    assert!(prompt.contains("gitlab_merge_mr"), "{prompt}");
    assert!(prompt.contains("If the forge refuses"), "{prompt}");
}

#[test]
fn test_merge_verdict_refuses_a_request_that_is_not_open() {
    for (state, word) in [
        (RequestState::Merged, "merged"),
        (RequestState::Closed, "closed"),
    ] {
        // The forge says `ready` here too: a merged request is not mergeable
        // however green it is, so the state is checked first.
        let message = refusal(&merge_verdict(
            "MR !7",
            "https://gitlab.com/g/p/-/merge_requests/7",
            &snapshot(state, true, &[]),
        ));
        let opening = format!("MR !7 is {word}");
        assert!(
            message.contains(&opening) && message.contains("nothing to merge"),
            "a {word} request is refused: {message}"
        );
    }
}

#[test]
fn test_merge_verdict_names_what_holds_the_request_back() {
    // A failing check, a conflict and an unresolved review thread are each
    // reported in words a person can act on, not as "not ready".
    let failing = refusal(&merge_verdict(
        "PR #12",
        "u",
        &snapshot(RequestState::Open, false, &[TriggerKind::Ci]),
    ));
    assert!(failing.contains("a check is failing"), "{failing}");
    let conflict = refusal(&merge_verdict(
        "PR #12",
        "u",
        &snapshot(RequestState::Open, false, &[TriggerKind::Conflict]),
    ));
    assert!(
        conflict.contains("it conflicts with its target branch"),
        "{conflict}"
    );
    let review = refusal(&merge_verdict(
        "PR #12",
        "u",
        &snapshot(RequestState::Open, false, &[TriggerKind::Review]),
    ));
    assert!(review.contains("a review thread is unresolved"), "{review}");
    // Several holds are all named, so fixing one does not look like enough.
    let both = refusal(&merge_verdict(
        "PR #12",
        "u",
        &snapshot(
            RequestState::Open,
            false,
            &[TriggerKind::Ci, TriggerKind::Conflict],
        ),
    ));
    assert!(
        both.contains("a check is failing") && both.contains("it conflicts"),
        "{both}"
    );
}

#[test]
fn test_merge_verdict_refuses_a_request_whose_checks_have_not_finished() {
    // Nothing has failed and nothing conflicts: the checks are simply still
    // running, or the forge has not decided. That is not ready either, and the
    // alert must not invent a cause.
    let message = refusal(&merge_verdict(
        "PR #12",
        "u",
        &snapshot(RequestState::Open, false, &[]),
    ));
    assert!(
        message.contains("checks have not finished"),
        "an unfinished check is not merged: {message}"
    );
}

#[test]
fn test_merge_verdict_prefers_the_forges_own_structural_reason() {
    // A GitLab project whose pipeline is optional never reports a commit green.
    // The forge's reason is the one a reader cannot guess from the page, so it
    // is what the alert says.
    let mut snap = snapshot(RequestState::Open, false, &[]);
    snap.not_ready_reason = Some("the head commit has no pipeline".to_string());
    let message = refusal(&merge_verdict("MR !7", "u", &snap));
    assert_eq!(
        message,
        "MR !7 cannot be merged: the head commit has no pipeline."
    );
}

#[test]
fn test_merge_instruction_is_a_merge_not_a_wrap() {
    // The two entries sit beside each other; the instruction must not have been
    // copied from the wrap-up one.
    let prompt = merge_instruction("PR #12", "https://example.invalid/pr/12");
    assert!(prompt.starts_with("Merge PR #12."), "{prompt}");
    assert!(!prompt.contains("Commit the changes"), "{prompt}");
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
    assert!(
        body.contains("credentials"),
        "the alert says the request could not be checked: {body}"
    );
    assert!(app.session.messages.is_empty(), "no turn was started");
    assert_eq!(app.input_queue_len(), 0, "nothing was queued");
}

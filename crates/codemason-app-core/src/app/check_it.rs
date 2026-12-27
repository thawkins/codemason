//! The Agent ribbon's **Check it** command: the one click that asks the focused
//! session to check the pull request (or merge request) it is bound to.
//!
//! The check is the session's own work, so the command injects one fixed
//! instruction ([`CHECK_IT_PROMPT`]) rather than reading the forge itself: what
//! "check" means for a request - its diff, its CI, its review threads, its
//! target branch - is what an agent reads and reports, and the transcript of the
//! session it ran in keeps that answer beside the change it is about.
//!
//! There has to be an open request before anything is injected. A session that
//! is not bound to one, a binding that cannot be read, and a request that is not
//! open are each refused with the single-button notice dialog
//! (`App::open_notice`) naming what is missing, and no turn is started: a press
//! that went ahead anyway would have the model guessing at a request that is not
//! open, and the report would read as a check that found nothing wrong.
//!
//! The stored binding is a snapshot, not the forge: it is written when the
//! session is bound and refreshed only by the Auto-fix poll, so a request merged
//! or closed a moment ago still reads `open` there. That gate therefore answers
//! "this is known to be closed" quickly and asks the forge about the rest
//! (`verify_and_check`), off the UI thread the press runs on - the same split
//! [`App::merge_it`] makes for the same reason. The verdict lands in
//! [`App::check_it_check`] and [`App::poll_check_it_result`] applies it.
//!
//! An accepted press says so too ([`CHECK_IT_NOTICE_TITLE`]), naming the request
//! it is about, and only once the dispatch has been taken: a full queue starts
//! nothing, so it refuses instead of claiming a check that never began. The
//! instruction is the app's rather than the reader's, so the transcript's copy of
//! it can be a screen away by the time the check reports back, and a click that
//! only closed the ribbon looks ignored.
//!
//! Dependencies: the session binding (`App::session_request_of`), the request's
//! forge (`App::request_source_for`), the fixed turn dispatch
//! (`App::dispatch_fixed_turn`) and the notice dialog (`App::open_notice`).

use std::sync::Arc;

use codemason_agent::autofix::fetch_snapshot;
use codemason_agent::project::ProjectRemote;
use codemason_agent::project::requests::{RequestSource, RequestState};
use codemason_storage::SessionRequest;

use super::autofix::label_of;
use super::session_ops::recover_poisoned;
use super::{App, FixedTurnOutcome, MessageOrigin};

/// The instruction the entry injects into the focused session.
pub const CHECK_IT_PROMPT: &str = "check the pr";

/// The status line while the request is read from its forge.
const READING: &str = "check it: reading the request...";

/// Why an accepted press started nothing when the input queue was full.
const QUEUE_FULL: &str = "The request is open, but the input queue is full, so the check was \
     not started. Wait for the current turn to finish, then press **Check it** again.";

/// The headline of the alert box a refused press raises. Its body says which
/// request, and what held it back.
pub const CHECK_IT_REFUSED_TITLE: &str = "Can't check";

/// The headline of the alert box an accepted press raises, so the click reports
/// what it started.
pub const CHECK_IT_NOTICE_TITLE: &str = "Checking the PR";

/// The stored spelling of a request that is still open.
///
/// [`SessionRequest::state`] is a string as the forge spelled it, which is what
/// the binding table keeps and what the Auto-fix poll rewrites.
pub(crate) const OPEN_STATE: &str = "open";

/// The line the accepted press shows for `request`: which request is being
/// checked, and where.
///
/// # Arguments
///
/// * `request` - the request the press is about.
#[must_use]
pub fn check_it_notice(request: &SessionRequest) -> String {
    format!("Checking {} in {}.", label_of(request), request.repo)
}

/// Why `request` cannot be checked, judging only by the binding this app stored.
///
/// This is the cheap half of the gate. It answers from the row the Auto-fix poll
/// keeps current, so it refuses a request that is *known* to be closed without a
/// round trip, and says nothing about one that still reads `open`: only the
/// forge can settle that ([`verify_and_check`]). The queued-instruction re-check
/// in [`App::dispatch_queued_input`] reads the same row, because a queue drain
/// must not wait on a network.
///
/// # Arguments
///
/// * `request` - the bound request as the binding stored it.
///
/// # Returns
///
/// `None` when the binding still reads `open`, `Some(alert body)` otherwise.
#[must_use]
pub(crate) fn stored_state_refusal(request: &SessionRequest) -> Option<String> {
    if request.state == OPEN_STATE {
        return None;
    }
    Some(format!(
        "{} in {} is {}, so there is nothing to check.",
        label_of(request),
        request.repo,
        request.state
    ))
}

/// What a **Check it** press did once its forge answered.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum CheckItResult {
    /// The request is still open: start the check, and say which one it is.
    Accepted {
        /// The line the accepted press shows ([`check_it_notice`]).
        notice: String,
        /// The request's browser URL, shown with the notice.
        url: String,
    },
    /// Nothing was started. `message` is the alert box's body: a request that is
    /// no longer open, or one the forge could not be asked about at all.
    Refuse {
        /// The alert box's body.
        message: String,
    },
}

/// One finished press, waiting for the UI thread to apply it.
#[derive(Debug, Clone)]
pub struct CheckItCheck {
    /// The session that was focused when the entry was pressed. Both outcomes
    /// belong to it, also when it is not selected any more.
    pub session_id: String,
    /// What the press found.
    pub result: CheckItResult,
}

/// Ask `request`'s forge for its current state and decide whether to check it.
///
/// The binding's own `state` cannot answer this: it is whatever the last write
/// or poll recorded, so a request merged since still reads `open` there.
///
/// # Arguments
///
/// * `source` - the forge client for the binding's host.
/// * `remote` - the binding's host and repository.
/// * `request` - the bound request, carried through so the acceptance can name
///   it without a second read.
async fn verify_and_check(
    source: &RequestSource,
    remote: &ProjectRemote,
    request: SessionRequest,
) -> CheckItResult {
    let label = label_of(&request);
    let snapshot = match fetch_snapshot(source, remote, request.number).await {
        Ok(snapshot) => snapshot,
        Err(e) => {
            return CheckItResult::Refuse {
                // The forge's own failure text can quote the response body a
                // credential was sent in, so it is redacted before it is shown.
                message: format!(
                    "{label} could not be read from the forge, so it cannot be checked: {}",
                    codemason_types::sanitize::redact_secrets(&e.to_string())
                ),
            };
        }
    };
    if snapshot.state != RequestState::Open {
        return CheckItResult::Refuse {
            message: format!(
                "{} in {} is {}, so there is nothing to check.",
                label,
                request.repo,
                snapshot.state.as_str()
            ),
        };
    }
    CheckItResult::Accepted {
        notice: check_it_notice(&request),
        url: request.web_url.clone(),
    }
}

impl App {
    /// Ask the focused session to check the request it is bound to.
    ///
    /// The refusals raise the alert box instead of injecting a turn: "there is
    /// nothing to check" is an answer, and a click that produced no turn and no
    /// words would be the one answer a press must never give.
    ///
    /// A press that gets past them reads the request from its forge on the
    /// runtime rather than on this thread, because the press runs on the UI
    /// thread. What it found is applied by [`App::poll_check_it_result`].
    pub fn check_it(&mut self) {
        // A press while a read is still in flight starts nothing: the answer on
        // its way already belongs to the request this press would ask about.
        if self.check_it_check_outstanding() {
            self.status = "check it: still reading the request".to_string();
            return;
        }
        let Some(session_id) = self.session.session_id.clone() else {
            self.open_notice(
                CHECK_IT_REFUSED_TITLE,
                "No session is open, so there is no request to check.".to_string(),
                None,
            );
            return;
        };
        let request = match self.session_request_of(&session_id) {
            Ok(Some(request)) => request,
            Ok(None) => {
                self.open_notice(
                    CHECK_IT_REFUSED_TITLE,
                    "This session is not bound to a pull request or merge request, so there is \
                     nothing to check. **Wrap it** opens one for the branch and binds it."
                        .to_string(),
                    None,
                );
                return;
            }
            Err(message) => {
                self.open_notice(CHECK_IT_REFUSED_TITLE, message, None);
                return;
            }
        };
        // Refused here without a round trip when the binding itself already says
        // the request is closed: there is nothing for the forge to add, and the
        // reader should not wait on a read to be told what this row knows.
        if let Some(message) = stored_state_refusal(&request) {
            self.open_notice(CHECK_IT_REFUSED_TITLE, message, None);
            return;
        }
        let (remote, source) = match self.request_source_for(&request) {
            Ok(pair) => pair,
            Err(message) => {
                self.open_notice(CHECK_IT_REFUSED_TITLE, message, None);
                return;
            }
        };
        let slot = Arc::clone(&self.check_it_check);
        self.status = READING.to_string();
        tokio::spawn(async move {
            let result = verify_and_check(&source, &remote, request).await;
            let mut guard = recover_poisoned(slot.lock(), "check_it_check");
            *guard = Some(CheckItCheck { session_id, result });
        });
    }

    /// Apply a finished press that [`App::check_it`] left on the runtime,
    /// starting the check or raising the refusal.
    ///
    /// Both outcomes belong to the session that was focused when the entry was
    /// pressed. If the reader moved to another session before it landed, the
    /// check starts (or queues) in the first one, and what the alert box would
    /// say goes into its transcript: a box over another session would name a
    /// request that session is not bound to. When that session is closed
    /// nothing is started, and it says so when it is opened again.
    ///
    /// # Returns
    ///
    /// `true` when a finished press was taken off the slot, so a caller can tell
    /// "applied" from "still running".
    pub fn poll_check_it_result(&mut self) -> bool {
        let check = {
            let mut guard = recover_poisoned(self.check_it_check.lock(), "check_it_check");
            guard.take()
        };
        let Some(CheckItCheck { session_id, result }) = check else {
            return false;
        };
        let started = match result {
            CheckItResult::Refuse { message } => Err(message),
            CheckItResult::Accepted { notice, url } => {
                match self.with_open_session(&session_id, |app| {
                    app.dispatch_fixed_turn(
                        CHECK_IT_PROMPT.to_string(),
                        MessageOrigin::CheckIt,
                        "check it",
                    )
                }) {
                    // Dispatched or queued, a check is on its way, so say which
                    // request it is about.
                    Some(FixedTurnOutcome::Dispatched | FixedTurnOutcome::Queued) => {
                        Ok((notice, url))
                    }
                    // The queue was full, so nothing was started and nothing was
                    // queued: the notice above would describe a check that never
                    // began.
                    Some(FixedTurnOutcome::QueueFull) => Err(QUEUE_FULL.to_string()),
                    None => Err("not started, because the session was closed".to_string()),
                }
            }
        };
        if self.is_current_session(&session_id) {
            match started {
                Ok((notice, url)) => self.open_notice(CHECK_IT_NOTICE_TITLE, notice, Some(url)),
                Err(message) => self.open_notice(CHECK_IT_REFUSED_TITLE, message, None),
            }
        } else {
            let text = match started {
                Ok((notice, url)) => format!("check it: {notice}\n{url}"),
                Err(message) => format!("[warn] check it: {message}"),
            };
            self.report_to_session(&session_id, &text);
        }
        if !self.is_current_session(&session_id) || self.has_session_window(&session_id) {
            self.end_check_status(&session_id, READING);
        }
        true
    }

    /// Whether a press is still reading its request from the forge, so a second
    /// press does not start a competing read that overwrites the first one's
    /// result, and so the window keeps waking for the pass that applies it.
    ///
    /// The worker holds a clone of the slot from the moment the press spawns
    /// until it has deposited, so `Arc::strong_count > 1` is exactly "a result
    /// will still arrive here". The slot itself is `None` throughout that
    /// window, which is why reading only the slot would report none.
    #[must_use]
    pub(crate) fn check_it_check_outstanding(&self) -> bool {
        Arc::strong_count(&self.check_it_check) > 1
            || recover_poisoned(self.check_it_check.lock(), "check_it_check").is_some()
    }
}

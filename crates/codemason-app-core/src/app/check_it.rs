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
//! is not bound to one, a binding that cannot be read, and a request that has
//! already been merged or closed are each refused with the single-button notice
//! dialog ([`App::open_notice`]) naming what is missing, and no turn is started:
//! a press that went ahead anyway would have the model guessing at a request
//! that is not open, and the report would read as a check that found nothing
//! wrong.
//!
//! An accepted press says so too ([`CHECK_IT_NOTICE_TITLE`]), naming the request
//! it is about. The instruction is the app's rather than the reader's, so the
//! transcript's copy of it can be a screen away by the time the check reports
//! back, and a click that only closed the ribbon looks ignored.
//!
//! Dependencies: the session binding ([`App::session_request_of`]), the fixed
//! turn dispatch (`App::dispatch_fixed_turn`) and the notice dialog
//! ([`App::open_notice`]).

use codemason_storage::SessionRequest;

use super::autofix::label_of;
use super::{App, MessageOrigin};

/// The instruction the entry injects into the focused session.
pub const CHECK_IT_PROMPT: &str = "check the pr";

/// The headline of the alert box a refused press raises. Its body says which
/// request, and what held it back.
pub const CHECK_IT_REFUSED_TITLE: &str = "Can't check";

/// The headline of the alert box an accepted press raises, so the click reports
/// what it started.
pub const CHECK_IT_NOTICE_TITLE: &str = "Checking the PR";

/// The state a bound request has to be in for there to be anything to check.
const OPEN: &str = "open";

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

impl App {
    /// Ask the focused session to check the request it is bound to.
    ///
    /// The refusals raise the alert box instead of injecting a turn: "there is
    /// nothing to check" is an answer, and a click that produced no turn and no
    /// words would be the one answer a press must never give.
    pub fn check_it(&mut self) {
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
        if request.state != OPEN {
            self.open_notice(
                CHECK_IT_REFUSED_TITLE,
                format!(
                    "{} in {} is {}, so there is nothing to check.",
                    label_of(&request),
                    request.repo,
                    request.state
                ),
                None,
            );
            return;
        }
        let notice = check_it_notice(&request);
        self.dispatch_fixed_turn(
            CHECK_IT_PROMPT.to_string(),
            MessageOrigin::CheckIt,
            "check it",
        );
        self.open_notice(CHECK_IT_NOTICE_TITLE, notice, Some(request.web_url.clone()));
    }
}

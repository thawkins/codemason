//! The Agent ribbon's **Merge it** command: the one click that asks the focused
//! session to merge the pull request (or merge request) it is bound to.
//!
//! Like **Wrap it** ([`crate::app::wrap_it`]) the command injects a fixed
//! instruction ([`merge_instruction`]) into the session instead of calling the
//! forge itself, so the session reports the merge in its own words and the tool
//! call that landed the commit is the session's own.
//!
//! It only offers the merge when there is something to merge. The session's
//! binding is read first ([`App::session_request_of`]), and a session bound to
//! nothing is refused before any request is made. A bound request is then read
//! from its forge ([`fetch_snapshot`]) and asked whether it is green and
//! mergeable - the same `ready` verdict Auto-fix's "ready to merge" notice and
//! Auto-merge act on, which is fail-closed: a running check, a failing check, a
//! conflict, an unresolved review thread, a reviewer still asking for changes,
//! or a picture the poll could not read is never ready. A request that is
//! merged, closed or not ready is refused too.
//!
//! A refusal is an alert box, not a status line: the press is a request for an
//! answer, and "nothing happened" is the one answer a click must never give.
//! The box is the single-button Material notice dialog
//! ([`App::open_notice`]), so it is dismissed with Enter, Esc or OK and takes
//! no other key.
//!
//! Reading the forge is a network round trip, so it runs on the runtime and a
//! later [`App::poll_merge_it_result`] applies the verdict: the window is not
//! frozen while the forge answers, and a check that lands after the reader moved
//! to another session is dropped rather than raised over the wrong one.
//!
//! The check is not repeated as the instruction leaves the input queue (unlike
//! **Wrap it**'s branch check): the instruction itself tells the session to stop
//! and report rather than merge if the forge refuses, and a merge the forge
//! refuses at a commit that moved is exactly the case the forge is there to
//! catch.
//!
//! Dependencies: `codemason-agent` (the request source, the snapshot and its
//! `ready` verdict), `codemason-types` (the credential redactor), the session
//! dispatch path ([`App::dispatch_message`]) and the housekeeping poll
//! ([`App::housekeeping`]).

use std::sync::Arc;

use codemason_agent::autofix::{Snapshot, TriggerKind, fetch_snapshot};
use codemason_agent::project::ProjectRemote;
use codemason_agent::project::requests::{RequestSource, RequestState};
use codemason_storage::SessionRequest;

use super::App;
use super::autofix::label_of;
use super::session_ops::recover_poisoned;
use super::{MessageOrigin, QueuedInput};

/// The headline of the alert box a refused press raises. Its body says which
/// request, and what holds it.
pub const MERGE_IT_REFUSED_TITLE: &str = "Can't merge";

/// The instruction the entry injects once the check has allowed the merge.
///
/// The request is named as a value rather than left for the session to work out:
/// a session can be bound to one request and have earlier ones in its history,
/// and the instruction must name the one that was checked.
///
/// # Arguments
///
/// * `label` - the request as the forge names it, `PR #12` or `MR !5`.
/// * `url` - the request's browser URL.
#[must_use]
pub fn merge_instruction(label: &str, url: &str) -> String {
    format!(
        "Merge {label}.\n\n\
         The request at {url} is open, and its forge reports it green and mergeable: its \
         checks passed, it does not conflict with its target branch, and no review thread \
         is unresolved. Merge it with the `github_merge_pr` tool, or `gitlab_merge_mr` for a \
         merge request, deleting the source branch when the forge offers it, and report the \
         commit that landed and the request's new state. If the forge refuses the merge, stop \
         and report what it said."
    )
}

/// What a **Merge it** press decided for the focused session's request.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum MergeVerdict {
    /// The request is open, green and mergeable: the instruction to inject.
    Merge {
        /// The text to send the session.
        prompt: String,
    },
    /// Refused: the alert box says why, and nothing is injected.
    Refuse {
        /// The alert box's body.
        message: String,
    },
}

/// One finished readiness check, waiting for the UI thread to apply it.
#[derive(Debug, Clone)]
pub struct MergeCheck {
    /// The session that was focused when the entry was pressed. The verdict
    /// belongs to it: a check that lands after the reader moved on raises
    /// nothing.
    pub session_id: String,
    /// What the check decided.
    pub verdict: MergeVerdict,
}

/// Decide whether the request `label` at `url` may be merged, from `snapshot`.
///
/// # Arguments
///
/// * `label` - the request as the forge names it, `PR #12` or `MR !5`.
/// * `url` - the request's browser URL, for the instruction.
/// * `snapshot` - the forge's view of the request.
#[must_use]
pub fn merge_verdict(label: &str, url: &str, snapshot: &Snapshot) -> MergeVerdict {
    if snapshot.state != RequestState::Open {
        return MergeVerdict::Refuse {
            message: format!(
                "{label} is {}; there is nothing to merge.",
                snapshot.state.as_str()
            ),
        };
    }
    if snapshot.ready {
        return MergeVerdict::Merge {
            prompt: merge_instruction(label, url),
        };
    }
    MergeVerdict::Refuse {
        message: format!("{label} cannot be merged: {}.", why_not_ready(snapshot)),
    }
}

/// What holds `snapshot` back from being ready, in words worth showing.
///
/// A reason the forge made structural comes first (it is the one a reader cannot
/// guess from the request's own page), then the items the poll actually found.
/// When it found none - a check still running, or a forge that has not finished
/// deciding - the answer says so instead of inventing a cause.
fn why_not_ready(snapshot: &Snapshot) -> String {
    if let Some(reason) = &snapshot.not_ready_reason {
        return reason.clone();
    }
    let mut holds: Vec<&str> = Vec::new();
    for (kind, items) in &snapshot.items {
        if items.is_empty() {
            continue;
        }
        holds.push(match kind {
            TriggerKind::Ci => "a check is failing",
            TriggerKind::Conflict => "it conflicts with its target branch",
            TriggerKind::Review => "a review thread is unresolved",
        });
    }
    if holds.is_empty() {
        return "its checks have not finished, or the forge does not report it mergeable"
            .to_string();
    }
    holds.join(", ")
}

impl App {
    /// Ask the focused session to merge the request it is bound to, once the
    /// forge says that request is green and mergeable.
    ///
    /// A press with no session, with a session bound to no request, with a
    /// binding that cannot be read, or with no credentials for the request's
    /// forge raises its alert box at once - none of those needs the network. The
    /// rest is a round trip, so [`merge_verdict`] runs on the runtime and
    /// [`App::poll_merge_it_result`] applies it: the press returns at once.
    ///
    /// A turn already running takes the instruction onto the input queue rather
    /// than overlapping it, as every other app-dispatched turn does.
    pub fn merge_it(&mut self) {
        let Some(session_id) = self.session.session_id.clone() else {
            self.open_notice(
                MERGE_IT_REFUSED_TITLE,
                "No session is open, so there is no request to merge.".to_string(),
                None,
            );
            return;
        };
        if self.merge_it_check_outstanding() {
            self.status = "merge it: still checking the request".to_string();
            return;
        }
        let request = match self.session_request_of(&session_id) {
            Ok(Some(request)) => request,
            Ok(None) => {
                self.open_notice(
                    MERGE_IT_REFUSED_TITLE,
                    "This session is not bound to a pull request or merge request, so there is \
                     nothing to merge. **Wrap it** opens one for the branch and binds it."
                        .to_string(),
                    None,
                );
                return;
            }
            Err(message) => {
                self.open_notice(MERGE_IT_REFUSED_TITLE, message, None);
                return;
            }
        };
        let (remote, source) = match self.merge_source_for(&request) {
            Ok(pair) => pair,
            Err(message) => {
                self.open_notice(MERGE_IT_REFUSED_TITLE, message, None);
                return;
            }
        };
        let label = label_of(&request);
        let url = request.web_url.clone();
        let number = request.number;
        let slot = Arc::clone(&self.merge_it_check);
        self.status = "merge it: checking the request...".to_string();
        tokio::spawn(async move {
            let verdict = match fetch_snapshot(&source, &remote, number).await {
                Ok(snapshot) => merge_verdict(&label, &url, &snapshot),
                Err(e) => MergeVerdict::Refuse {
                    // The forge's own failure text can quote the response body a
                    // credential was sent in, so it is redacted before it is shown.
                    message: format!(
                        "{label} could not be read from the forge: {}",
                        codemason_types::sanitize::redact_secrets(&e.to_string())
                    ),
                },
            };
            let mut guard = recover_poisoned(slot.lock(), "merge_it_check");
            *guard = Some(MergeCheck {
                session_id,
                verdict,
            });
        });
    }

    /// Apply a finished readiness check that [`App::merge_it`] left on the
    /// runtime, injecting the instruction or raising the refusal.
    ///
    /// A check belongs to the session that was focused when it was pressed: if
    /// the reader moved to another session before it landed, it is dropped rather
    /// than merged from whatever is focused now.
    ///
    /// # Returns
    ///
    /// `true` when a finished check was taken off the slot, so a caller can tell
    /// "applied (or dropped with its session)" from "still running".
    pub fn poll_merge_it_result(&mut self) -> bool {
        let check = {
            let mut guard = recover_poisoned(self.merge_it_check.lock(), "merge_it_check");
            guard.take()
        };
        let Some(check) = check else {
            return false;
        };
        if self.session.session_id.as_deref() != Some(check.session_id.as_str()) {
            tracing::debug!(
                session_id = check.session_id,
                "merge it: the readiness check landed after the session changed; dropped"
            );
            return true;
        }
        match check.verdict {
            MergeVerdict::Refuse { message } => {
                self.open_notice(MERGE_IT_REFUSED_TITLE, message, None);
            }
            MergeVerdict::Merge { prompt } => self.start_merge_turn(prompt),
        }
        true
    }

    /// Whether a readiness check is still running, so a second press does not
    /// overwrite the first one's verdict, and so the window keeps waking for the
    /// pass that applies it.
    #[must_use]
    pub(crate) fn merge_it_check_outstanding(&self) -> bool {
        recover_poisoned(self.merge_it_check.lock(), "merge_it_check").is_some()
    }

    /// The request's forge remote and an API client for it, built from the
    /// binding rather than from the focused project.
    ///
    /// The binding names the host, repository and forge it was made against, and
    /// that is the request this press was asked to merge: a project record that
    /// has since been re-pointed at another remote must not redirect it.
    ///
    /// # Errors
    ///
    /// Returns why no client could be built: an unknown forge spelling, or no
    /// credentials for the host.
    fn merge_source_for(
        &self,
        request: &SessionRequest,
    ) -> Result<(ProjectRemote, RequestSource), String> {
        let kind =
            codemason_agent::project::RemoteKind::parse(&request.forge).ok_or_else(|| {
                format!(
                    "the session is bound to a request on the unknown forge `{}`",
                    request.forge
                )
            })?;
        let remote = ProjectRemote {
            kind,
            host: request.host.clone(),
            path: request.repo.clone(),
            url: String::new(),
            remote_name: String::new(),
            default_branch: None,
        };
        let source = self.request_counts.source_for(&remote).ok_or_else(|| {
            format!(
                "no {kind} credentials for {}, so the request cannot be read",
                request.host
            )
        })?;
        Ok((remote, source))
    }

    /// Dispatch the instruction for a request that passed its check, or queue it
    /// behind the running turn.
    ///
    /// # Arguments
    ///
    /// * `prompt` - the instruction [`merge_verdict`] built for the request.
    fn start_merge_turn(&mut self, prompt: String) {
        // The same gate an Auto-fix wake-up uses: a dispatched turn sets
        // `cancel_flag` at once but `is_processing` only on `MessageStart`, so
        // both are read and a second command queues instead of overlapping.
        let busy = self.session.is_processing
            || self.session.cancel_flag.is_some()
            || self.session.compact_in_progress
            || self.session.auto_compact_in_progress
            || self.session.pending_send_after_compact.is_some();
        if busy {
            if self.session.input_queue.len() >= self.input_queue_capacity {
                self.status =
                    "[warn] merge it: the queue is full - wait for the current turn to finish"
                        .to_string();
                return;
            }
            self.session.input_queue.push_back(QueuedInput {
                text: prompt,
                image_paths: Vec::new(),
                origin: MessageOrigin::MergeIt,
            });
            self.status = "merge it: queued behind the running turn".to_string();
            return;
        }
        self.dispatch_message(prompt, Vec::new(), MessageOrigin::MergeIt);
    }
}

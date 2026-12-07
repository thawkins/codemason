//! The Agent ribbon's **Merge it** command: the one click that merges the pull
//! request (or merge request) the focused session is bound to.
//!
//! Unlike **Wrap it** ([`crate::app::wrap_it`]), which hands the whole job to
//! the session, the merge is performed here, on the path Auto-merge already
//! uses ([`merge_request`]). Two of that path's properties are the reason, and
//! the tools a session could be told to call instead have neither:
//!
//! - It names the repository and the host from the **binding**
//!   ([`App::merge_source_for`]), never from the checkout's `origin`. A session
//!   bound to a request in another repository therefore cannot merge that
//!   repository's same-numbered request, and a GitHub Enterprise binding is
//!   reached through its configured API URL and token rather than failing on a
//!   public-GitHub-only detection path. `github_merge_pr` and `gitlab_merge_mr`
//!   resolve their target by shelling `git remote get-url origin` and parse
//!   only `github.com`, so handing them a binding they were not pointed at is
//!   the one thing they cannot honour.
//! - It passes the head commit the readiness check approved as the forge's
//!   `sha` precondition, so a commit pushed while the check was in flight is
//!   refused by the forge instead of merged unlooked-at. Neither tool sends a
//!   precondition, so a merge through them lands whatever the branch head is
//!   by then.
//!
//! The press still only offers the merge when there is something to merge. The
//! session's binding is read first ([`App::session_request_of`]), and a session
//! bound to nothing is refused before any request is made. A bound request is
//! then read from its forge ([`fetch_snapshot`]) and asked whether it is green
//! and mergeable - the same `ready` verdict Auto-fix's "ready to merge" notice
//! and Auto-merge act on, which is fail-closed: a running check, a failing
//! check, a conflict, an unresolved review thread, a reviewer still asking for
//! changes, or a picture the poll could not read is never ready. A request that
//! is merged, closed or not ready is refused too, and nothing is sent to the
//! forge.
//!
//! A refusal is an alert box, not a status line: the press is a request for an
//! answer, and "nothing happened" is the one answer a click must never give.
//! The box is the single-button Material notice dialog ([`App::open_notice`]),
//! so it is dismissed with Enter, Esc or OK and takes no other key.
//!
//! Reading the request and merging it are network round trips, so they run on
//! the runtime and a later [`App::poll_merge_it_result`] applies the result: the
//! window is not frozen while the forge answers, and a refusal that lands after
//! the reader moved to another session is dropped rather than raised over the
//! wrong one.
//!
//! Once the forge reports the merge, [`merge_report`] tells the session what
//! landed, so the transcript of the session the press was made in records the
//! outcome and the reader learns which commit arrived.
//!
//! Dependencies: `codemason-agent` (the request source, the snapshot, its
//! `ready` verdict and the merge itself), `codemason-types` (the credential
//! redactor), the session dispatch path ([`App::dispatch_message`]) and the
//! housekeeping poll ([`App::housekeeping`]).

use std::sync::Arc;

use codemason_agent::autofix::{
    MergeOutcome, Snapshot, TriggerKind, fetch_snapshot, merge_request,
};
use codemason_agent::project::ProjectRemote;
use codemason_agent::project::requests::{RequestSource, RequestState};
use codemason_storage::SessionRequest;

use super::App;
use super::autofix::label_of;
use super::session_ops::recover_poisoned;
use super::{MessageOrigin, QueuedInput};

/// The headline of the alert box a refused press raises. Its body says which
/// request, and what held it back.
pub const MERGE_IT_REFUSED_TITLE: &str = "Can't merge";

/// How many hex characters of a commit a report shows, which is what the forge
/// and `git log --oneline` show.
const SHORT_SHA: usize = 7;

/// The commit `head_sha` cut to [`SHORT_SHA`] characters.
///
/// # Arguments
///
/// * `head_sha` - the full hash the readiness check approved.
#[must_use]
pub fn short_sha(head_sha: &str) -> String {
    head_sha.chars().take(SHORT_SHA).collect()
}

/// The turn the entry injects once the forge has merged the request.
///
/// It says the merge is already done, so the session does not go looking for a
/// tool to run: what is left is to tell the reader which commit landed.
///
/// The request is named as a value rather than left for the session to work
/// out: a session can be bound to one request and have earlier ones in its
/// history, and the report must be about the one that was merged.
///
/// # Arguments
///
/// * `label` - the request as the forge names it, `PR #12` or `MR !5`.
/// * `url` - the request's browser URL.
/// * `head_sha` - the commit the merge landed at.
/// * `note` - what clean-up the merge could not finish, if anything.
#[must_use]
pub fn merge_report(label: &str, url: &str, head_sha: &str, note: Option<&str>) -> String {
    let note = match note {
        Some(note) => format!("\n\n{note}"),
        None => String::new(),
    };
    format!(
        "Merged {label} at {}.\n\n\
         This was done for you when the entry was pressed, not by a tool call, so there is \
         nothing left to merge and nothing to check: {url} is merged, at exactly the commit \
         the readiness check approved ({head_sha}). A commit pushed after that check is \
         refused by the forge rather than merged, so no unchecked commit can have landed.{note}\n\n\
         Tell the reader in one line which commit landed, then stop.",
        short_sha(head_sha)
    )
}

/// What a **Merge it** press asked the forge for, and whether it may happen.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum MergeVerdict {
    /// The request is open, green and mergeable, and its merge must be
    /// performed at exactly this commit.
    Ready {
        /// The head commit the check saw. Handing it to the forge as the merge
        /// precondition is what stops a later push from being merged unseen.
        head_sha: String,
    },
    /// Refused: the alert box says why, and nothing is sent to the forge.
    Refuse {
        /// The alert box's body.
        message: String,
    },
}

/// What a **Merge it** press did once the forge answered.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum MergeResult {
    /// The forge merged the request at `head_sha`.
    Merged {
        /// The request as the forge names it, `PR #12` or `MR !5`.
        label: String,
        /// The request's browser URL.
        url: String,
        /// The commit the merge landed at.
        head_sha: String,
        /// What clean-up the merge could not finish, if anything.
        note: Option<String>,
    },
    /// Nothing was merged. `message` is the alert box's body: a readiness
    /// refusal, a forge that refused the merge, or a request that could not be
    /// read at all.
    Refuse {
        /// The alert box's body.
        message: String,
    },
}

/// One finished press, waiting for the UI thread to apply it.
#[derive(Debug, Clone)]
pub struct MergeCheck {
    /// The session that was focused when the entry was pressed. A refusal
    /// belongs to it: one that lands after the reader moved on raises nothing.
    pub session_id: String,
    /// What the press did.
    pub result: MergeResult,
}

/// Decide whether `snapshot` may be merged.
///
/// # Arguments
///
/// * `label` - the request as the forge names it, `PR #12` or `MR !5`.
/// * `snapshot` - the forge's view of the request.
#[must_use]
pub fn merge_verdict(label: &str, snapshot: &Snapshot) -> MergeVerdict {
    if snapshot.state != RequestState::Open {
        return MergeVerdict::Refuse {
            message: format!(
                "{label} is {}; there is nothing to merge.",
                snapshot.state.as_str()
            ),
        };
    }
    if snapshot.ready {
        return MergeVerdict::Ready {
            head_sha: snapshot.head_sha.clone(),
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

/// Read the request, decide, and merge it when the check allows - the whole
/// round trip one press spawns.
///
/// Both the read and the merge name the request through `remote`, which
/// [`App::merge_source_for`] built from the session's binding, and the merge
/// carries the checked commit as its precondition. The press cannot be
/// redirected by anything the checkout says.
///
/// # Arguments
///
/// * `source` - the forge client for the binding's host.
/// * `remote` - the binding's host and repository.
/// * `number` - the request's number or iid.
/// * `label` - the request as the forge names it, for the messages.
/// * `url` - the request's browser URL, for the report.
async fn check_and_merge(
    source: &RequestSource,
    remote: &ProjectRemote,
    number: u64,
    label: &str,
    url: &str,
) -> MergeResult {
    let snapshot = match fetch_snapshot(source, remote, number).await {
        Ok(snapshot) => snapshot,
        Err(e) => {
            return MergeResult::Refuse {
                // The forge's own failure text can quote the response body a
                // credential was sent in, so it is redacted before it is shown.
                message: format!(
                    "{label} could not be read from the forge: {}",
                    codemason_types::sanitize::redact_secrets(&e.to_string())
                ),
            };
        }
    };
    let head_sha = match merge_verdict(label, &snapshot) {
        MergeVerdict::Refuse { message } => return MergeResult::Refuse { message },
        MergeVerdict::Ready { head_sha } => head_sha,
    };
    // A press is a one-shot request made by the reader, not a setting that can
    // be turned off mid-flight, so the merge is never cancelled from here. The
    // commit it lands is pinned by `snapshot.head_sha`.
    let always_armed = || true;
    match merge_request(source, remote, number, &snapshot, &always_armed).await {
        Ok(MergeOutcome::Merged(note)) => MergeResult::Merged {
            label: label.to_string(),
            url: url.to_string(),
            head_sha,
            note,
        },
        Ok(MergeOutcome::Cancelled) => MergeResult::Refuse {
            message: format!("{label} was not merged."),
        },
        Ok(MergeOutcome::Failed(reason)) => MergeResult::Refuse {
            message: format!("{label} could not be merged: {reason}"),
        },
        Err(e) => MergeResult::Refuse {
            message: format!(
                "{label} could not be merged: {}",
                codemason_types::sanitize::redact_secrets(&e.to_string())
            ),
        },
    }
}

impl App {
    /// Merge the request the focused session is bound to, once the forge says
    /// that request is green and mergeable.
    ///
    /// A press with no session, with a session bound to no request, with a
    /// binding that cannot be read, or with no credentials for the request's
    /// forge raises its alert box at once - none of those needs the network. The
    /// rest is a round trip, so [`check_and_merge`] runs on the runtime and
    /// [`App::poll_merge_it_result`] applies it: the press returns at once.
    ///
    /// A turn already running takes the report onto the input queue rather than
    /// overlapping it, as every other app-dispatched turn does.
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
            self.status = "merge it: still working on the request".to_string();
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
            let result = check_and_merge(&source, &remote, number, &label, &url).await;
            let mut guard = recover_poisoned(slot.lock(), "merge_it_check");
            *guard = Some(MergeCheck { session_id, result });
        });
    }

    /// Apply a finished press that [`App::merge_it`] left on the runtime,
    /// injecting the report or raising the refusal.
    ///
    /// A refusal belongs to the session that was focused when the entry was
    /// pressed: if the reader moved to another session before it landed, it is
    /// dropped rather than raised over the wrong one. A merge that already
    /// happened is a fact about the forge, so it is reported in the status line
    /// even then rather than leaving the window silent about it.
    ///
    /// # Returns
    ///
    /// `true` when a finished press was taken off the slot, so a caller can tell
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
            if let MergeResult::Merged {
                label, head_sha, ..
            } = &check.result
            {
                self.status = format!("merge it: {label} merged at {}", short_sha(head_sha));
            }
            tracing::debug!(
                session_id = check.session_id,
                "merge it: the press landed after the session changed; not reported there"
            );
            return true;
        }
        match check.result {
            MergeResult::Refuse { message } => {
                self.open_notice(MERGE_IT_REFUSED_TITLE, message, None);
            }
            MergeResult::Merged {
                label,
                url,
                head_sha,
                note,
            } => {
                self.start_merge_turn(merge_report(&label, &url, &head_sha, note.as_deref()));
            }
        }
        true
    }

    /// Whether a press is still running, so a second press does not start a
    /// competing check that overwrites the first one's result, and so the window
    /// keeps waking for the pass that applies it.
    ///
    /// The worker holds a clone of the slot from the moment the press spawns
    /// until it has deposited, so `Arc::strong_count > 1` is exactly "a result
    /// will still arrive here". The slot itself is `None` throughout that
    /// window, which is why reading only the slot would report none.
    #[must_use]
    pub(crate) fn merge_it_check_outstanding(&self) -> bool {
        Arc::strong_count(&self.merge_it_check) > 1
            || recover_poisoned(self.merge_it_check.lock(), "merge_it_check").is_some()
    }

    /// The request's forge remote and an API client for it, built from the
    /// binding rather than from the focused project.
    ///
    /// The binding names the host, repository and forge it was made against, and
    /// that is the request this press was asked to merge: a project record that
    /// has since been re-pointed at another remote must not redirect it, and
    /// this is also what reaches a GitHub Enterprise host through its configured
    /// API URL.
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

    /// Dispatch the report for a merge that landed, or queue it behind the
    /// running turn.
    ///
    /// # Arguments
    ///
    /// * `prompt` - the turn [`merge_report`] built for the merge.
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

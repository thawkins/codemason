//! The Agent ribbon's **Merge it** command: the one click that merges the pull
//! request (or merge request) the focused session is bound to.
//!
//! Unlike **Wrap it** ([`crate::app::wrap_it`]), which hands the whole job to
//! the session, the merge is performed here, on the path Auto-merge already
//! uses ([`merge_request`]). Two of that path's properties are the reason, and
//! the tools a session could be told to call instead have neither:
//!
//! - It names the repository and the host from the **binding**
//!   (`App::merge_source_for`), never from the checkout's `origin`. A session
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
//! The press does not merge on the click. A merge lands a whole request on a
//! shared branch, so the press first raises a `Merge`/`Cancel` confirmation
//! ([`App::open_merge_it_confirm`]) naming the request it is about, with
//! `Cancel` selected so a stray `Enter` merges nothing; only the `Merge` answer
//! ([`App::merge_it_confirm_accept`]) reads the request and merges it - and it
//! merges the request the dialog named, so what was confirmed is what lands.
//!
//! The press still only offers the merge when there is something to merge. The
//! session's binding is read first (`App::session_request_of`), and a session
//! bound to nothing is refused before any request is made. A bound request is
//! then read from its forge ([`fetch_snapshot_with_reviews`]) and asked whether it is green
//! and mergeable - the same `ready` verdict Auto-fix's "ready to merge" notice
//! and Auto-merge act on, which is fail-closed: a running check, a failing
//! check, a conflict, an unresolved review thread, a reviewer still asking for
//! changes, or a picture the poll could not read is never ready. A request that
//! is merged, closed or not ready is refused too, and nothing is sent to the
//! forge.
//!
//! A refusal is an alert box, not a status line: the press is a request for an
//! answer, and "nothing happened" is the one answer a click must never give.
//! The box is the single-button Material notice dialog (`App::open_notice`),
//! so it is dismissed with Enter, Esc or OK and takes no other key.
//!
//! Reading the request and merging it are network round trips, so they run on
//! the runtime and a later [`App::poll_merge_it_result`] applies the result: the
//! window is not frozen while the forge answers. A result that lands after the
//! reader moved to another session goes to the session of the press: into its
//! transcript, never as a box over the wrong one.
//!
//! Once the forge reports the merge, [`merge_report`] tells the session what
//! landed, so the transcript of the session the press was made in records the
//! outcome and the reader learns which commit arrived.
//!
//! Dependencies: `codemason-agent` (the request source, the snapshot, its
//! `ready` verdict and the merge itself), `codemason-types` (the credential
//! redactor), the session dispatch path (`App::dispatch_message`) and the
//! housekeeping poll ([`App::housekeeping`]).

use std::sync::Arc;

use codemason_agent::autofix::{
    MergeOutcome, Snapshot, TriggerKind, automatic_review_can_start, fetch_snapshot_with_reviews,
    merge_request, review_hold,
};
use codemason_agent::project::ProjectRemote;
use codemason_agent::project::RemoteKind;
use codemason_agent::project::requests::{RequestSource, RequestState};
use codemason_storage::{SessionRequest, Storage};

use super::App;
use super::autofix::label_of;
use super::session_ops::recover_poisoned;
use super::{
    FixedTurnOutcome, MERGE_IT_CONFIRM_NO, MERGE_IT_CONFIRM_YES, MessageOrigin, PendingMergeIt,
};

/// The status line while the request is read and merged.
const CHECKING: &str = "merge it: checking the request...";

/// The headline of the confirmation an Agent-ribbon **Merge it** press raises
/// before it merges anything.
pub const MERGE_IT_CONFIRM_TITLE: &str = "Merge the request?";

/// The line the **Merge it** confirmation shows for `request`: which request it
/// is, where, and the branch that merges.
///
/// The number and repository are what the forge acts on, so they are named
/// rather than left to the reader to infer from the session.
///
/// # Arguments
///
/// * `request` - the request the press is asking about.
#[must_use]
pub fn merge_it_confirm_body(request: &SessionRequest) -> String {
    format!(
        "Merge {} in {} (branch {})?",
        label_of(request),
        request.repo,
        request.head_branch
    )
}

/// The headline of the alert box a refused press raises. Its body says which
/// request, and what held it back.
pub const MERGE_IT_REFUSED_TITLE: &str = "Can't merge";

/// How many hex characters of a commit a report shows, which is what the forge
/// and `git log --oneline` show.
const SHORT_SHA: usize = 7;

/// The commit `head_sha` cut to `SHORT_SHA` characters.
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
    /// The session that was focused when the entry was pressed. The result
    /// belongs to it, also when it is not selected any more.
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

/// The verdict the **Merge it** press acts on: the review hold (spec `prreview`
/// FR-033) for a request the forge calls ready, and then [`merge_verdict`].
///
/// The hold is asked only when `snapshot.ready`, as the watcher gates it, so a
/// request something else already holds back is refused for that reason - a
/// failing check, a conflict, an unresolved review thread - rather than for a
/// review that is due.
///
/// `review_due` says an automatic review can start at all (a watcher with a
/// reviewer is running); [`automatic_review_can_start`] narrows it to this
/// binding, so a binding the watcher does not poll (Auto-fix off or paused, the
/// session archived) is never held for a review that would never run.
///
/// # Arguments
///
/// * `label` - the request as the forge names it, `PR #12` or `MR !5`.
/// * `storage` - where the reviews codemason recorded are read from.
/// * `request` - the bound request.
/// * `kind` - the request's forge kind.
/// * `snapshot` - the forge's view of the request, with the recorded reviews.
/// * `review_enabled` - whether `vcs.review.enabled` is on.
/// * `review_due` - whether a watcher with a reviewer can start a review.
#[must_use]
pub fn merge_it_verdict(
    label: &str,
    storage: &Storage,
    request: &SessionRequest,
    kind: RemoteKind,
    snapshot: &Snapshot,
    review_enabled: bool,
    review_due: bool,
) -> MergeVerdict {
    if snapshot.ready {
        let due = review_enabled
            && review_due
            && automatic_review_can_start(storage, request, kind, snapshot);
        if let Some(reason) = review_hold(storage, request, kind, snapshot, review_enabled, due) {
            return MergeVerdict::Refuse {
                message: format!("{label} cannot be merged: {reason}."),
            };
        }
    }
    merge_verdict(label, snapshot)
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
/// The readiness verdict is the one Auto-merge acts on (spec `prreview`
/// FR-032, FR-033): the reviews codemason recorded as posted on the request
/// count as review items ([`fetch_snapshot_with_reviews`]), and an automatic
/// review that is due or running holds the verdict back ([`review_hold`]), so
/// the press cannot merge what Auto-merge would refuse.
///
/// Both the read and the merge name the request through `remote`, which
/// [`App::merge_source_for`] built from the session's binding, and the merge
/// carries the checked commit as its precondition. The press cannot be
/// redirected by anything the checkout says.
///
/// # Arguments
///
/// * `source` - the forge client for the binding's host.
/// * `request` - the bound request, naming the forge, repository and number.
/// * `remote` - the binding's host and repository.
/// * `storage` - where the reviews codemason recorded are read from.
/// * `review_enabled` - whether `vcs.review.enabled` is on.
/// * `review_due` - whether an automatic review can start at all: a watcher is
///   running with a reviewer wired.
async fn check_and_merge(
    source: &RequestSource,
    request: &SessionRequest,
    remote: &ProjectRemote,
    storage: &Storage,
    review_enabled: bool,
    review_due: bool,
) -> MergeResult {
    let label = label_of(request);
    let number = request.number;
    let snapshot = match fetch_snapshot_with_reviews(storage, source, remote, number).await {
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
    // spec `prreview` FR-032, FR-033: the press reads the verdict Auto-merge
    // acts on, which knows the reviews codemason recorded and the automatic
    // review that is due or running.
    let head_sha = match merge_it_verdict(
        &label,
        storage,
        request,
        remote.kind,
        &snapshot,
        review_enabled,
        review_due,
    ) {
        MergeVerdict::Refuse { message } => return MergeResult::Refuse { message },
        MergeVerdict::Ready { head_sha } => head_sha,
    };
    let url = request.web_url.clone();
    // A press is a one-shot request made by the reader, not a setting that can
    // be turned off mid-flight, so the merge is never cancelled from here. The
    // commit it lands is pinned by `snapshot.head_sha`.
    let always_armed = || true;
    match merge_request(source, remote, number, &snapshot, &always_armed).await {
        Ok(MergeOutcome::Merged(note)) => MergeResult::Merged {
            label,
            url,
            head_sha,
            note,
        },
        Ok(MergeOutcome::Queued(_)) => MergeResult::Refuse {
            message: format!(
                "{label} was added to the merge queue; it merges once the queue's checks pass."
            ),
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
    /// Ask to merge the request the focused session is bound to.
    ///
    /// The press merges nothing itself: it refuses at once when there is nothing
    /// that could be merged (no session, no binding, an unreadable binding, no
    /// credentials for the request's forge), and otherwise raises the
    /// `Merge`/`Cancel` confirmation naming the request. Answering `Merge`
    /// ([`App::merge_it_confirm_accept`]) is what reads the request from its
    /// forge and merges it once it is green and mergeable.
    ///
    /// The refusals raise the alert box rather than being deferred to the
    /// confirmation: asking "merge this?" and then refusing would be a question
    /// whose answer the press already knew.
    pub fn merge_it(&mut self) {
        // A press while the question is still on screen leaves it as it is: the
        // reader is already being asked about one request.
        if self.merge_it_confirm.is_some() {
            return;
        }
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
        if let Err(message) = self.request_source_for(&request) {
            self.open_notice(MERGE_IT_REFUSED_TITLE, message, None);
            return;
        }
        self.open_merge_it_confirm(session_id, request);
    }

    /// Arm the `Merge`/`Cancel` confirmation for `request`.
    ///
    /// Only arms the question: nothing is sent to the forge until the reader
    /// answers `Merge` ([`App::merge_it_confirm_accept`]). The selection resets
    /// to `Cancel` every time it opens, so a stray `Enter` merges nothing.
    ///
    /// Public so a frontend test can raise the dialog without a live forge.
    ///
    /// # Arguments
    ///
    /// * `session_id` - the session the press was made in.
    /// * `request` - the request the dialog names, and the one a `Merge` lands.
    pub fn open_merge_it_confirm(&mut self, session_id: String, request: SessionRequest) {
        self.merge_it_confirm = Some(PendingMergeIt {
            session_id,
            request,
            selected: MERGE_IT_CONFIRM_NO,
        });
    }

    /// Whether the **Merge it** confirmation is on screen.
    #[must_use]
    pub fn merge_it_confirm_open(&self) -> bool {
        self.merge_it_confirm.is_some()
    }

    /// Whether the confirmation's selection is on `Merge`.
    #[must_use]
    pub fn merge_it_confirm_is_yes(&self) -> bool {
        self.merge_it_confirm
            .as_ref()
            .is_some_and(|pending| pending.selected == MERGE_IT_CONFIRM_YES)
    }

    /// Flip the confirmation between `Merge` and `Cancel`.
    ///
    /// The dialog offers exactly two answers, so any horizontal move (`Left` /
    /// `Right` / `Tab` / `BackTab`) simply toggles the current selection.
    pub fn merge_it_confirm_toggle(&mut self) {
        let Some(pending) = self.merge_it_confirm.as_mut() else {
            return;
        };
        pending.selected = if pending.selected == MERGE_IT_CONFIRM_YES {
            MERGE_IT_CONFIRM_NO
        } else {
            MERGE_IT_CONFIRM_YES
        };
    }

    /// Dismiss the confirmation without merging (`Cancel`, `Esc`, or a click
    /// outside it). Nothing is sent to the forge and the binding is untouched.
    pub fn merge_it_confirm_cancel(&mut self) {
        self.merge_it_confirm = None;
    }

    /// Answer the confirmation with `Merge`: read the request it named from that
    /// request's forge and merge it once it is green and mergeable.
    ///
    /// The request merged is the one the dialog named, not whatever the session
    /// is bound to by the time the answer arrives: what the reader confirmed is
    /// what lands. The rest is [`App::merge_it`]'s path - the readiness check,
    /// the pinned `sha`, and the report - so a request that is not ready is
    /// refused by the same alert box rather than merged.
    pub fn merge_it_confirm_accept(&mut self) {
        let Some(pending) = self.merge_it_confirm.take() else {
            return;
        };
        let PendingMergeIt {
            session_id,
            request,
            ..
        } = pending;
        let (remote, source) = match self.request_source_for(&request) {
            Ok(pair) => pair,
            Err(message) => {
                self.open_notice(MERGE_IT_REFUSED_TITLE, message, None);
                return;
            }
        };
        let slot = Arc::clone(&self.merge_it_check);
        // spec `prreview` FR-032, FR-033: the press reads the verdict Auto-merge
        // acts on, which knows the reviews codemason recorded and the automatic
        // review that is due or running.
        let storage = Arc::clone(&self.storage);
        let review_enabled = self
            .session_processor
            .load_config_cached()
            .vcs
            .review
            .enabled();
        let review_due = self.autofix_wake.is_some() && self.autofix_reviewer_wired;
        self.status = CHECKING.to_string();
        tokio::spawn(async move {
            let result = check_and_merge(
                &source,
                &request,
                &remote,
                &storage,
                review_enabled,
                review_due,
            )
            .await;
            let mut guard = recover_poisoned(slot.lock(), "merge_it_check");
            *guard = Some(MergeCheck { session_id, result });
        });
    }

    /// Apply a finished press that [`App::merge_it`] left on the runtime,
    /// injecting the report or raising the refusal.
    ///
    /// The result belongs to the session that was focused when the entry was
    /// pressed. If the reader moved to another session before it landed, a
    /// refusal goes into the transcript of the first one instead of a box over
    /// the wrong one, and the report turn starts there. A merge that already
    /// happened is a fact about the forge, so the status line names it too, and
    /// the session is told of it when no turn can: when its queue is busy or
    /// full, or when it is closed, for when it is opened again. A full queue of
    /// the selected session is reported in the same way.
    ///
    /// # Returns
    ///
    /// `true` when a finished press was taken off the slot, so a caller can tell
    /// "applied" from "still running".
    pub fn poll_merge_it_result(&mut self) -> bool {
        let check = {
            let mut guard = recover_poisoned(self.merge_it_check.lock(), "merge_it_check");
            guard.take()
        };
        let Some(MergeCheck { session_id, result }) = check else {
            return false;
        };
        let selected = self.is_current_session(&session_id);
        match result {
            MergeResult::Refuse { message } if selected => {
                self.open_notice(MERGE_IT_REFUSED_TITLE, message, None);
            }
            MergeResult::Refuse { message } => {
                self.report_to_session(&session_id, &format!("[warn] merge it: {message}"));
            }
            MergeResult::Merged {
                label,
                url,
                head_sha,
                note,
            } => {
                let turn = merge_report(&label, &url, &head_sha, note.as_deref());
                let outcome = self.with_open_session(&session_id, |app| app.start_merge_turn(turn));
                let full = outcome == Some(FixedTurnOutcome::QueueFull);
                if !selected || full {
                    let mut merged =
                        crate::status_text::merge_it_done(&label, &short_sha(&head_sha));
                    if full {
                        merged.push_str(
                            ", but the queue is full, so its report to the agent was not queued",
                        );
                    }
                    if outcome != Some(FixedTurnOutcome::Dispatched) {
                        let note = note.map(|note| format!("\n{note}")).unwrap_or_default();
                        self.report_to_session(&session_id, &format!("{merged}\n{url}{note}"));
                    }
                    if selected {
                        self.with_open_session(&session_id, |app| app.status = merged);
                    } else {
                        self.status = merged;
                    }
                }
            }
        }
        if !selected || self.has_session_window(&session_id) {
            self.end_check_status(&session_id, CHECKING);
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
    /// that is the request the press asked about: a project record that has
    /// since been re-pointed at another remote must not redirect it, and this is
    /// also what reaches a GitHub Enterprise host through its configured API
    /// URL. Both entries that act on a bound request read it through here.
    ///
    /// # Errors
    ///
    /// Returns why no client could be built: an unknown forge spelling, or no
    /// credentials for the host.
    pub(crate) fn request_source_for(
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
    ///
    /// # Returns
    ///
    /// What became of the turn.
    fn start_merge_turn(&mut self, prompt: String) -> FixedTurnOutcome {
        self.dispatch_fixed_turn(prompt, MessageOrigin::MergeIt, "merge it")
    }
}

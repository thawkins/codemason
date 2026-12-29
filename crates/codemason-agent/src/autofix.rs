//! Auto-fix watcher (spec SESSIONMENU D5, FR-17 to FR-20).
//!
//! A session bound to a pull request (GitHub) or merge request (GitLab)
//! with Auto-fix on is polled on a fixed interval. Each poll reads the
//! request's state and head commit, its CI result for that commit, whether
//! it conflicts with its target, and its review comments. Anything new
//! becomes an [`Event::AutofixTrigger`] carrying a prompt for the session;
//! the TUI sends it as a user message (or queues it when the session is
//! busy).
//!
//! - Dedup: each item is recorded in storage (`autofix_events`) once it has
//!   woken the session, so a restart neither loses nor repeats a trigger, and
//!   a second codemason process that loses the insert race does not wake the
//!   session again. The read (`new_autofix_items`) only shapes the prompt; the
//!   scope is applied again inside the recording write's single immediate
//!   transaction, so two polls landing either side of a push cannot both
//!   record the same item. How far back an item is looked for depends on what
//!   it describes ([`TriggerKind::dedup_scope`]): a job or a conflict is a
//!   result about one commit and is new again on the next commit; a review
//!   comment is a request from a person and is reported once for the life of
//!   the binding, because the usual answer to it - a new commit - must not
//!   present it as new again. That history belongs to the binding, not to the
//!   session: binding a different request clears it, so a rebind between two
//!   hosts cannot have one host's note suppress the other's.
//! - Attempt cap: at most `max_attempts` wake-ups per trigger kind per head
//!   commit, and at most `max_total_attempts` per request across all its
//!   commits (the per-commit count restarts on every push); one more pauses
//!   Auto-fix and tells the user instead.
//! - Lifecycle: a merged or closed request is reported once and is no
//!   longer polled; the binding stays so `Open PR/MR` still works.
//!
//! - Stale results: a poll's result is stored and acted on only while the
//!   session is still bound to the same request with Auto-fix on, checked
//!   in the same write, so a rebind or `/autofix off` during a poll wins.
//! - Logs: a failed job's log is read only when it is about to wake the
//!   session, its download is bounded to its tail, and credentials are
//!   redacted before it reaches the prompt.
//!
//! Review comments come from the REST API, which has no resolved state on
//! GitHub; the resolved review threads are read over GraphQL and their
//! comments are left out, so an answered comment never wakes the session.
//! A review that requests changes counts even with an empty body, and the
//! PR's conversation comments (`/issues/{n}/comments`) count too: that is
//! where "please also handle X" usually lands. Dedup on comment id keeps each
//! remaining comment to one wake-up (spec R1).
//!
//! - Ready: the one good-news case. When the forge reports the request as
//!   mergeable and the poll found nothing outstanding - no failed check, none
//!   still running, no conflict, no unresolved review thread, no outstanding
//!   "request changes" - a [`READY_KIND`] notice is published once per head
//!   commit, so the user is told the request can land instead of the poll being
//!   silent. It also carries a prompt, so the session is woken to confirm and
//!   report the mergeable commit; `vcs.autofix.wake_on_green: false` leaves the
//!   notice alone. Both shapes share one row, one dedup and one
//!   suppression rule, and neither merges anything (that is Auto-merge's, which
//!   owns the same verdict). CI has to be a positive result for that commit
//!   rather than the absence of a failure: on GitLab the head commit needs a
//!   successful pipeline, because a missing, older-commit, `manual`, `skipped`
//!   or job-less failed pipeline supports no "green" claim and `mergeable`
//!   alone is reported for a merge request whose pipeline is optional. The
//!   review-thread list and each thread's comments are walked to their last
//!   page: an unread page would leave an answered comment looking outstanding
//!   for ever, or let another author's comment pass as the agent's own. A plain
//!   conversation comment or a non-resolvable GitLab note does not hold it
//!   back: the forge does not gate a merge on one and it never resolves.
//!   Anything unknown (no token user, an unread thread list) is never reported
//!   as ready, and a commit the session was woken about is never reported
//!   ready - the commit carrying the fix is. Both of those are decided in the
//!   recording write's own transaction, so a second process cannot slip a
//!   wake-up in between.
//! - Pending review (spec `prreview` FR-032, FR-033): an unresolved thread
//!   holding a recorded codemason review's finding holds the ready verdict and
//!   Auto-merge back, as does an automatic review that is due (review on, same
//!   repository, none recorded yet) or running. The reason is named in the
//!   heartbeat's problems when nothing else holds the verdict; a failed or
//!   abandoned review, or turning the feature off, ends the hold.
//!
//! Depends on the GitHub and GitLab clients in `codemason-tools-vcs` and the
//! request helpers in [`crate::project::requests`].

use std::collections::{HashMap, HashSet};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex, PoisonError};
use std::time::Duration;

use codemason_storage::{
    DedupScope, PrReview, PrReviewClaimMode, PrReviewState, RequestKey, SessionRequest, Storage,
    review_is_abandoned,
};
use futures::FutureExt as _;
use serde_json::Value;
use tokio::sync::Notify;

use crate::event::{Event, EventBus, RequestIdentity};
use crate::pr_review::{PrReviewer, ReviewTarget};
use crate::project::requests::{
    FetchError, RequestInfo, RequestSource, RequestState, github_conflicts, github_list,
    github_list_complete, github_same_repo, gitlab_conflicts,
};
use crate::project::{Project, ProjectRemote, RemoteKind};

/// Lines of a failed job's log included in a wake-up prompt.
const LOG_TAIL_LINES: usize = 40;
/// Largest job log read, in bytes; only its tail is used.
const LOG_LIMIT_BYTES: usize = 4 * 1024 * 1024;
/// Pages read per list endpoint per poll.
const MAX_PAGES: u32 = 10;
/// Requests one poll may spend walking a pull request's review threads.
///
/// The thread list and each thread's comment list are separate connections, so
/// the page caps alone allow `MAX_PAGES` requests for the threads plus up to
/// `MAX_PAGES` for every thread's comments - a pull request with a hundred
/// threads would cost over a thousand requests in one poll, which is how a
/// single busy request starves every other binding.
///
/// A walk that runs out of budget is reported as **unread**, never as
/// complete: the thread that still holds someone else's comment can be the one
/// the walk never reached.
const REVIEW_REQUEST_BUDGET: u32 = 16;

/// The most a wake-up prompt may reach, in bytes.
///
/// A wake-up quotes every item that is new since the last poll, and a busy
/// request produces them in arbitrary volume: a hundred review comments, a
/// check whose text is a whole stack trace, a job log tail. Unbounded, the
/// prompt can outgrow the model's context exactly on the turn that has to
/// land, and the session is woken to a request the provider rejects. The
/// ceiling is deliberately generous - 16 KiB is thousands of words, far more
/// than the work needs to start - and it is spent on the quoted items last,
/// after the guard rail and the request's own description, so truncation can
/// never take away the instruction.
const MAX_PROMPT_BYTES: usize = 16 * 1024;

/// The most one quoted item may reach, in bytes, before it is cut.
///
/// One item is a comment, a failed check's summary or a log tail. A single
/// 64 KiB comment would otherwise spend the whole prompt's budget, so it is cut
/// with [`CUT_MARKER`] and the rest of the items still get quoted.
const MAX_ITEM_BYTES: usize = 2 * 1024;

/// How many items one wake-up quotes, at most.
///
/// A prompt is built per trigger kind, so this is a per-kind cap: a review
/// that collected forty comments while the watcher was down quotes the first
/// twenty and says how many it left out, rather than waking the session with
/// all forty and no room for the ask.
const MAX_QUOTED_ITEMS: usize = 20;

/// What a cut item ends with, so the model knows the quote is incomplete.
const CUT_MARKER: &str = " ... (cut)";

/// How a quoted finding from a recorded codemason review is attributed in the
/// wake-up prompt (spec `prreview` FR-029). The comment is written by the
/// token's user, but it is the reviewer's work, not the user's own note.
const REVIEW_AUTHOR: &str = "codemason review";

/// Room kept in the prompt budget for the "N more not quoted" line.
///
/// The marker is written only after the last kept item, so it is charged
/// against the budget whether or not anything is left out; a run of digits and
/// `-  more not quoted` is far under this.
const OMITTED_MARKER_RESERVE: usize = 64;

/// Stored spelling of the informational "nothing is outstanding" notice. It is
/// not a [`TriggerKind`]: it carries no prompt and wakes nothing.
///
/// The spelling itself lives in the table's owner
/// ([`codemason_storage::NOTICE_KIND`]), so a reader of `autofix_events` cannot
/// disagree with the writer about it.
pub const READY_KIND: &str = codemason_storage::NOTICE_KIND;
/// Stored spelling of the lifecycle notice that a request merged or closed and
/// Auto-fix stopped watching it. One row per head commit, so two processes
/// publish it once.
pub const CLOSED_KIND: &str = "closed";

/// The longest a binding is backed off after failing polls.
///
/// A forge that is down, or that has refused the poll for rate limiting, is
/// not made better by asking again every period. The retry doubles per
/// consecutive failure up to this ceiling and resets the moment a poll
/// succeeds. A forge that named its own wait (`Retry-After`,
/// `x-ratelimit-reset`) is obeyed instead, up to the same ceiling - so a
/// `Retry-After: 120` is honoured, not clamped to a token delay.
const MAX_BACKOFF: Duration = Duration::from_hours(1);

/// Per-binding poll health: how many polls in a row have failed, and when the
/// next one may run.
#[derive(Debug, Clone, Copy)]
struct PollBackoff {
    /// Consecutive failed polls since the last success.
    failures: u32,
    /// When the next poll may run.
    retry_at: tokio::time::Instant,
}

/// How Auto-fix treats a bound request.
///
/// One definition for every surface that names it - the panel's badge, the
/// `autofix_status` tool, `/autofix status` and the session menu - so the four
/// print the same [`Self::word`] and cannot drift apart.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub enum AutofixMode {
    /// Watching: a failed check, a conflict or a review wakes the session.
    On,
    /// Paused after too many attempts: waiting on the user.
    Paused,
    /// Turned off for this request: not watched at all.
    Off,
}

impl AutofixMode {
    /// The mode of an Auto-fix state's `(enabled, paused)` pair.
    ///
    /// # Arguments
    ///
    /// * `enabled` - whether Auto-fix is on for the request.
    /// * `paused` - whether it is paused after too many attempts.
    ///
    /// # Returns
    ///
    /// `off` when Auto-fix is disabled, `paused` when it is paused, else `on`.
    #[must_use]
    pub const fn of(enabled: bool, paused: bool) -> Self {
        match (enabled, paused) {
            (false, _) => Self::Off,
            (true, true) => Self::Paused,
            (true, false) => Self::On,
        }
    }

    /// The mode's word, as every surface prints it.
    ///
    /// # Returns
    ///
    /// `on`, `paused` or `off`.
    #[must_use]
    pub const fn word(self) -> &'static str {
        match self {
            Self::On => "on",
            Self::Paused => "paused",
            Self::Off => "off",
        }
    }

    /// The mode's sort rank: watching first, then paused, then off.
    ///
    /// # Returns
    ///
    /// `0` for `on`, `1` for `paused`, `2` for `off`.
    #[must_use]
    pub const fn rank(self) -> u8 {
        match self {
            Self::On => 0,
            Self::Paused => 1,
            Self::Off => 2,
        }
    }
}

/// What woke a session.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum TriggerKind {
    /// CI failed for the head commit.
    Ci,
    /// The request conflicts with its target branch.
    Conflict,
    /// A new review comment by someone else.
    Review,
}

impl TriggerKind {
    /// Every kind, in the order the surfaces report them.
    ///
    /// The one list: the panel's attempt counts, the `autofix_status` tool and
    /// `/autofix status` all read it, so a new kind is added here only.
    ///
    /// # Returns
    ///
    /// `ci`, `conflict`, `review`.
    #[must_use]
    pub const fn all() -> [Self; 3] {
        [Self::Ci, Self::Conflict, Self::Review]
    }

    /// The stored spelling: `ci`, `conflict` or `review`.
    #[must_use]
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::Ci => codemason_types::autofix_text::CI_KEY,
            Self::Conflict => codemason_types::autofix_text::CONFLICT_KEY,
            Self::Review => codemason_types::autofix_text::REVIEW_KEY,
        }
    }

    /// Status-line wording, e.g. `CI failed`.
    const fn label(self) -> &'static str {
        match self {
            Self::Ci => codemason_types::autofix_text::CI_LABEL,
            Self::Conflict => codemason_types::autofix_text::CONFLICT_LABEL,
            Self::Review => codemason_types::autofix_text::REVIEW_LABEL,
        }
    }

    /// How far back an item of this kind is looked for before it counts as
    /// new.
    ///
    /// CI and conflict items describe one commit's state and are keyed by a
    /// per-commit id (a check run, a pipeline job, the conflict itself), so
    /// they dedup per head commit: a new commit is a new result worth
    /// reporting.
    ///
    /// Review items are requests from a person, keyed by the comment's own
    /// id, and the answer to one is a new commit. Deduping those per commit
    /// made every push re-present the comments it answered as new - waking
    /// the session about an `isOutdated` comment it had already fixed and
    /// spending the attempt cap on it until Auto-fix paused. They dedup for
    /// the life of the binding instead.
    #[must_use]
    pub const fn dedup_scope(self) -> DedupScope {
        match self {
            Self::Ci | Self::Conflict => DedupScope::HeadCommit,
            Self::Review => DedupScope::Ever,
        }
    }
}

/// Where a failed job's log can be read. Logs are fetched only for jobs
/// that are about to wake the session, never for one already acted on.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum JobLog {
    /// A GitHub Actions workflow job id.
    GitHubJob(u64),
    /// A GitLab job id.
    GitLabJob(u64),
}

/// One thing a trigger can be about: a failed job, the conflict, or a
/// comment.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct TriggerItem {
    /// Stable id, unique within its kind (e.g. `check:123`, `note:9`).
    pub id: String,
    /// Prompt text describing it.
    pub text: String,
    /// The job log to append to `text`, when it is a failed job with one.
    pub log: Option<JobLog>,
}

impl TriggerItem {
    fn new(id: String, text: String) -> Self {
        Self {
            id,
            text,
            log: None,
        }
    }
}

/// A request as one poll saw it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Snapshot {
    /// Open, merged or closed.
    pub state: RequestState,
    /// Title.
    pub title: String,
    /// Head commit.
    pub head_sha: String,
    /// Source branch.
    pub source_branch: String,
    /// Items per trigger kind; empty kinds are left out.
    pub items: Vec<(TriggerKind, Vec<TriggerItem>)>,
    /// Whether the forge says the request can land and this poll found
    /// nothing outstanding: no failed check, no conflict, no unresolved
    /// review comment. False while anything is still running, and false when
    /// the poll could not read part of the picture (no token user, so no
    /// review comments) - an unknown state is never reported as ready.
    pub ready: bool,
    /// Whether the request's source branch lives in the repository it
    /// targets (not a fork), so auto-merge may delete it after merging.
    pub same_repo: bool,
    /// Why this poll could not report the request ready, in words worth showing
    /// a person, when it could not for a reason the forge made structural
    /// rather than incidental.
    ///
    /// This is what makes an unmergeable-by-design project explain itself: a
    /// GitLab project whose CI is optional still never reports "checks are
    /// green" for a commit with no pipeline, and without this the request would
    /// simply never be announced with no visible reason. Reported once per
    /// binding in the watcher's problems, not once per poll.
    pub not_ready_reason: Option<String>,
    /// What the forge reported about the request this poll, for the Auto-fix
    /// panel's card; [`ForgeStatus::default`] when the request is not open.
    pub status: ForgeStatus,
}

/// What one poll read about an open request, as the Auto-fix panel's card shows
/// it: the forge's merge verdict, the head commit's checks and the review
/// threads left open.
///
/// The watcher already reads all of this to decide readiness; it is stored
/// with the poll ([`Storage::record_autofix_poll`]) as JSON so the panel can
/// show it without asking the forge again. Every part is optional: a part the
/// poll could not read is `None` and shown as unknown, never as zero.
#[derive(Debug, Clone, Default, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub struct ForgeStatus {
    /// The forge's merge state word, upper-cased: GitHub's `mergeable_state`
    /// (`CLEAN`, `BLOCKED`, `BEHIND`, `DIRTY`, `UNSTABLE`, ...) or GitLab's
    /// `detailed_merge_status` (`MERGEABLE`, `CI_STILL_RUNNING`, ...).
    pub merge_state: Option<String>,
    /// Whether the forge says the request can be merged: `None` while it is
    /// still computing it.
    pub mergeable: Option<bool>,
    /// The head commit's checks, counted by outcome (GitHub).
    pub checks: Option<CheckTally>,
    /// The head pipeline's status word (GitLab), e.g. `success`, `running`.
    pub pipeline: Option<String>,
    /// Review threads left open by someone other than the token's user; `None`
    /// when the poll could not read them in full.
    pub unresolved_threads: Option<usize>,
    /// The watcher's own verdict: the request can be merged now and no
    /// automatic review holds it back ([`Snapshot::ready`], [`review_hold`]).
    /// The other parts do not decide it (a review that asks for changes is in
    /// none of them), so a reader takes it from here. `false` in a status
    /// stored before this field existed.
    #[serde(default)]
    pub ready: bool,
}

/// The head commit's checks, counted by outcome.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub struct CheckTally {
    /// Finished without failing (success, neutral, skipped).
    pub passed: usize,
    /// Queued or still running.
    pub running: usize,
    /// Failed, timed out, cancelled or errored.
    pub failed: usize,
}

impl CheckTally {
    /// The tally as the card prints it.
    ///
    /// # Returns
    ///
    /// `13/13 pass` when every check passed, `11 pass, 2 running` (with
    /// `, 1 failed`) otherwise, and `no checks` when there are none.
    #[must_use]
    pub fn text(&self) -> String {
        let total = self.passed + self.running + self.failed;
        if total == 0 {
            return "no checks".to_string();
        }
        if self.passed == total {
            return format!("{total}/{total} pass");
        }
        let mut parts = vec![format!("{} pass", self.passed)];
        if self.running > 0 {
            parts.push(format!("{} running", self.running));
        }
        if self.failed > 0 {
            parts.push(format!("{} failed", self.failed));
        }
        parts.join(", ")
    }
}

impl ForgeStatus {
    /// Read a status stored by [`Storage::record_autofix_poll`].
    ///
    /// # Arguments
    ///
    /// * `json` - the stored text.
    ///
    /// # Returns
    ///
    /// The status, or `None` when the text is not one.
    #[must_use]
    pub fn parse(json: &str) -> Option<Self> {
        serde_json::from_str(json).ok()
    }

    /// The merge verdict as the card prints it.
    ///
    /// # Returns
    ///
    /// e.g. `CLEAN, mergeable`, `BLOCKED, mergeable`, `DIRTY, not mergeable`;
    /// `None` when the poll read neither part.
    #[must_use]
    pub fn merge_text(&self) -> Option<String> {
        let verdict = self
            .mergeable
            .map(|ok| if ok { "mergeable" } else { "not mergeable" });
        match (self.merge_state.as_deref(), verdict) {
            (Some(state), Some(verdict)) => Some(format!("{state}, {verdict}")),
            (Some(state), None) => Some(state.to_string()),
            (None, Some(verdict)) => Some(verdict.to_string()),
            (None, None) => None,
        }
    }

    /// The card's status facts, in reading order: the merge verdict, the
    /// checks and the open review threads.
    ///
    /// # Returns
    ///
    /// e.g. `["CLEAN, mergeable", "checks 13/13 pass", "0 unresolved threads"]`;
    /// empty when the poll read nothing.
    #[must_use]
    pub fn facts(&self) -> Vec<String> {
        let mut parts = Vec::new();
        if let Some(merge) = self.merge_text() {
            parts.push(merge);
        }
        if let Some(checks) = &self.checks {
            parts.push(format!("checks {}", checks.text()));
        }
        if let Some(pipeline) = &self.pipeline {
            parts.push(format!("pipeline {pipeline}"));
        }
        if let Some(threads) = self.unresolved_threads {
            let noun = if threads == 1 { "thread" } else { "threads" };
            parts.push(format!("{threads} unresolved {noun}"));
        }
        parts
    }
}

/// Reads request `number` of the repository at `remote`: state, head
/// commit, failed CI jobs, conflict and review comments by anyone but the
/// token's own user. Every list endpoint is read page by page, up to
/// `MAX_PAGES` pages. When the token's user cannot be determined (for
/// example a GitHub App installation token, which `/user` refuses), review
/// comments are left out rather than the whole poll failing. Job logs are
/// not read here; see [`fetch_job_log`].
///
/// # Errors
///
/// Returns [`FetchError::RateLimited`] when the API's rate limit is
/// exhausted, and [`FetchError::Other`] for any other failure of a required
/// call.
pub async fn fetch_snapshot(
    source: &RequestSource,
    remote: &ProjectRemote,
    number: u64,
) -> Result<Snapshot, FetchError> {
    fetch_snapshot_with(
        source,
        remote,
        number,
        &mut TokenUsers::new(),
        &RecordedReviews::default(),
    )
    .await
}

/// [`fetch_snapshot`], counting the reviews codemason recorded as posted on the
/// request as review items, as the Auto-fix watcher's poll does (spec `prreview`
/// FR-029, FR-032).
///
/// This is the readiness verdict a caller outside a poll (**Merge it**) must
/// use: without the recorded reviews the review's own comments and review body
/// look like the token user's own notes, and a finding that is still open would
/// not hold the verdict back.
///
/// # Errors
///
/// Returns [`FetchError::Other`] when the recorded reviews cannot be read (an
/// unreadable review state is never taken as no findings), and whatever
/// [`fetch_snapshot`] returns for a failed read.
pub async fn fetch_snapshot_with_reviews(
    storage: &Storage,
    source: &RequestSource,
    remote: &ProjectRemote,
    number: u64,
) -> Result<Snapshot, FetchError> {
    let recorded = if remote.kind == RemoteKind::GitHub {
        match storage.posted_pr_reviews(&remote.host, &remote.path, number) {
            Ok(reviews) => RecordedReviews::from_reviews(&reviews),
            Err(e) => {
                return Err(FetchError::Other(format!(
                    "could not read the recorded reviews: {e}"
                )));
            }
        }
    } else {
        RecordedReviews::default()
    };
    fetch_snapshot_with(source, remote, number, &mut TokenUsers::new(), &recorded).await
}

/// The token user of each forge host, as read once per watcher poll (AF-06).
///
/// Every binding on one host is polled with that host's credentials, so the
/// token's user is the same for all of them: `GET /user` was asked once per
/// binding. Keyed by forge and host; `None` records a token whose user cannot
/// be read, so that is not asked again either.
type TokenUsers = HashMap<(RemoteKind, String), Option<String>>;

/// What one watcher poll learns about each forge host and shares across its
/// bindings (AF-06).
#[derive(Debug, Default)]
struct PollScope {
    /// The token user of each host, read once.
    users: TokenUsers,
    /// The hosts that refused a call for rate limiting; their remaining
    /// bindings wait for the next poll.
    rate_limited: HashSet<(RemoteKind, String)>,
}

/// One host's place in [`TokenUsers`].
type UserSlot<'a> = std::collections::hash_map::Entry<'a, (RemoteKind, String), Option<String>>;

/// [`fetch_snapshot`], reading the token's user through `users`.
async fn fetch_snapshot_with(
    source: &RequestSource,
    remote: &ProjectRemote,
    number: u64,
    users: &mut TokenUsers,
    recorded: &RecordedReviews,
) -> Result<Snapshot, FetchError> {
    let key = (remote.kind, remote.host.clone());
    match source {
        RequestSource::GitHub(client) => {
            github_snapshot(client, remote, number, users.entry(key), recorded).await
        }
        RequestSource::GitLab(client) => {
            gitlab_snapshot(client, remote, number, users.entry(key)).await
        }
    }
}

/// The token's user from `slot`, reading it with `read` the first time.
async fn token_user(
    slot: UserSlot<'_>,
    read: impl std::future::Future<Output = anyhow::Result<Value>>,
    field: &str,
) -> Result<Option<String>, FetchError> {
    match slot {
        UserSlot::Occupied(known) => Ok(known.get().clone()),
        UserSlot::Vacant(empty) => {
            let user = identity(read.await, field)?;
            Ok(empty.insert(user).clone())
        }
    }
}

/// The last `LOG_TAIL_LINES` lines of a failed job's log, with
/// credentials redacted; `None` when the log cannot be read or is empty.
pub async fn fetch_job_log(
    source: &RequestSource,
    remote: &ProjectRemote,
    log: &JobLog,
) -> Option<String> {
    // INTENTIONAL: a rate-limited read is logged inside; a caller without a poll scope has no use for it.
    job_log(source, remote, log).await.ok().flatten()
}

/// [`fetch_job_log`], telling a rate limit apart from a log that is simply
/// unavailable, so the watcher's poll can stop asking that host (AF-06).
///
/// # Errors
///
/// Returns [`FetchError::RateLimited`] when the forge refused the read for
/// rate limiting; any other failure is `Ok(None)`.
async fn job_log(
    source: &RequestSource,
    remote: &ProjectRemote,
    log: &JobLog,
) -> Result<Option<String>, FetchError> {
    let fetched = match (source, log) {
        (RequestSource::GitHub(client), JobLog::GitHubJob(id)) => client
            .get_bytes_tail(
                &format!("/repos/{}/actions/jobs/{id}/logs", remote.path),
                LOG_LIMIT_BYTES,
            )
            .await
            .map(|bytes| String::from_utf8_lossy(&bytes).into_owned()),
        (RequestSource::GitLab(client), JobLog::GitLabJob(id)) => {
            client
                .get_text_tail(
                    &format!(
                        "/projects/{}/jobs/{id}/trace",
                        codemason_tools_vcs::percent::encode_project_path(&remote.path)
                    ),
                    LOG_LIMIT_BYTES,
                )
                .await
        }
        _ => return Ok(None),
    };
    match fetched {
        Ok(text) => {
            // CI logs are where secrets get echoed (`set -x`, a failed
            // `curl -H "Authorization: ..."`); this text goes to the model
            // and the session store. Redact before truncating: cutting to the
            // tail first drops the header line of a multi-line secret (a PEM
            // key, a `KEY=<newline><value>` block), so neither the registry's
            // exact match nor the pattern layer recognises what is left.
            let redacted = codemason_types::sanitize::redact_secrets(&text);
            let tail = log_tail(&redacted);
            Ok((!tail.trim().is_empty()).then_some(tail))
        }
        Err(e) => {
            tracing::debug!(
                error = %codemason_types::sanitize::redact_secrets(&e.to_string()),
                ?log,
                "autofix: job log unavailable"
            );
            match FetchError::from_api(&e) {
                limited @ FetchError::RateLimited { .. } => Err(limited),
                _ => Ok(None),
            }
        }
    }
}

/// A request as a person reads it, named as its forge spells it: `PR #12`,
/// `MR !5`, or `request #12` for a forge this build does not know.
///
/// The one label every surface prints - the panel's rows, the
/// `autofix_status` tool, `/autofix status` and the wake-up prompt - so a new
/// forge is named in one place.
///
/// # Arguments
///
/// * `kind` - the request's forge, or `None` when it is not recognised.
/// * `number` - the request's number in that forge.
///
/// # Returns
///
/// The short label, e.g. `PR #12`.
#[must_use]
pub fn request_label(kind: Option<RemoteKind>, number: u64) -> String {
    let (short, sigil) = kind.map_or(("request", '#'), |kind| {
        let noun = kind.noun();
        (noun.short, noun.sigil)
    });
    format!("{short} {sigil}{number}")
}

/// The wake-up attempt count of `session_id` at `sha` for one kind.
///
/// The one read the panel, the `autofix_status` tool and `/autofix status` all
/// make, so the "unreadable is never zero" rule is stated once.
///
/// # Arguments
///
/// * `storage` - the database to read.
/// * `session_id` - the bound session.
/// * `sha` - the head commit the counts belong to.
/// * `kind` - the trigger kind's stored spelling (see [`TriggerKind::as_str`]).
///
/// # Returns
///
/// The count, or `None` when it could not be read: "nothing tried yet" is a
/// claim the caller cannot check, so an unreadable count is never reported as
/// `0`.
#[must_use]
pub fn attempt_count(storage: &Storage, session_id: &str, sha: &str, kind: &str) -> Option<u32> {
    match storage.autofix_attempts(session_id, sha, kind) {
        Ok(n) => Some(n),
        Err(e) => {
            tracing::warn!(error = %e, kind, "autofix: attempts unreadable");
            None
        }
    }
}

/// Every trigger kind's attempt count at `sha`, in [`TriggerKind::all`] order.
///
/// # Arguments
///
/// * `storage` - the database to read.
/// * `session_id` - the bound session.
/// * `sha` - the head commit the counts belong to.
///
/// # Returns
///
/// One `(stored spelling, count)` pair per kind; a count that could not be read
/// is `None` (see [`attempt_count`]).
#[must_use]
pub fn attempt_counts(
    storage: &Storage,
    session_id: &str,
    sha: &str,
) -> Vec<(&'static str, Option<u32>)> {
    TriggerKind::all()
        .into_iter()
        .map(|kind| {
            let key = kind.as_str();
            (key, attempt_count(storage, session_id, sha, key))
        })
        .collect()
}

/// The key a binding's poll health is held under.
///
/// The request itself, not the session: a session rebound to another request
/// must not inherit the old one's failures.
fn backoff_key(binding: &SessionRequest) -> String {
    format!(
        "{}|{}|{}|{}|{}",
        binding.session_id, binding.forge, binding.host, binding.repo, binding.number
    )
}

/// The last [`LOG_TAIL_LINES`] lines of `log`.
fn log_tail(log: &str) -> String {
    let lines: Vec<&str> = log.lines().collect();
    lines[lines.len().saturating_sub(LOG_TAIL_LINES)..].join("\n")
}

/// The `github_reply_review_thread` / `github_resolve_review_thread` parameter
/// the quoted review-thread id is passed as.
const THREAD_ID_PARAM: &str = "thread_id";
/// The `gitlab_reply_to_discussion` / `gitlab_resolve_discussion` parameter the
/// quoted discussion id is passed as.
const DISCUSSION_ID_PARAM: &str = "discussion_id";

/// How the prompt names the review conversation a quoted comment sits in.
///
/// The wake-up asks the agent to answer a comment and then resolve the thread
/// it is in, and both of those tools take an id. Carrying the id beside the
/// comment - labelled with the parameter name the tool takes, `thread_id` on
/// GitHub and `discussion_id` on GitLab - is what lets the agent do that from
/// the prompt alone, instead of searching the forge for the conversation it was
/// woken about.
#[derive(Debug, Clone, Copy)]
struct ThreadRef<'a> {
    /// The reply/resolve tool's parameter name for this id.
    param: &'a str,
    /// The id itself: a GitHub review thread node id, or a GitLab discussion id.
    id: &'a str,
}

/// Prompt text for one review comment.
///
/// `thread` names the conversation the comment sits in, when the poll could
/// read one. A conversation comment or a review body has no thread to resolve,
/// so those are quoted without it.
///
/// The body is redacted **before** the quote markers are added. Each line gains
/// a `  > ` prefix, which breaks an exact match for a registered secret that
/// spans a line break (a PEM key, a `KEY=<newline><value>` block): redacting
/// after quoting would leave the value in the prompt while the registry no
/// longer recognised it.
///
/// `location` is a repository path, which the commenter chooses, so it is
/// folded onto one line and its backticks escaped before it joins the header.
/// A path holding a newline followed by a `` `- mallory (thread_id PRRT_x) ``
/// run would otherwise close the code span and add a header line above the
/// quoted body that reads as this module's own words - and the reply and
/// resolve tools act on the id it names. The escape is [`quoted_branch`], the
/// same one the request's branch name already gets.
fn comment_text(
    author: &str,
    location: Option<String>,
    thread: Option<ThreadRef<'_>>,
    body: &str,
) -> String {
    let body = codemason_types::sanitize::redact_secrets(body);
    let place = location
        .map(|l| format!(" on `{}`", quoted_branch(&l)))
        .unwrap_or_default();
    // The id is ours, not the commenter's, so it goes on the `- author` line
    // ahead of the quoted body: whatever the body contains is drawn under a
    // `  > ` marker and can never be read as the identifier to act on.
    let conversation = thread
        .map(|t| format!(" ({} `{}`)", t.param, t.id))
        .unwrap_or_default();
    let quoted: String = body.lines().map(|l| format!("  > {l}\n")).collect();
    format!("- {author}{place}{conversation}:\n{}", quoted.trim_end())
}

fn push_kind(
    items: &mut Vec<(TriggerKind, Vec<TriggerItem>)>,
    kind: TriggerKind,
    found: Vec<TriggerItem>,
) {
    if !found.is_empty() {
        items.push((kind, found));
    }
}

/// The GraphQL node id of a REST review comment.
///
/// A comment whose `node_id` is missing is not an error: it simply cannot be in
/// a *resolved* thread the GraphQL walk named, so it is treated as outstanding
/// and can wake the session. That is the cautious direction - dropping the
/// comment instead would let an unseen review comment read as settled.
fn github_comment_node_id(comment: &Value) -> String {
    comment["node_id"].as_str().unwrap_or_default().to_string()
}

/// The GraphQL review-thread state of a GitHub pull request: what a poll needs
/// to tell an answered comment from an outstanding one, and a request whose
/// review conversations are all settled from one that still has an open thread.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
struct ReviewThreads {
    /// Node ids of the comments that sit in a **resolved** thread.
    resolved: HashSet<String>,
    /// Every comment node id seen, mapped to the id of the review thread it
    /// sits in.
    ///
    /// This is what the wake-up quotes beside the comment, so the agent it
    /// wakes can reply on the thread and resolve it: neither tool can find the
    /// conversation from the comment the prompt quotes.
    threads: HashMap<String, String>,
    /// Threads left open that hold a comment by someone other than the token's
    /// user. A thread of the user's own is theirs to resolve and must not hold
    /// a request back from being reported ready.
    unresolved: usize,
    /// Whether the thread state could be read at all. False when the query
    /// failed: an unread thread list is never taken as "all resolved".
    known: bool,
}

/// The reviews codemason recorded as posted on a pull request (spec `prreview`
/// FR-029): their forge ids and, for each, how many findings went in the
/// review body rather than in an inline comment.
///
/// Auto-fix normally skips everything the token's user wrote, because that is
/// the agent's own replies and its own notes. A recorded review is also
/// written by the token's user, but its comments and body are the reviewer's
/// work and must wake the session; a reply the agent made later sits under a
/// different review id and stays excluded.
#[derive(Debug, Clone, Default)]
struct RecordedReviews {
    /// Forge review id to the review's `body_findings` count.
    body_findings: HashMap<u64, u32>,
}

impl RecordedReviews {
    /// Builds the set from the `posted_pr_reviews` rows of one pull request.
    fn from_reviews(reviews: &[PrReview]) -> Self {
        let mut body_findings = HashMap::new();
        for review in reviews {
            if let Some(id) = review.review_id {
                body_findings.insert(id, review.body_findings);
            }
        }
        Self { body_findings }
    }

    /// Whether `review_id` belongs to a review codemason recorded as posted.
    fn is_recorded(&self, review_id: u64) -> bool {
        self.body_findings.contains_key(&review_id)
    }

    /// Whether the recorded review `review_id` holds findings that have no
    /// inline comment (its body lists them). A review with no such findings,
    /// or one that is not recorded, never wakes the session for its body.
    fn body_has_findings(&self, review_id: u64) -> bool {
        self.body_findings
            .get(&review_id)
            .is_some_and(|count| *count > 0)
    }

    /// Whether `comment` is an inline comment of a recorded review.
    fn owns_comment(&self, comment: &Value) -> bool {
        comment["pull_request_review_id"]
            .as_u64()
            .is_some_and(|id| self.is_recorded(id))
    }
}

/// `(has_next_page, end_cursor)` of one Relay connection page, or `None` when
/// the response carries no `pageInfo` at all.
///
/// A missing `pageInfo` is never read as "no more pages": the request always
/// asks for it, so its absence means the shape was not the one asked for, and
/// a page that cannot be shown to be the last one is not the last one.
fn page_info(connection: &Value) -> Option<(bool, Option<String>)> {
    let info = &connection["pageInfo"];
    if !info.is_object() {
        return None;
    }
    Some((
        info["hasNextPage"] == Value::Bool(true),
        info["endCursor"].as_str().map(str::to_string),
    ))
}

/// Every comment node of one review thread, following the connection's
/// `hasNextPage`.
///
/// `budget` is the poll's remaining request allowance, spent one request per
/// page read; running it out is reported the same way as any other unread
/// page.
///
/// # Returns
///
/// The thread's comments, or `None` when the list could not be read to its
/// end - which the caller must treat as unread rather than as empty. A comment
/// the walk never saw would count as outstanding for ever, and an unanswered
/// thread's later page could pass as the token user's own.
///
/// # Errors
///
/// Returns [`FetchError::RateLimited`] if a page was refused for rate limiting;
/// any other failure is reported as `None` (an unread page), so a poll degrades
/// instead of losing its CI and conflict triggers too.
async fn github_thread_comments(
    client: &codemason_tools_vcs::github::client::GitHubClient,
    thread: &Value,
    budget: &mut u32,
) -> Result<Option<Vec<Value>>, FetchError> {
    const QUERY: &str = "query($thread: ID!, $after: String) { \
        node(id: $thread) { ... on PullRequestReviewThread { \
            comments(first: 100, after: $after) { \
                pageInfo { hasNextPage endCursor } \
                nodes { id author { login } } \
            } \
        } } \
    }";
    let connection = &thread["comments"];
    let Some((has_next, cursor)) = page_info(connection) else {
        return Ok(None);
    };
    let Some(mut comments) = connection["nodes"].as_array().cloned() else {
        return Ok(None);
    };
    let mut has_next = has_next;
    let mut cursor = cursor;
    for _ in 1..MAX_PAGES {
        if !has_next {
            return Ok(Some(comments));
        }
        if *budget == 0 {
            tracing::debug!(
                "autofix: the review-thread request budget ran out reading one thread's comments"
            );
            return Ok(None);
        }
        *budget -= 1;
        let Some(thread_id) = thread["id"].as_str() else {
            return Ok(None);
        };
        let Some(after) = cursor.clone() else {
            return Ok(None);
        };
        let variables = serde_json::json!({ "thread": thread_id, "after": after });
        let body = match client.graphql(QUERY, &variables).await {
            Ok(body) => body,
            Err(e) => {
                // A rate limit is a poll-wide condition: the thread's other
                // pages cannot be read either, so it is surfaced rather than
                // read as "the thread has no comments".
                let classified = FetchError::from_api(&e);
                if matches!(classified, FetchError::RateLimited { .. }) {
                    return Err(classified);
                }
                tracing::debug!(
                    error = %codemason_types::sanitize::redact_secrets(&e.to_string()),
                    "autofix: GitHub review-thread comments unreadable past the first page"
                );
                return Ok(None);
            }
        };
        let connection = &body["data"]["node"]["comments"];
        let Some((next, next_cursor)) = page_info(connection) else {
            return Ok(None);
        };
        let Some(nodes) = connection["nodes"].as_array() else {
            return Ok(None);
        };
        comments.extend(nodes.iter().cloned());
        has_next = next;
        cursor = next_cursor;
    }
    // Ran out of pages with more still to read: the list is not complete.
    Ok((!has_next).then_some(comments))
}

/// The review-thread state of a pull request, read over GraphQL because the
/// REST comment list carries no resolved state.
///
/// A thread query that fails (an enterprise host without GraphQL, a rate
/// limit) yields [`ReviewThreads::known`] false with a `debug` record rather
/// than an error, so a poll degrades to the previous behaviour (every comment
/// counts, deduped by id) instead of losing its CI and conflict triggers too.
///
/// Both connections are walked to their end. A pull request can hold more than
/// one page of threads and a thread more than one page of comments, and
/// stopping at the first page is not a smaller answer but a wrong one: a
/// comment in an unread page is missing from [`ReviewThreads::resolved`] and so
/// counts as an outstanding review for ever (a request that can never be
/// reported ready), and a thread whose later page went unread could pass as the
/// token user's own (a request reported ready with someone else's comment still
/// open). Traversal that does not reach the end within [`MAX_PAGES`] requests
/// per connection, or within the poll's [`REVIEW_REQUEST_BUDGET`] requests in
/// all, therefore reports the list as unread, never as empty.
///
/// `recorded_nodes` names the comments of recorded codemason reviews (spec
/// `prreview` FR-029, FR-032): an unresolved thread holding one of them is
/// counted as unresolved even when every comment in it is by `me`, because the
/// review's comments are written by the token's user.
async fn github_review_threads(
    client: &codemason_tools_vcs::github::client::GitHubClient,
    repo: &str,
    number: u64,
    me: &str,
    recorded_nodes: &HashSet<String>,
) -> Result<ReviewThreads, FetchError> {
    let (owner, name) = repo.split_once('/').unwrap_or((repo, ""));
    // GraphQL takes the arguments as variables, never as query-string
    // parameters: a bodyless GET answers with the introspection schema, which
    // parses fine and yields no `reviewThreads`, silently reporting every
    // comment as unresolved.
    const QUERY: &str = "query($owner: String!, $name: String!, $number: Int!, \
        $threadsAfter: String) { \
        repository(owner: $owner, name: $name) { \
            pullRequest(number: $number) { \
                reviewThreads(first: 100, after: $threadsAfter) { \
                    pageInfo { hasNextPage endCursor } \
                    nodes { id isResolved comments(first: 100) { \
                        pageInfo { hasNextPage endCursor } \
                        nodes { id author { login } } } } \
                } \
            } \
        } \
    }";
    let mut state = ReviewThreads {
        resolved: HashSet::new(),
        threads: HashMap::new(),
        unresolved: 0,
        known: true,
    };
    let mut after: Option<String> = None;
    let mut pages = 0u32;
    let mut budget = REVIEW_REQUEST_BUDGET;
    loop {
        if budget == 0 {
            tracing::debug!(
                "autofix: the review-thread request budget ran out; \
                 the thread list is not known to be complete"
            );
            return Ok(ReviewThreads::default());
        }
        budget -= 1;
        pages += 1;
        let variables = serde_json::json!({
            "owner": owner,
            "name": name,
            "number": number,
            "threadsAfter": after,
        });
        let body = match client.graphql(QUERY, &variables).await {
            Ok(body) => body,
            Err(e) => {
                // A rate limit is a poll-wide condition: surface it so the
                // heartbeat records it and the binding backs off.
                let classified = FetchError::from_api(&e);
                if matches!(classified, FetchError::RateLimited { .. }) {
                    return Err(classified);
                }
                tracing::debug!(
                    error = %codemason_types::sanitize::redact_secrets(&e.to_string()),
                    "autofix: GitHub review-thread state unavailable; resolved threads are not detected"
                );
                return Ok(ReviewThreads::default());
            }
        };
        let connection = &body["data"]["repository"]["pullRequest"]["reviewThreads"];
        let Some(threads) = connection["nodes"].as_array() else {
            tracing::debug!("autofix: GitHub review-thread response carries no thread list");
            return Ok(ReviewThreads::default());
        };
        for thread in threads {
            let Some(comments) = github_thread_comments(client, thread, &mut budget).await? else {
                tracing::debug!(
                    "autofix: GitHub review-thread comments unread to their end; \
                     the thread list is not complete"
                );
                return Ok(ReviewThreads::default());
            };
            // Every comment's thread is recorded, resolved or not: the wake-up
            // needs it for an open thread, and a thread an earlier commit
            // resolved must still be quotable if a rebind or a reopen brings it
            // back. A thread whose node id the response does not name is
            // simply not quotable, which leaves the comment answerable by
            // conversation but not resolvable.
            if let Some(thread_id) = thread["id"].as_str() {
                for comment in &comments {
                    if let Some(id) = comment["id"].as_str() {
                        state.threads.insert(id.to_string(), thread_id.to_string());
                    }
                }
            }
            if thread["isResolved"] == Value::Bool(true) {
                for comment in &comments {
                    if let Some(id) = comment["id"].as_str() {
                        state.resolved.insert(id.to_string());
                    }
                }
                continue;
            }
            // A thread is the agent's own only when every comment in it is: an
            // author the response does not name is not assumed to be the
            // token's user, because that would let an unreadable thread pass as
            // settled. A thread holding a recorded review's comment is not the
            // agent's own either, however it was written: it is the reviewer's
            // finding, still open until the agent resolves it.
            let mine = comments
                .iter()
                .all(|c| c["author"]["login"].as_str() == Some(me))
                && !comments.iter().any(|c| {
                    c["id"]
                        .as_str()
                        .is_some_and(|id| recorded_nodes.contains(id))
                });
            if !mine {
                state.unresolved += 1;
            }
        }
        let Some((has_next, cursor)) = page_info(connection) else {
            tracing::debug!(
                "autofix: GitHub review-thread page carries no pageInfo; \
                 the thread list is not known to be complete"
            );
            return Ok(ReviewThreads::default());
        };
        if !has_next {
            break;
        }
        match cursor {
            Some(cursor) if pages < MAX_PAGES => after = Some(cursor),
            _ => {
                tracing::debug!(
                    pages,
                    "autofix: GitHub review-thread list runs past the page cap; \
                     the thread list is not known to be complete"
                );
                return Ok(ReviewThreads::default());
            }
        }
    }
    Ok(state)
}

/// Every item of a paginated GitLab list, following `x-next-page`, up to
/// [`MAX_PAGES`] pages, with whether the list was read to its end. `path` is
/// the endpoint, with a query string or without one: the separator is chosen by
/// [`crate::project::requests::page_url`], so a caller that forgets a `?` gets
/// the query it meant rather than a path segment (`.../discussions&per_page=100`).
///
/// The flag is `false` when the last page read still named a next one, so a
/// caller deciding from the whole list ("no thread is unresolved") can fail
/// closed, as [`github_list_complete`] lets the GitHub reads do.
async fn gitlab_list(
    client: &codemason_tools_vcs::gitlab::GitLabClient,
    path: &str,
) -> Result<(Vec<Value>, bool), FetchError> {
    let mut all = Vec::new();
    let mut page = 1;
    for _ in 0..MAX_PAGES {
        let url = crate::project::requests::page_url(path, page);
        let (body, next) = client
            .get_paged(&url)
            .await
            .map_err(|e| FetchError::from_api(&e))?;
        all.extend(crate::project::requests::expect_array(&body, None, &url)?);
        match next {
            Some(next) => page = next,
            None => return Ok((all, true)),
        }
    }
    Ok((all, false))
}

/// The token user's name from a `/user` response, or `None` when it cannot
/// be read. A rate limit is still an error.
fn identity(result: anyhow::Result<Value>, field: &str) -> Result<Option<String>, FetchError> {
    match result {
        Ok(user) => Ok(user[field].as_str().map(str::to_string)),
        Err(e) => match FetchError::from_api(&e) {
            // A rate limit and a malformed answer are both poll-wide
            // conditions: the reviews cannot be read at all, so the poll says
            // so rather than reading them as "the token user has no comments".
            // A malformed answer is *not* a rate limit - classifying it as one
            // would back the binding off over a shape change.
            FetchError::RateLimited { .. } | FetchError::Malformed { .. } => {
                Err(FetchError::from_api(&e))
            }
            FetchError::Other(text) => {
                tracing::debug!(
                    error = %codemason_types::sanitize::redact_secrets(&text),
                    "autofix: token user unknown; reviews skipped"
                );
                Ok(None)
            }
        },
    }
}

/// The workflow job id of a GitHub Actions check run. Its `details_url`
/// ends in `/actions/runs/{run}/job/{job}`; the check run id is a separate
/// identifier.
fn actions_job_id(run: &Value) -> Option<u64> {
    if run["app"]["slug"] != "github-actions" {
        return None;
    }
    let url = run["details_url"].as_str()?;
    let (_, rest) = url.rsplit_once("/job/")?;
    rest.split(['/', '?', '#']).next()?.parse().ok()
}

/// How long a check suite may sit unfinished with no check run before it is
/// taken for an app that never runs anything rather than CI about to start.
/// A CI app creates its runs seconds after the suite (a run waiting for a
/// runner is still a run), so ten minutes is far past any real start-up.
const IDLE_SUITE_GRACE: chrono::Duration = chrono::Duration::minutes(10);

/// Whether an unfinished check `suite` belongs to an installed GitHub App that
/// never creates a check run (audit AF-04): such an app leaves a `queued`,
/// run-less suite on every commit, which would otherwise hold "ready" and
/// Auto-merge back forever. A suite with runs, a young suite, or one missing
/// either field still counts as CI in flight, so the rule can only ever let
/// "ready" wait, never fire early.
fn is_idle_app_suite(suite: &Value, now: chrono::DateTime<chrono::Utc>) -> bool {
    let no_runs = suite["latest_check_runs_count"].as_u64() == Some(0);
    let created = suite["created_at"]
        .as_str()
        .and_then(|s| chrono::DateTime::parse_from_rfc3339(s).ok());
    no_runs && created.is_some_and(|at| now.signed_duration_since(at) > IDLE_SUITE_GRACE)
}

/// How long a pull request must have gone without an update before a head
/// commit no CI has reported on is taken for a repository with no CI, rather
/// than a push whose check suites GitHub has not created yet. GitHub creates a
/// push's suites seconds after it (the same time it recomputes `mergeable`), so
/// five minutes is far past that window; the cost is that a repository with no
/// CI at all hears "ready" five minutes after its last push instead of at once.
const NO_CI_GRACE: chrono::Duration = chrono::Duration::minutes(5);

/// What [`github_ci`] read about the head commit's CI.
#[derive(Debug, Default)]
struct GithubCi {
    /// Failed checks, suites and statuses, as wake-up items.
    failed: Vec<TriggerItem>,
    /// Checks, suites and statuses that have no verdict yet.
    in_flight: usize,
    /// Whether any check run or commit status exists for the commit at all:
    /// positive evidence that CI has registered it.
    reported: bool,
    /// Whether all three lists were read to their end.
    complete: bool,
    /// The check runs and commit statuses, counted by outcome.
    tally: CheckTally,
    /// When the earliest failure in `failed` was reported (a check run's
    /// `completed_at`, a suite's or status's `updated_at`); `None` when there
    /// is no failure or none carries a readable time.
    first_failed_at: Option<chrono::DateTime<chrono::Utc>>,
}

/// How long a CI failure waits for the commit's other checks to finish
/// before it wakes the session anyway.
///
/// A failure waits while anything is still running so that the session is
/// woken once, with every failed job, rather than once per job as each one
/// fails - which spent an attempt per job on one commit and paused Auto-fix
/// while the agent was already fixing it. The wait is bounded so a check that
/// never finishes (a runner that went away) cannot hold a real failure back.
const CI_SETTLE_MAX: chrono::Duration = chrono::Duration::minutes(10);

/// Whether CI failures should wait for the checks still running: true while
/// anything is in flight and the earliest failure is younger than
/// [`CI_SETTLE_MAX`]. A failure whose time is unreadable does not wait, so a
/// response without timestamps behaves as before.
fn ci_settling(ci: &GithubCi, now: chrono::DateTime<chrono::Utc>) -> bool {
    ci.in_flight > 0
        && ci
            .first_failed_at
            .is_some_and(|at| now.signed_duration_since(at) < CI_SETTLE_MAX)
}

/// The RFC 3339 time in `value`, if it is one.
fn forge_time(value: &Value) -> Option<chrono::DateTime<chrono::Utc>> {
    value
        .as_str()
        .and_then(|t| chrono::DateTime::parse_from_rfc3339(t).ok())
        .map(|t| t.with_timezone(&chrono::Utc))
}

/// Whether `pull` has gone unchanged for longer than [`NO_CI_GRACE`]. A push
/// updates the pull request's `updated_at`, so this bounds how long ago the head
/// commit arrived. A missing or unreadable time is not quiet.
fn github_pull_quiet(pull: &Value, now: chrono::DateTime<chrono::Utc>) -> bool {
    pull["updated_at"]
        .as_str()
        .and_then(|s| chrono::DateTime::parse_from_rfc3339(s).ok())
        .is_some_and(|at| now.signed_duration_since(at) > NO_CI_GRACE)
}

/// How long a check may stay pending after the last push before the watcher
/// says it looks stuck (a queued run whose runner is offline never finishes,
/// and holds readiness for good).
const CI_STUCK: chrono::Duration = chrono::Duration::hours(1);

/// Whether `pull`'s last update - which a push bounds - is older than
/// [`CI_STUCK`]. A missing or unreadable time is not.
fn github_pull_idle_past_stuck(pull: &Value, now: chrono::DateTime<chrono::Utc>) -> bool {
    forge_time(&pull["updated_at"]).is_some_and(|at| now.signed_duration_since(at) > CI_STUCK)
}

/// Why GitHub will not merge `pull` although this poll found nothing for the
/// agent to fix, from its `draft` flag and `mergeable_state`; `None` for a
/// state that is mergeable, a conflict (woken for separately) or not yet
/// computed.
fn github_blocked_reason(pull: &Value) -> Option<&'static str> {
    if pull["draft"] == Value::Bool(true) {
        return Some("it is a draft");
    }
    match pull["mergeable_state"].as_str() {
        Some("behind") => Some(
            "the branch is behind its base, which must be up to date to merge: \
             merge the base branch in",
        ),
        Some("blocked") => Some(
            "GitHub blocks the merge: a required review, required check or \
             branch rule is not met",
        ),
        Some("unstable") => Some("GitHub reports a check that is not passing"),
        _ => None,
    }
}

/// Why GitLab will not merge `mr` although this poll found nothing for the
/// agent to fix, from its `detailed_merge_status`; `None` for a status that is
/// mergeable, transient (still being checked, CI still running), or covered
/// by another trigger (a conflict, an unresolved discussion).
fn gitlab_blocked_reason(mr: &Value) -> Option<String> {
    if mr["draft"] == Value::Bool(true) || mr["work_in_progress"] == Value::Bool(true) {
        return Some("it is a draft".to_string());
    }
    let status = mr["detailed_merge_status"].as_str()?;
    let reason = match status {
        "mergeable"
        | "checking"
        | "unchecked"
        | "preparing"
        | "approvals_syncing"
        | "ci_still_running"
        | "conflict"
        | "discussions_not_resolved" => {
            return None;
        }
        "ci_must_pass" => "its CI must pass",
        "need_rebase" => "the branch must be rebased onto its target",
        "not_approved" => "it needs approval",
        "requested_changes" => "a reviewer requested changes",
        "draft_status" => "it is a draft",
        "blocked_status" => "it is blocked by another merge request",
        "external_status_checks" => "an external status check has not passed",
        other => return Some(format!("GitLab reports `{other}`")),
    };
    Some(reason.to_string())
}

async fn github_snapshot(
    client: &codemason_tools_vcs::github::client::GitHubClient,
    remote: &ProjectRemote,
    number: u64,
    user: UserSlot<'_>,
    recorded: &RecordedReviews,
) -> Result<Snapshot, FetchError> {
    let repo = &remote.path;
    let pull = client
        .get(&format!("/repos/{repo}/pulls/{number}"))
        .await
        .map_err(|e| FetchError::from_api(&e))?;
    let info = RequestInfo::from_github(&pull)
        .ok_or_else(|| FetchError::Other(format!("unexpected response: {pull}")))?;
    let head_sha = pull["head"]["sha"].as_str().unwrap_or_default().to_string();
    let mut items = Vec::new();
    if info.state != RequestState::Open || head_sha.is_empty() {
        return Ok(snapshot(info, head_sha, items, false));
    }

    // Readiness is "the forge says it can land and this poll found nothing
    // outstanding", so every part of the picture below also feeds it: a
    // check that is still running, a conflict, an open review thread or an
    // unreadable thread list all hold it back.
    let ci = github_ci(client, repo, &head_sha).await?;
    // `push_kind` takes `failed`; its emptiness, the tally and the in-flight
    // count still matter for readiness, so read them first.
    let ci_failed = !ci.failed.is_empty();
    // A check that ended red without being something to wake for (`cancelled`,
    // `action_required`, `stale`) is counted in the tally the card shows but
    // produces no item, so the item list alone called the commit green.
    let ci_red = ci.tally.failed > 0;
    let ci_in_flight = ci.in_flight;
    // "Nothing failed" is only a green verdict once CI has seen this commit.
    // `mergeable_state` is `clean` for a repository without required checks
    // the moment `mergeable` is computed, which can be before the push's check
    // suites exist, so an empty CI picture on a just-pushed commit is CI that
    // has not started rather than CI that passed. It counts as "no CI here"
    // only once the request has been quiet past the grace period, so a
    // repository with no CI is reported late rather than never.
    let ci_reported = ci.reported || github_pull_quiet(&pull, chrono::Utc::now());
    let ci_complete = ci.complete;
    let mut status = ForgeStatus {
        merge_state: pull["mergeable_state"]
            .as_str()
            .map(str::to_ascii_uppercase),
        mergeable: pull["mergeable"].as_bool(),
        // A list cut off at the page cap would undercount, so it is not shown.
        checks: ci_complete.then_some(ci.tally),
        pipeline: None,
        unresolved_threads: None,
        ready: false,
    };
    // Failures wait for the rest of CI (see `CI_SETTLE_MAX`); readiness above
    // still sees them, so a request with a failure is never ready meanwhile.
    if !ci_settling(&ci, chrono::Utc::now()) {
        push_kind(&mut items, TriggerKind::Ci, ci.failed);
    }

    // The forge's own verdict. A request it reports as behind, blocked or
    // unstable is not ready even with nothing in the item lists: GitHub's
    // `mergeable_state` is the authoritative answer and `mergeable` is null
    // while it is still being computed.
    // `has_hooks` is GitHub Enterprise's `clean` for a repository with
    // pre-receive hooks: mergeable, per GitHub's documentation.
    let forge_mergeable = pull["mergeable"] == Value::Bool(true)
        && matches!(
            pull["mergeable_state"].as_str(),
            Some("clean" | "has_hooks")
        )
        && pull["draft"] != Value::Bool(true);
    // The conflict trigger reads the same predicate the sidebar's red badge
    // does, so a request that cannot land is both drawn red and woken for.
    let conflicted = github_conflicts(&pull);
    if conflicted {
        push_kind(
            &mut items,
            TriggerKind::Conflict,
            vec![TriggerItem::new(
                "conflict".to_string(),
                format!(
                    "- `{}` conflicts with `{}`",
                    info.source_branch,
                    pull["base"]["ref"].as_str().unwrap_or("the target branch")
                ),
            )],
        );
    }

    // Review comments by anyone but the token's own user.
    let Some(me) = token_user(user, client.current_user(), "login").await? else {
        let mut snap = snapshot(info, head_sha, items, false);
        snap.status = status;
        return Ok(snap);
    };
    // Everything a reviewer has left open, which the forge itself will not
    // merge past: an inline comment that is not in a resolved thread, a review
    // that asks for changes, a review body nobody has answered. A PR
    // conversation comment is not counted - GitHub does not gate a merge on it
    // and it never resolves, so counting it would mean no request that anyone
    // has ever commented on could be reported ready.
    let (inline, inline_complete) = github_list_complete(
        client,
        &format!("/repos/{repo}/pulls/{number}/comments?sort=created"),
        None,
    )
    .await?;
    // The REST comment list carries no resolved state; the GraphQL review
    // threads do. A comment inside a resolved thread is answered and must
    // not wake the session, so read what has been resolved first.
    //
    // A recorded codemason review's comments are written by the token's user,
    // so the thread walk would take an unresolved thread of theirs for the
    // agent's own; the node ids of the recorded comments are read from the
    // REST list here and passed in so that thread still counts as unresolved
    // (FR-029, FR-032).
    let recorded_nodes = github_recorded_comment_nodes(&inline, recorded);
    let threads = github_review_threads(client, repo, number, &me, &recorded_nodes).await?;
    status.unresolved_threads = threads.known.then_some(threads.unresolved);
    let (mut comments, review_outstanding) = github_inline_items(&inline, &threads, &me, recorded);
    // An open review thread also blocks the merge on its own, whatever the
    // page of inline comments the poll read: GitHub counts the thread, not the
    // comments in it. `threads.unresolved` is read separately below.
    let (reviews, reviews_complete) = github_list_complete(
        client,
        &format!("/repos/{repo}/pulls/{number}/reviews"),
        None,
    )
    .await?;
    let (review_comments, changes_requested) = github_review_items(&reviews, &me, recorded);
    comments.extend(review_comments);
    // PR conversation comments (`/issues/{n}/comments`), which carry no
    // review-thread state and are where a plain "please also do X" lands.
    let conversation = github_list(
        client,
        &format!("/repos/{repo}/issues/{number}/comments"),
        None,
    )
    .await?;
    comments.extend(github_conversation_items(&conversation, &me));
    push_kind(&mut items, TriggerKind::Review, comments);
    // Nothing outstanding, by this poll and by the forge's own verdict. A
    // conversation comment is deliberately absent from `review_outstanding`;
    // see its declaration.
    //
    // The two review lists must also have been read to their end. A truncated
    // list is not the answer "nothing is outstanding" but the absence of one:
    // the review that still asks for changes, or the inline comment nobody has
    // answered, can be on the page the walk never reached. Both are therefore
    // part of the readiness gate rather than only of the wake-up decision.
    let reviews_read = reviews_complete && inline_complete;
    if !reviews_read {
        tracing::debug!(
            "autofix: the review list runs past the page cap; readiness is not \
             reported for this poll"
        );
    }
    let ready = forge_mergeable
        && !conflicted
        && !ci_failed
        && !ci_red
        && ci_in_flight == 0
        && ci_complete
        && ci_reported
        && threads.known
        && threads.unresolved == 0
        && review_outstanding == 0
        && changes_requested == 0
        && reviews_read;
    let mut snap = snapshot(info, head_sha, items, ready);
    snap.status = status;
    snap.same_repo = github_same_repo(&pull, &remote.path);
    // A request that is otherwise landable but can never be reported ready
    // says why, rather than sitting silent for ever: an unreadable
    // review-thread walk, a review list longer than one poll reads, or a thread
    // nobody has resolved.
    //
    // CI that has not registered yet is left out: it is incidental, like a
    // check still running, and clears on its own within the grace period.
    if !ready
        && forge_mergeable
        && !conflicted
        && !ci_failed
        && ci_in_flight == 0
        && ci_reported
        && review_outstanding == 0
        && changes_requested == 0
    {
        snap.not_ready_reason = Some(if !ci_complete {
            "the CI check list is longer than one poll reads".to_string()
        } else if ci_red {
            format!("{} check(s) ended without passing", ci.tally.failed)
        } else if !threads.known {
            "the review-thread state could not be read in full".to_string()
        } else if !reviews_complete {
            "the review list is longer than one poll reads".to_string()
        } else if !inline_complete {
            "the inline comment list is longer than one poll reads".to_string()
        } else {
            "an open review thread is unresolved".to_string()
        });
    }
    // The forge's own refusal, when there is nothing else outstanding for the
    // agent: behind a base that must be up to date, blocked by a rule, a
    // draft. Without this the request sat unmerged with no word of why.
    let nothing_to_fix =
        !conflicted && !ci_failed && review_outstanding == 0 && changes_requested == 0;
    if !ready && snap.not_ready_reason.is_none() && nothing_to_fix {
        if !forge_mergeable && ci_in_flight == 0 {
            snap.not_ready_reason = github_blocked_reason(&pull).map(str::to_string);
        } else if ci_in_flight > 0 && github_pull_idle_past_stuck(&pull, chrono::Utc::now()) {
            snap.not_ready_reason = Some(format!(
                "{ci_in_flight} check(s) still pending over an hour after the last push \
                 (is a CI runner offline?)"
            ));
        }
    }
    Ok(snap)
}

/// The failed CI items for `head_sha` (check runs, check suites that failed
/// to start, and commit statuses), with how many checks are still running,
/// whether CI has reported on the commit at all, and whether every list was
/// read to its end.
///
/// The three lists are read in this order: check runs, check suites, then
/// statuses. A list cut off at the page cap is reported rather than read as
/// whole: the failed or running check can be on the page nobody read.
///
/// # Errors
///
/// Fails when any of the three lists cannot be read.
async fn github_ci(
    client: &codemason_tools_vcs::github::client::GitHubClient,
    repo: &str,
    head_sha: &str,
) -> Result<GithubCi, FetchError> {
    // CI: failed check runs and failed commit statuses for the head commit.
    let mut failed = Vec::new();
    let mut in_flight = 0usize;
    let mut tally = CheckTally::default();
    let mut first_failed_at: Option<chrono::DateTime<chrono::Utc>> = None;
    let mut note_failure = |at: Option<chrono::DateTime<chrono::Utc>>| {
        if let Some(at) = at {
            first_failed_at = Some(first_failed_at.map_or(at, |first| first.min(at)));
        }
    };
    let (runs, runs_complete) = github_list_complete(
        client,
        &format!("/repos/{repo}/commits/{head_sha}/check-runs?filter=latest"),
        Some("check_runs"),
    )
    .await?;
    for run in &runs {
        let conclusion = run["conclusion"].as_str().unwrap_or_default();
        if run["status"] != "completed" {
            // Queued or running: the verdict is not in yet.
            in_flight += 1;
            tally.running += 1;
            continue;
        }
        // The tally is what the card shows, so it counts every way a check
        // can end red; only a failure or a timeout is something to wake for.
        if matches!(conclusion, "success" | "neutral" | "skipped") {
            tally.passed += 1;
        } else {
            tally.failed += 1;
        }
        if !matches!(conclusion, "failure" | "timed_out") {
            continue;
        }
        let Some(id) = run["id"].as_u64() else {
            continue;
        };
        let name = run["name"].as_str().unwrap_or("check");
        note_failure(forge_time(&run["completed_at"]));
        failed.push(TriggerItem {
            id: format!("check:{id}"),
            text: format!("- job `{name}`"),
            log: actions_job_id(run).map(JobLog::GitHubJob),
        });
    }
    // A workflow that never starts a job produces no check run at all: GitHub
    // records the failure on the **check suite** instead, as the conclusion
    // `startup_failure` (a bad workflow file, a missing secret). It belongs in
    // the suite list, which is why the check-run list above can never carry
    // it. `action_required` is left out because it waits on a human approving
    // the run, which no code change clears. A failed suite has no job, so
    // there is no log to fetch.
    let (suites, suites_complete) = github_list_complete(
        client,
        &format!("/repos/{repo}/commits/{head_sha}/check-suites"),
        Some("check_suites"),
    )
    .await?;
    for suite in &suites {
        if suite["status"] != "completed" {
            if !is_idle_app_suite(suite, chrono::Utc::now()) {
                in_flight += 1;
            }
            continue;
        }
        if suite["conclusion"] != "startup_failure" {
            continue;
        }
        // A workflow that never started has no check run to count, so the
        // card's tally counts its suite; any other suite is already counted
        // through its runs.
        tally.failed += 1;
        let Some(id) = suite["id"].as_u64() else {
            continue;
        };
        // The suite carries no workflow name, only the app that owns it, so
        // that is what the prompt can honestly name.
        let app = suite["app"]["name"]
            .as_str()
            .or_else(|| suite["app"]["slug"].as_str())
            .unwrap_or("CI");
        note_failure(forge_time(&suite["updated_at"]));
        failed.push(TriggerItem::new(
            format!("suite:{id}"),
            format!("- {app} has a workflow that failed to start (no job ran)"),
        ));
    }
    let (statuses, statuses_complete) = github_list_complete(
        client,
        &format!("/repos/{repo}/commits/{head_sha}/statuses"),
        None,
    )
    .await?;
    // The list is newest first and keeps every state change; only the
    // latest state of each context counts.
    let mut seen = std::collections::HashSet::new();
    for entry in &statuses {
        let context = entry["context"].as_str().unwrap_or("status");
        if !seen.insert(context.to_string()) {
            continue;
        }
        let state = entry["state"].as_str().unwrap_or_default();
        if state == "pending" {
            in_flight += 1;
            tally.running += 1;
            continue;
        }
        if state == "success" {
            tally.passed += 1;
        } else {
            tally.failed += 1;
        }
        let (Some(id), Some("failure" | "error")) = (entry["id"].as_u64(), Some(state)) else {
            continue;
        };
        let detail = entry["description"].as_str().unwrap_or_default();
        note_failure(forge_time(&entry["updated_at"]));
        failed.push(TriggerItem::new(
            format!("status:{id}"),
            format!("- status `{context}`: {detail}"),
        ));
    }
    // A suite alone is not evidence: an installed app that never runs anything
    // leaves one on every commit (see `is_idle_app_suite`).
    let reported = !runs.is_empty() || !statuses.is_empty();
    Ok(GithubCi {
        failed,
        in_flight,
        reported,
        complete: runs_complete && suites_complete && statuses_complete,
        tally,
        first_failed_at,
    })
}

/// The node ids of the inline comments that belong to a recorded codemason
/// review (spec `prreview` FR-029).
///
/// `github_review_threads` reads the GraphQL thread list, which names
/// comments by node id only; this lets an unresolved thread holding one of a
/// recorded review's comments count as unresolved even though its author is the
/// token's user.
fn github_recorded_comment_nodes(inline: &[Value], recorded: &RecordedReviews) -> HashSet<String> {
    inline
        .iter()
        .filter(|c| recorded.owns_comment(c))
        .filter_map(|c| c["node_id"].as_str().map(str::to_string))
        .collect()
}

/// The inline review comments by anyone but `me` - and the comments of a
/// recorded codemason review, which are written by `me` but are the reviewer's
/// work (FR-029) - that are not in a resolved thread, with how many there are.
fn github_inline_items(
    inline: &[Value],
    threads: &ReviewThreads,
    me: &str,
    recorded: &RecordedReviews,
) -> (Vec<TriggerItem>, usize) {
    let mut comments = Vec::new();
    let mut review_outstanding = 0usize;
    for c in inline {
        let node_id = github_comment_node_id(c);
        if threads.resolved.contains(&node_id) {
            continue;
        }
        let author = c["user"]["login"].as_str().unwrap_or_default();
        let from_review = recorded.owns_comment(c);
        let Some(id) = c["id"].as_u64().filter(|_| author != me || from_review) else {
            continue;
        };
        review_outstanding += 1;
        let location = c["path"].as_str().map(|path| match c["line"].as_u64() {
            Some(line) => format!("{path}:{line}"),
            None => path.to_string(),
        });
        // The thread this comment sits in, so the wake-up can ask for the reply
        // and the resolution on the conversation the reviewer is reading.
        let thread = threads.threads.get(&node_id).map(|id| ThreadRef {
            param: THREAD_ID_PARAM,
            id: id.as_str(),
        });
        // A recorded review's comment is the reviewer's finding, not a note the
        // session wrote itself, so it is quoted as codemason review.
        let author = if from_review { REVIEW_AUTHOR } else { author };
        comments.push(TriggerItem::new(
            format!("comment:{id}"),
            comment_text(
                author,
                location,
                thread,
                c["body"].as_str().unwrap_or_default(),
            ),
        ));
    }
    (comments, review_outstanding)
}

/// The review bodies by anyone but `me` that ask for something, with how
/// many reviewers still request changes. `reviews` is oldest first.
///
/// A review codemason recorded as posted is written by `me`, like the agent's
/// own replies, but it is the reviewer's work (FR-029): its body is a review
/// item only when `body_findings` is above zero - it lists findings that have
/// no inline comment. A recorded review with no such findings wakes nobody, and
/// a body has no thread, so it never holds readiness back.
fn github_review_items(
    reviews: &[Value],
    me: &str,
    recorded: &RecordedReviews,
) -> (Vec<TriggerItem>, usize) {
    let mut comments = Vec::new();
    // A "request changes" stands until that reviewer approves or the review is
    // dismissed; a later plain `COMMENTED` review does not clear it, which is
    // why this is a per-reviewer flag rather than the last state seen. The
    // list is oldest first.
    let mut blocking: HashMap<&str, bool> = HashMap::new();
    for r in reviews {
        let author = r["user"]["login"].as_str().unwrap_or_default();
        // Every state GitHub documents is named: a state added later falls in
        // the `_` arm, where it neither blocks nor clears a block, rather than
        // being silently read as an approval.
        match r["state"].as_str().unwrap_or_default() {
            "CHANGES_REQUESTED" => {
                blocking.insert(author, true);
            }
            "APPROVED" | "DISMISSED" => {
                blocking.insert(author, false);
            }
            "COMMENTED" | "PENDING" => {}
            _ => {}
        }
        let body = r["body"].as_str().unwrap_or_default().trim();
        // A review that requests changes is a request even with an empty
        // body (GitHub lets a reviewer pick "Request changes" and leave the
        // box blank), so it names its state instead of quoting nothing.
        let changes_requested = r["state"] == "CHANGES_REQUESTED";
        // An approval's body ("LGTM") is a verdict, not a request. Waking the
        // session for it would spend an attempt on nothing and, because a
        // commit the session was woken about is never reported ready, would
        // hide the ready notice for exactly the commit that was approved.
        let approved = r["state"] == "APPROVED";
        // A dismissed review is a verdict withdrawn, not a request: its body
        // must not wake the session either, or the ready notice for a commit
        // whose change request was dismissed is hidden as well.
        let dismissed = r["state"] == "DISMISSED";
        let Some(id) = r["id"].as_u64() else {
            continue;
        };
        let recorded_body = recorded.body_has_findings(id);
        if (author == me && !recorded_body)
            || approved
            || dismissed
            || (body.is_empty() && !changes_requested)
        {
            continue;
        }
        // A recorded review's body is the reviewer's finding, not a note the
        // session wrote itself, so it is quoted as codemason review.
        let author = if recorded_body { REVIEW_AUTHOR } else { author };
        let text = if body.is_empty() {
            format!("- {author} requested changes")
        } else if changes_requested {
            format!(
                "{}\n  (changes requested)",
                comment_text(author, None, None, body)
            )
        } else {
            // A review body is not a thread: the answer to one is a pull
            // request conversation comment, and there is nothing to resolve.
            comment_text(author, None, None, body)
        };
        comments.push(TriggerItem::new(format!("review:{id}"), text));
    }
    let changes_requested = blocking.values().filter(|blocking| **blocking).count();
    (comments, changes_requested)
}

/// The non-empty PR conversation comments by anyone but `me`.
fn github_conversation_items(conversation: &[Value], me: &str) -> Vec<TriggerItem> {
    let mut comments = Vec::new();
    for c in conversation {
        let author = c["user"]["login"].as_str().unwrap_or_default();
        let body = c["body"].as_str().unwrap_or_default().trim();
        let Some(id) = c["id"]
            .as_u64()
            .filter(|_| author != me && !body.is_empty())
        else {
            continue;
        };
        comments.push(TriggerItem::new(
            format!("discussion:{id}"),
            // A pull request conversation comment is not a resolvable thread,
            // so it is quoted without one and answered on the conversation.
            comment_text(author, None, None, body),
        ));
    }
    comments
}

async fn gitlab_snapshot(
    client: &codemason_tools_vcs::gitlab::GitLabClient,
    remote: &ProjectRemote,
    number: u64,
    user: UserSlot<'_>,
) -> Result<Snapshot, FetchError> {
    let project = codemason_tools_vcs::percent::encode_project_path(&remote.path);
    let mr = client
        .get(&format!("/projects/{project}/merge_requests/{number}"))
        .await
        .map_err(|e| FetchError::from_api(&e))?;
    let info = RequestInfo::from_gitlab(&mr)
        .ok_or_else(|| FetchError::Other(format!("unexpected response: {mr}")))?;
    let head_sha = mr["sha"].as_str().unwrap_or_default().to_string();
    let mut items = Vec::new();
    if info.state != RequestState::Open || head_sha.is_empty() {
        return Ok(snapshot(info, head_sha, items, false));
    }

    // CI: the failed jobs of the head pipeline, when it is for the head
    // commit and has failed.
    let pipeline = &mr["head_pipeline"];
    let pipeline_status = pipeline["status"].as_str().unwrap_or_default();
    // Wake-ups are attributed generously and readiness strictly, so the two
    // questions get two predicates. A pipeline whose commit cannot be read is
    // still worth looking at (the agent takes a look and the attempt cap bounds
    // it), but it is not evidence about this commit.
    let pipeline_may_be_head = pipeline["sha"].as_str().is_none_or(|s| s == head_sha);
    let pipeline_for_head = pipeline["sha"].as_str() == Some(head_sha.as_str());
    let mut failed = Vec::new();
    if pipeline["status"] == "failed" && pipeline_may_be_head {
        if let Some(pipeline_id) = pipeline["id"].as_u64() {
            let jobs = gitlab_list(
                client,
                &format!("/projects/{project}/pipelines/{pipeline_id}/jobs?scope[]=failed"),
            )
            .await?
            // Only wake-ups read the failed jobs, and the pipeline's own
            // `failed` status already keeps readiness false, so a truncated
            // list costs nothing but the jobs past the cap.
            .0;
            for job in &jobs {
                let Some(id) = job["id"].as_u64() else {
                    continue;
                };
                if job["allow_failure"] == Value::Bool(true) {
                    continue;
                }
                let name = job["name"].as_str().unwrap_or("job");
                failed.push(TriggerItem {
                    id: format!("job:{id}"),
                    text: format!("- job `{name}`"),
                    log: Some(JobLog::GitLabJob(id)),
                });
            }
        }
    }
    push_kind(&mut items, TriggerKind::Ci, failed);
    // Readiness needs positive evidence about this exact commit, not the absence
    // of a failure: a pipeline that is missing (not created yet for a
    // just-pushed commit), belongs to an older commit, is `manual` or `skipped`,
    // or failed without returning an actionable job all leave the "checks are
    // green" claim unsupported. `mergeable` alone does not carry it either -
    // GitLab reports it for an MR whose pipeline is optional, so a red pipeline
    // can sit behind a mergeable status.
    let ci_succeeded = pipeline_for_head && pipeline_status == "success";
    let mut status = ForgeStatus {
        merge_state: mr["detailed_merge_status"]
            .as_str()
            .or_else(|| mr["merge_status"].as_str())
            .map(str::to_ascii_uppercase),
        mergeable: None,
        checks: None,
        // A pipeline for an older commit says nothing about this one.
        pipeline: (pipeline_for_head && !pipeline_status.is_empty())
            .then(|| pipeline_status.to_string()),
        unresolved_threads: None,
        ready: false,
    };

    // GitLab's own verdict, from the detailed merge status when the
    // installation reports one and from the older `merge_status` otherwise.
    // A draft MR is not a mergeable request whatever the status says.
    let forge_mergeable = if mr["detailed_merge_status"].is_string() {
        mr["detailed_merge_status"] == "mergeable"
    } else {
        mr["merge_status"] == "can_be_merged" && mr["has_conflicts"] != Value::Bool(true)
    } && mr["draft"] != Value::Bool(true)
        && mr["work_in_progress"] != Value::Bool(true);
    // As on GitHub, the conflict trigger and the red badge read one predicate:
    // a merge request whose older response says `cannot_be_merged` is woken
    // for, not only drawn red.
    let conflicted = gitlab_conflicts(&mr);
    status.mergeable = gitlab_mergeable_verdict(&mr, forge_mergeable, conflicted);
    if conflicted {
        push_kind(
            &mut items,
            TriggerKind::Conflict,
            vec![TriggerItem::new(
                "conflict".to_string(),
                format!(
                    "- `{}` conflicts with `{}`",
                    info.source_branch,
                    mr["target_branch"].as_str().unwrap_or("the target branch")
                ),
            )],
        );
    }

    // Notes that are open and written by someone else. A resolvable note
    // stops counting once it is resolved; a note that is not resolvable (a
    // plain MR comment) has no resolved state and always counts, which is
    // where "please also handle X" lands.
    let Some(me) = token_user(user, client.get("/user"), "username").await? else {
        let mut snap = snapshot(info, head_sha, items, false);
        snap.status = status;
        return Ok(snap);
    };
    let (discussions, discussions_complete) = gitlab_list(
        client,
        &format!("/projects/{project}/merge_requests/{number}/discussions"),
    )
    .await?;
    let mut comments = Vec::new();
    // An open resolvable thread blocks the merge: GitLab counts it as
    // "discussions not resolved". A note that is not resolvable has no such
    // state, so it never holds readiness back.
    let mut unresolved_resolvable = 0usize;
    // Threads, not notes, are what the card counts: one open discussion with
    // three replies is one thing for the reader to resolve.
    let mut unresolved_threads = 0usize;
    for discussion in &discussions {
        let notes = discussion["notes"]
            .as_array()
            .map_or(&[][..], Vec::as_slice);
        // Counted as GitHub counts it: an open thread someone else wrote in.
        // A thread of only the token user's own notes is theirs to resolve.
        let open = notes.iter().any(|note| {
            note["resolvable"] == Value::Bool(true) && note["resolved"] != Value::Bool(true)
        });
        let others = notes.iter().any(|note| {
            note["system"] != Value::Bool(true)
                && note["author"]["username"].as_str() != Some(me.as_str())
        });
        if open && others {
            unresolved_threads += 1;
        }
        for note in discussion["notes"]
            .as_array()
            .map_or(&[][..], Vec::as_slice)
        {
            let author = note["author"]["username"].as_str().unwrap_or_default();
            let resolvable = note["resolvable"] == Value::Bool(true);
            let resolved = resolvable && note["resolved"] == Value::Bool(true);
            let open = !resolved && note["system"] != Value::Bool(true);
            if resolvable && !resolved {
                unresolved_resolvable += 1;
            }
            let body = note["body"].as_str().unwrap_or_default().trim();
            let Some(id) = note["id"]
                .as_u64()
                .filter(|_| open && author != me && !body.is_empty())
            else {
                continue;
            };
            let position = &note["position"];
            let location =
                position["new_path"]
                    .as_str()
                    .map(|path| match position["new_line"].as_u64() {
                        Some(line) => format!("{path}:{line}"),
                        None => path.to_string(),
                    });
            // GitLab keeps every merge request comment in a discussion, so the
            // conversation to reply on and resolve is always nameable.
            let discussion = discussion["id"].as_str().map(|id| ThreadRef {
                param: DISCUSSION_ID_PARAM,
                id,
            });
            comments.push(TriggerItem::new(
                format!("note:{id}"),
                comment_text(author, location, discussion, body),
            ));
        }
    }
    push_kind(&mut items, TriggerKind::Review, comments);
    // A discussion list cut off at the page cap is not "nothing is unresolved":
    // the open thread can sit on the page the walk never reached.
    let ready = forge_mergeable
        && !conflicted
        && ci_succeeded
        && unresolved_resolvable == 0
        && discussions_complete;
    status.unresolved_threads = discussions_complete.then_some(unresolved_threads);
    let mut snap = snapshot(info, head_sha, items, ready);
    snap.status = status;
    snap.same_repo = mr["source_project_id"].as_u64().is_some()
        && mr["source_project_id"] == mr["target_project_id"];
    // A merge request that is otherwise landable but whose commit has no
    // pipeline keeps `ready` false for ever, and GitLab offers no way to tell
    // "no pipeline yet" from "no pipeline ever" - a project can configure CI as
    // optional, in which case no pipeline is created for some branches and this
    // merge request can never be announced ready. That is worth saying once,
    // rather than leaving the user with a request that is silently never
    // reported.
    if !ready && forge_mergeable && !conflicted && unresolved_resolvable == 0 {
        snap.not_ready_reason = Some(if !discussions_complete {
            "the discussion list is longer than one poll reads".to_string()
        } else if pipeline_for_head {
            format!("the head pipeline is {pipeline_status}, not success")
        } else if pipeline["id"].is_null() || pipeline_status.is_empty() {
            "no pipeline exists for the head commit (is CI optional for this project?)".to_string()
        } else {
            "the head pipeline is for a different commit".to_string()
        });
    }
    // GitLab's own refusal, with nothing for the agent to fix.
    if !ready
        && snap.not_ready_reason.is_none()
        && !forge_mergeable
        && !conflicted
        && unresolved_resolvable == 0
    {
        snap.not_ready_reason = gitlab_blocked_reason(&mr);
    }
    Ok(snap)
}

/// The merge verdict the card shows for a GitLab merge request.
///
/// `forge_mergeable` is the readiness gate's answer, where "not known yet" and
/// "no" are both `false`; the card must tell them apart. A known blocker (a
/// conflict, a draft) is a `Some(false)`; a status GitLab is still computing,
/// or none at all, is `None` rather than "not mergeable".
fn gitlab_mergeable_verdict(mr: &Value, forge_mergeable: bool, conflicted: bool) -> Option<bool> {
    let draft = mr["draft"] == Value::Bool(true) || mr["work_in_progress"] == Value::Bool(true);
    if conflicted || draft {
        return Some(false);
    }
    let status = mr["detailed_merge_status"]
        .as_str()
        .or_else(|| mr["merge_status"].as_str());
    match status {
        None | Some("checking" | "unchecked" | "preparing" | "cannot_be_merged_recheck") => None,
        Some(_) => Some(forge_mergeable),
    }
}

fn snapshot(
    info: RequestInfo,
    head_sha: String,
    items: Vec<(TriggerKind, Vec<TriggerItem>)>,
    ready: bool,
) -> Snapshot {
    Snapshot {
        state: info.state,
        title: info.title,
        head_sha,
        source_branch: info.source_branch,
        items,
        ready,
        same_repo: false,
        not_ready_reason: None,
        status: ForgeStatus::default(),
    }
}

/// Merges request `number` at exactly `snap.head_sha` (Auto-merge) and
/// deletes its source branch. On GitHub the method is the first one the
/// repository allows (merge, then squash, then rebase); GitLab merges with
/// the project's own setting.
///
/// The head commit is passed to the forge, which refuses the merge if the
/// branch moved since the poll judged it ready, so a commit nobody checked is
/// never merged.
///
/// - GitHub: the first method the repository allows, in the order merge
///   commit, squash, rebase (the API's own default is a merge commit, which a
///   repository can disallow); the branch is deleted only when it lives in
///   the same repository, never a fork's.
/// - GitLab: the project's own merge settings; `should_remove_source_branch`
///   is asked for only when the branch lives in the same project, never a
///   fork's.
///
/// `still_armed` is asked immediately before the merge call - after the
/// awaited settings read on GitHub - so Auto-merge or Auto-fix turned off, a
/// pause or a rebind while the poll ran cancels the merge instead of racing it.
///
/// # Returns
///
/// [`MergeOutcome::Merged`] with `None` when merged and cleaned up, or with a
/// note when merged but the branch could not be deleted;
/// [`MergeOutcome::Cancelled`] when `still_armed` said no.
///
/// # Errors
///
/// Returns the forge's failure as a [`FetchError`], like every other call on
/// this path, so a rate-limited merge feeds the same per-binding backoff a
/// failed poll does. Its text is **not** redacted here: the caller redacts it
/// before it reaches a log, a notice or a prompt.
pub async fn merge_request(
    source: &RequestSource,
    remote: &ProjectRemote,
    number: u64,
    snap: &Snapshot,
    still_armed: &(dyn Fn() -> bool + Send + Sync),
) -> Result<MergeOutcome, FetchError> {
    let redact = |e: &anyhow::Error| {
        let text = codemason_types::sanitize::redact_secrets(&format!("{e:#}"));
        text.chars().take(300).collect::<String>()
    };
    match source {
        RequestSource::GitHub(client) => {
            let repo = &remote.path;
            let mut body = serde_json::json!({ "sha": snap.head_sha });
            // A repository set to "Automatically delete head branches" deletes
            // the branch itself once merged; deleting it here as well raced
            // that and reported a false "branch not deleted" (audit AF-05).
            let mut forge_deletes_branch = false;
            match client.get(&format!("/repos/{repo}")).await {
                Ok(settings) => {
                    forge_deletes_branch = settings["delete_branch_on_merge"] == Value::Bool(true);
                    let method = [
                        ("merge", "allow_merge_commit"),
                        ("squash", "allow_squash_merge"),
                        ("rebase", "allow_rebase_merge"),
                    ]
                    .into_iter()
                    .find(|(_, allowed)| settings[*allowed] == Value::Bool(true))
                    .map(|(method, _)| method);
                    if let Some(method) = method {
                        body["merge_method"] = Value::from(method);
                    }
                }
                // The API's default then applies; the merge says if it is not
                // allowed. The error can embed the forge's response body, so the
                // log gets the redacted text.
                Err(e) => tracing::debug!(
                    error = %codemason_types::sanitize::redact_secrets(&format!("{e:#}")),
                    "autofix: merge settings unreadable"
                ),
            }
            if !still_armed() {
                return Ok(MergeOutcome::Cancelled);
            }
            let answer = match client
                .put(&format!("/repos/{repo}/pulls/{number}/merge"), &body)
                .await
            {
                Ok(answer) => answer,
                // A branch that must merge through a merge queue refuses a
                // direct merge (405, "Changes must be made through the merge
                // queue"); the queue is the way in.
                Err(e)
                    if format!("{e:#}")
                        .to_ascii_lowercase()
                        .contains("merge queue") =>
                {
                    return github_enqueue(client, repo, number, &snap.head_sha, still_armed).await;
                }
                Err(e) => return Err(FetchError::from_api(&e)),
            };
            // A 200 is not a merge. GitHub answers `{"merged": false,
            // "message": "Merge conflict"}` with that status, so the body is
            // the verdict and a non-true `merged` must never reach the branch
            // delete below.
            if answer["merged"] != Value::Bool(true) {
                return Ok(MergeOutcome::Failed(match answer["message"].as_str() {
                    Some(message) => redact(&anyhow::anyhow!("{message}")),
                    None => "the forge did not report the pull request as merged".to_string(),
                }));
            }
            if !snap.same_repo || forge_deletes_branch {
                return Ok(MergeOutcome::Merged(None));
            }
            let branch = codemason_tools_vcs::percent::encode_component(&snap.source_branch)
                // `/` separates the ref's own path segments.
                .replace("%2F", "/");
            match client
                .delete(&format!("/repos/{repo}/git/refs/heads/{branch}"))
                .await
            {
                Ok(()) => Ok(MergeOutcome::Merged(None)),
                Err(e) => Ok(MergeOutcome::Merged(Some(format!(
                    "branch `{}` not deleted: {}",
                    snap.source_branch,
                    redact(&e)
                )))),
            }
        }
        RequestSource::GitLab(client) => {
            let project = codemason_tools_vcs::percent::encode_project_path(&remote.path);
            if !still_armed() {
                return Ok(MergeOutcome::Cancelled);
            }
            let answer = client
                .put(
                    &format!("/projects/{project}/merge_requests/{number}/merge"),
                    &serde_json::json!({
                        "sha": snap.head_sha,
                        "should_remove_source_branch": snap.same_repo,
                    }),
                )
                .await
                .map_err(|e| FetchError::from_api(&e))?;
            // As on GitHub: a 200 carrying the merge request still `opened`
            // is not a merge, and GitLab does that when the source branch
            // cannot be removed or a check raced the call.
            match answer["state"].as_str() {
                Some("merged") => Ok(MergeOutcome::Merged(None)),
                Some(state) => Ok(MergeOutcome::Failed(format!(
                    "the merge request is {state}, not merged"
                ))),
                None => Ok(MergeOutcome::Failed(
                    "the forge did not report the merge request as merged".to_string(),
                )),
            }
        }
    }
}

/// Adds pull request `number` of `repo` to its base branch's merge queue,
/// pinned to `head_sha` so a commit nobody checked is never queued.
///
/// GraphQL is the only API for it, and it takes the pull request's node id,
/// so that is read first. Branch clean-up is left to the queue's merge.
///
/// `still_armed` is asked again after that lookup, right before the mutation:
/// the refused merge and the lookup are two round trips in which Auto-merge
/// can be switched off, Auto-fix paused or the session rebound, and a queued
/// request merges later with nobody asking again.
///
/// # Errors
///
/// Returns the forge's failure as a [`FetchError`].
async fn github_enqueue(
    client: &codemason_tools_vcs::github::client::GitHubClient,
    repo: &str,
    number: u64,
    head_sha: &str,
    still_armed: &(dyn Fn() -> bool + Send + Sync),
) -> Result<MergeOutcome, FetchError> {
    let (owner, name) = repo.split_once('/').unwrap_or((repo, ""));
    let found = client
        .graphql(
            "query AutofixPullId($owner: String!, $name: String!, $number: Int!) { \
             repository(owner: $owner, name: $name) { pullRequest(number: $number) { id } } }",
            &serde_json::json!({ "owner": owner, "name": name, "number": number }),
        )
        .await
        .map_err(|e| FetchError::from_api(&e))?;
    let Some(id) = found["data"]["repository"]["pullRequest"]["id"].as_str() else {
        return Err(FetchError::Malformed {
            path: "graphql pullRequest.id".to_string(),
        });
    };
    if !still_armed() {
        return Ok(MergeOutcome::Cancelled);
    }
    let queued = client
        .graphql(
            "mutation AutofixEnqueue($id: ID!, $sha: GitObjectID!) { \
             enqueuePullRequest(input: { pullRequestId: $id, expectedHeadOid: $sha }) { \
             mergeQueueEntry { position } } }",
            &serde_json::json!({ "id": id, "sha": head_sha }),
        )
        .await
        .map_err(|e| FetchError::from_api(&e))?;
    Ok(MergeOutcome::Queued(
        queued["data"]["enqueuePullRequest"]["mergeQueueEntry"]["position"].as_u64(),
    ))
}

/// What [`merge_request`] did.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum MergeOutcome {
    /// Merged; the note says what clean-up failed, if any.
    Merged(Option<String>),
    /// Not merged yet: the branch requires a merge queue and the request was
    /// added to it, at the given position when the forge said. The queue
    /// merges it once its own checks pass.
    Queued(Option<u64>),
    /// Not merged: the binding stopped asking for it before the merge call.
    Cancelled,
    /// Not merged, and the forge said why: the request was refused, or it
    /// answered successfully without merging. The claim is withdrawn so a
    /// later poll can try again once the cause is fixed.
    Failed(String),
}

/// How long a refused merge of one commit waits before it is asked again.
///
/// A refusal (a branch rule, a disallowed method, a check GitHub still wants)
/// is usually the forge's standing answer for that commit, so asking every
/// poll only spent calls; a new commit is tried at once. The wait is finite
/// because a refusal can also clear on its own - an approval arrives, a
/// setting is changed - without a new commit.
const MERGE_REFUSAL_COOLDOWN: Duration = Duration::from_mins(30);

/// Whether a failed merge call's error `text` is the forge refusing the merge
/// (405 not allowed, 406 not mergeable, 409 head moved, 422 unprocessable)
/// rather than failing to answer.
fn is_merge_refusal(text: &str) -> bool {
    [" 405 ", " 406 ", " 409 ", " 422 "]
        .iter()
        .any(|status| text.contains(status))
}

/// The item id of the auto-merge claim, recorded under [`READY_KIND`] beside
/// the ready notice's own `ready` item: one merge attempt per head commit,
/// claimed independently of whether the notice was already published.
///
/// The claim is taken with [`Storage::claim_autofix_merge`], which stamps a
/// token on the row so a cancelled attempt withdraws *its own* claim rather than
/// whatever claim is standing at that commit when the cancel is handled.
const MERGE_ITEM: &str = "merge";

/// The item id under [`READY_KIND`] of the `automerge_failed` notice: one per
/// head commit, so a request whose merge keeps failing is reported once while
/// the attempt itself is retried on the next poll.
const FAILED_ITEM: &str = "merge-failed";

/// Clears the "a tick is running" flag when it goes out of scope, including
/// while a panic unwinds.
struct Scanning<'a>(&'a AtomicBool);

impl Drop for Scanning<'_> {
    fn drop(&mut self) {
        self.0.store(false, Ordering::SeqCst);
    }
}

/// Keeps this poll's merge claim young for as long as the merge runs.
///
/// [`Storage::reclaim_stale_autofix_claim`] withdraws a claim its owner left
/// standing, and it can only tell a crash survivor from an in-flight merge by
/// the claim's age. A merge has no short ceiling - the forge is asked over
/// several calls, each with its own timeout - so an age-only window sized to
/// the poll interval would let a second process withdraw a claim whose merge is
/// still running and then merge the same commit itself, which is the very
/// interleaving the claim exists to prevent. Renewing the claim on a fraction of
/// that window keeps a live claim always younger than it; a process that died
/// stops renewing, so its claim still ages out and the commit is mergeable
/// again. This is a lease with a heartbeat, not a longer timeout: the recovery
/// latency of a crash is unchanged.
#[doc(hidden)]
pub struct ClaimLease(tokio::task::JoinHandle<()>);

impl ClaimLease {
    /// Renews `claim` every `lease / 3` until dropped, or until the claim is no
    /// longer ours (a rebind cleared it, the sweep withdrew it).
    #[doc(hidden)]
    pub fn hold(
        storage: Arc<Storage>,
        claim: codemason_storage::AutofixClaim,
        lease: Duration,
    ) -> Self {
        let every = (lease / 3).max(Duration::from_millis(1));
        Self(tokio::spawn(async move {
            let mut ticker = tokio::time::interval(every);
            // The first tick is immediate; the claim was just written, so skip
            // it and let a full interval pass first.
            ticker.tick().await;
            loop {
                ticker.tick().await;
                match storage.renew_autofix_claim(&claim) {
                    Ok(true) => {}
                    // The row is gone: there is nothing left to keep alive, and
                    // the merge's own withdrawal is matched on the token, so it
                    // finds nothing either.
                    Ok(false) => break,
                    Err(e) => {
                        tracing::warn!(error = %e, "autofix: could not renew the merge claim");
                    }
                }
            }
        }))
    }
}

impl Drop for ClaimLease {
    fn drop(&mut self) {
        self.0.abort();
    }
}

/// Keeps the watcher's poll lease ([`LEASE_KEY`]) renewed while a tick runs,
/// and stops renewing it when dropped.
///
/// [`ClaimLease`] does the same for a merge claim, for the same reason: the
/// work under the lease can outlast the lease.
#[doc(hidden)]
pub struct LeaseKeeper(tokio::task::JoinHandle<()>);

impl LeaseKeeper {
    /// Renews the lease every `ttl / 3` until dropped, or until another
    /// watcher holds it.
    #[doc(hidden)]
    pub fn hold(storage: Arc<Storage>, holder: String, rank: u8, ttl: Duration) -> Self {
        let every = (ttl / 3).max(Duration::from_millis(1));
        Self(tokio::spawn(async move {
            let mut ticker = tokio::time::interval(every);
            // The tick just took the lease; the first renewal is due later.
            ticker.tick().await;
            loop {
                ticker.tick().await;
                match storage.try_take_lease(LEASE_KEY, &holder, rank, ttl) {
                    Ok(true) => {}
                    Ok(false) => break,
                    Err(e) => {
                        tracing::warn!(error = %e, "autofix: could not renew the poll lease");
                    }
                }
            }
        }))
    }
}

impl Drop for LeaseKeeper {
    fn drop(&mut self) {
        self.0.abort();
    }
}

/// The message of a panic payload, for a log line and the heartbeat.
fn panic_message(payload: &(dyn std::any::Any + Send)) -> String {
    let text = payload
        .downcast_ref::<&str>()
        .map(|s| (*s).to_string())
        .or_else(|| payload.downcast_ref::<String>().cloned())
        .unwrap_or_else(|| "non-string panic payload".to_string());
    text.chars().take(200).collect()
}

/// How long to wait after a tick that began at `started` so the next one is
/// `period` after this one *began*.
///
/// Scheduling from the start rather than the end is what keeps the poll period
/// honest: a tick that takes five seconds of a thirty-second period is
/// followed by twenty-five seconds, not thirty. A tick that overran the period
/// yields zero - poll again at once rather than sleeping a negative time.
#[must_use]
pub fn delay_until_due(started: std::time::Instant, period: Duration) -> Duration {
    (started + period).saturating_duration_since(std::time::Instant::now())
}

/// How long one tick may run before the bindings it has not reached are
/// deferred to the next one: three poll periods, and never less than 30 s, so a
/// healthy tick is not cut short and a stuck one is bounded to something a user
/// would wait for.
#[must_use]
fn default_tick_budget(poll_secs: u64) -> Duration {
    Duration::from_secs(poll_secs.saturating_mul(3).max(30))
}

/// Settings key of the watcher heartbeat ([`WatcherHeartbeat`]).
pub const HEARTBEAT_KEY: &str = "autofix.watcher";

/// The settings key of the lease that lets one watcher per database poll (see
/// [`Storage::try_take_lease`]).
///
/// The GUI, `cdmn serve` and every `cdmn run` start a watcher. Without the
/// lease each polled every binding - multiplying API use - and whichever
/// recorded a wake-up first published it on its own bus, so a headless run
/// could take another session's corrective turn.
pub const LEASE_KEY: &str = "autofix.watcher.lease";
/// Lease rank of a watcher with no window (`cdmn serve`, `cdmn run`).
pub const LEASE_RANK_HEADLESS: u8 = 0;
/// Lease rank of a watcher with a window, which takes the lease from a
/// headless one (see [`AutofixWatcher::interactive`]).
pub const LEASE_RANK_INTERACTIVE: u8 = 1;
/// Most poll problems kept in the heartbeat.
const MAX_PROBLEMS: usize = 10;

/// What the running watcher last did, stored as JSON under
/// [`HEARTBEAT_KEY`] after every poll so any process sharing the database
/// (the `autofix_status` tool, the server) can tell whether a watcher is
/// running and how its last poll went.
#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub struct WatcherHeartbeat {
    /// Process id of the codemason running the watcher.
    pub pid: u32,
    /// RFC 3339 time the watcher started.
    pub started_at: String,
    /// RFC 3339 time of the last finished poll.
    pub last_tick_at: String,
    /// Seconds between polls.
    pub poll_secs: u64,
    /// Wake-ups per kind per commit before pausing.
    pub max_attempts: u32,
    /// Bindings polled in the last tick.
    pub watched: usize,
    /// Wake-ups published in the last tick.
    pub triggered: usize,
    /// Why a binding could not be polled in the last tick (no credentials,
    /// an API error), at most `MAX_PROBLEMS`.
    pub problems: Vec<String>,
}

impl WatcherHeartbeat {
    /// Reads the stored heartbeat; `None` when no watcher ever ran against
    /// this database or the value cannot be read.
    #[must_use]
    pub fn load(storage: &Storage) -> Option<Self> {
        let json = match storage.get_setting(HEARTBEAT_KEY) {
            Ok(json) => json?,
            Err(e) => {
                tracing::debug!(error = %e, "autofix: heartbeat unreadable");
                return None;
            }
        };
        match serde_json::from_str(&json) {
            Ok(beat) => Some(beat),
            Err(e) => {
                tracing::debug!(error = %e, "autofix: heartbeat malformed");
                None
            }
        }
    }

    /// Whether the watcher looks alive at `now`: the next tick is due one
    /// period after the last one started, and that tick may then run for a
    /// whole budget before it stores a new heartbeat - so the grace is one
    /// period plus one budget. A watcher polling through a slow forge is not
    /// reported as stopped for doing exactly that.
    #[must_use]
    pub fn is_live(&self, now: chrono::DateTime<chrono::Utc>) -> bool {
        let Ok(last) = chrono::DateTime::parse_from_rfc3339(&self.last_tick_at) else {
            return false;
        };
        let grace = i64::try_from(
            self.poll_secs
                .saturating_add(default_tick_budget(self.poll_secs).as_secs()),
        )
        .unwrap_or(i64::MAX);
        now.signed_duration_since(last.with_timezone(&chrono::Utc))
            .num_seconds()
            <= grace
    }

    /// The watcher's state word at `now`, as `autofix_status` and the panel
    /// report it.
    ///
    /// # Returns
    ///
    /// `running` when [`Self::is_live`], else `stopped`.
    #[must_use]
    pub fn state_word(&self, now: chrono::DateTime<chrono::Utc>) -> &'static str {
        if self.is_live(now) {
            "running"
        } else {
            "stopped"
        }
    }
}

/// Resolves the API client for a remote; `None` when there are no usable
/// credentials for its host.
pub type SourceResolver = Arc<dyn Fn(&ProjectRemote) -> Option<RequestSource> + Send + Sync>;

/// Reads whether automatic pull-request reviews are on (`vcs.review.enabled`,
/// spec `prreview` FR-012, FR-033).
///
/// A function rather than a value because `/review on` and `/review off` apply
/// without a restart (FR-007), and turning the feature off ends the hold an
/// automatic review puts on the ready verdict and Auto-merge (FR-033).
pub type ReviewEnabled = Arc<dyn Fn() -> bool + Send + Sync>;

/// What an automatic first review of a request runs with: the watcher's
/// reviewer, the bound session's project and that project's stored remote for
/// the request (spec `prreview` FR-012, FR-013).
struct AutomaticReview {
    /// The reviewer that runs the review.
    reviewer: Arc<PrReviewer>,
    /// The bound session's project, whose checkout the review fetches from.
    project: Project,
    /// The project's remote for the bound request.
    remote: ProjectRemote,
}

/// Polls bound sessions with Auto-fix on and publishes
/// [`Event::AutofixTrigger`] for what is new (spec SESSIONMENU D5).
pub struct AutofixWatcher {
    storage: Arc<Storage>,
    event_bus: Arc<EventBus>,
    sources: SourceResolver,
    max_attempts: u32,
    /// Wake-ups per request across all its commits before pausing
    /// (`vcs.autofix.max_total_attempts`).
    max_total_attempts: u32,
    poll: Duration,
    /// Whether a ready request wakes its session instead of only being
    /// announced (`vcs.autofix.wake_on_green`).
    wake_on_green: bool,
    /// Whether automatic pull-request reviews are on, read live so that turning
    /// them off ends the FR-033 hold without a restart.
    review_enabled: ReviewEnabled,
    /// Runs the automatic first review of a pull request this watcher reads as
    /// open, of the same repository and not yet reviewed (spec `prreview`
    /// FR-012). `None` when the watcher was built without one: no automatic
    /// review starts and the watcher behaves as it did before reviews existed.
    reviewer: Option<Arc<PrReviewer>>,
    /// Requests this watcher has a started automatic review of, so a poll that
    /// lands before the review's claim is recorded does not start a second one
    /// (FR-017). A request leaves the set when its review run ends.
    reviews_in_flight: Arc<Mutex<HashSet<RequestKey>>>,
    /// Pull requests with Auto-fix off that came from a fork. They are never
    /// reviewed automatically and a pull request cannot change its repository,
    /// so [`AutofixWatcher::review_unwatched`] reads each one only once.
    known_forks: Mutex<HashSet<RequestKey>>,
    /// How long one tick may run before its unreached bindings are deferred.
    tick_budget: Duration,
    /// Consecutive failed polls per binding, so a forge that is down or
    /// refusing the poll is not asked again every period.
    backoff: Mutex<HashMap<String, PollBackoff>>,
    /// When each `(session, head commit)` last had its merge refused, so a
    /// refusal waits out [`MERGE_REFUSAL_COOLDOWN`] instead of being asked
    /// again every poll.
    merge_refused: Mutex<HashMap<(String, String), std::time::Instant>>,
    /// Session id of the first binding the last tick deferred for lack of
    /// budget; the next tick starts there. The watch list is always read in
    /// session-id order, so restarting every tick at its head would defer the
    /// same tail every time and never poll it.
    resume_from: Mutex<Option<String>>,
    wake: Arc<Notify>,
    polling: Arc<AtomicBool>,
    started_at: String,
    /// This watcher's id in the poll lease ([`LEASE_KEY`]).
    lease_holder: String,
    /// This watcher's precedence for the lease: [`LEASE_RANK_INTERACTIVE`] for
    /// a front end with a window, [`LEASE_RANK_HEADLESS`] otherwise.
    lease_rank: u8,
}

impl Drop for AutofixWatcher {
    /// Lets go of the poll lease, so another watcher on the database takes
    /// over at its next tick rather than when the lease expires.
    fn drop(&mut self) {
        if let Err(e) = self.storage.release_lease(LEASE_KEY, &self.lease_holder) {
            tracing::debug!(error = %e, "autofix: could not release the poll lease");
        }
    }
}

impl std::fmt::Debug for AutofixWatcher {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("AutofixWatcher")
            .field("max_attempts", &self.max_attempts)
            .field("max_total_attempts", &self.max_total_attempts)
            .field("poll", &self.poll)
            .field("wake_on_green", &self.wake_on_green)
            .finish_non_exhaustive()
    }
}

/// The project the bound session belongs to, read from storage by the
/// session's project record and, failing that, by its directory
/// (spec `prreview` FR-013).
fn project_for_session(storage: &Storage, session_id: &str) -> Option<Project> {
    let project_id = match storage.session_project_id(session_id) {
        Ok(Some(id)) => Some(id),
        Ok(None) => None,
        Err(e) => {
            tracing::warn!(
                error = %e,
                session_id,
                "autofix: could not read the session's project"
            );
            return None;
        }
    };
    if let Some(id) = project_id {
        return match storage.get_project(&id) {
            Ok(Some(row)) => Some(Project::from(row)),
            Ok(None) => {
                tracing::warn!(
                    session_id,
                    "autofix: the session's project is not on record"
                );
                None
            }
            Err(e) => {
                tracing::warn!(
                    error = %e,
                    session_id,
                    "autofix: could not read the session's project"
                );
                None
            }
        };
    }
    // A session with no project on record resolves through its directory,
    // as the window's own project lookup does.
    let directory = match storage.get_session(session_id) {
        Ok(Some(session)) => session.directory,
        Ok(None) => {
            tracing::warn!(session_id, "autofix: the bound session is not on record");
            return None;
        }
        Err(e) => {
            tracing::warn!(
                error = %e,
                session_id,
                "autofix: could not read the bound session"
            );
            return None;
        }
    };
    match storage.project_for_directory(&directory) {
        Ok(row) => Some(Project::from(row)),
        Err(e) => {
            tracing::warn!(
                error = %e,
                session_id,
                "autofix: could not resolve the session's project"
            );
            None
        }
    }
}

/// The project's stored remote when it is the GitHub remote of `binding`'s
/// request: the same host and repository, compared case-insensitively because a
/// git remote and a session's binding can spell them differently (spec
/// `prreview` FR-013).
///
/// `None` also when the project has no remote at all. A mismatch is logged at
/// debug because this runs on every poll of a reviewable binding, and a project
/// whose remote does not match is the normal state for a binding it never
/// reviewed.
fn review_remote(project: &Project, binding: &SessionRequest) -> Option<ProjectRemote> {
    match project.remote.clone() {
        Some(stored)
            if stored.kind == RemoteKind::GitHub
                && stored.host.eq_ignore_ascii_case(&binding.host)
                && stored.path.eq_ignore_ascii_case(&binding.repo) =>
        {
            Some(stored)
        }
        _ => {
            tracing::debug!(
                session_id = binding.session_id.as_str(),
                "autofix: the project's remote does not match the bound request; no automatic \
                 review"
            );
            None
        }
    }
}

/// Whether the Auto-fix watcher polls `binding`: its session's Auto-fix is on
/// and not paused, the request is open and the session is not archived - the
/// same set [`Storage::autofix_watch_list`] returns (spec `prreview` FR-012,
/// FR-033).
///
/// Only a watched binding's verdict waits for an automatic review, so a caller
/// outside the watcher (**Merge it**) asks here first. A pull request with
/// Auto-fix off is reviewed too, but nothing holds it back. A read error reads as
/// not watched, the direction that never holds.
#[must_use]
pub fn binding_is_watched(storage: &Storage, binding: &SessionRequest) -> bool {
    match storage.is_autofix_watched(binding.session_id.as_str()) {
        Ok(watched) => watched,
        Err(e) => {
            tracing::warn!(
                error = %e,
                session_id = %binding.session_id,
                "autofix: could not read whether the binding is watched"
            );
            false
        }
    }
}

/// Whether an automatic first review of `binding`'s request can start and hold
/// its verdict: the request is a GitHub pull request from a branch of the same repository, the
/// binding is one the watcher polls ([`binding_is_watched`]), and the bound
/// session's project resolves with a GitHub remote for it (spec `prreview`
/// FR-012, FR-013).
///
/// A caller outside a poll (**Merge it**) asks this to know whether
/// [`review_hold`]'s "due" hold applies: a review that would never start, and
/// one of a binding with Auto-fix off or paused, never holds a verdict.
#[must_use]
pub fn automatic_review_can_start(
    storage: &Storage,
    binding: &SessionRequest,
    kind: RemoteKind,
    snap: &Snapshot,
) -> bool {
    kind == RemoteKind::GitHub
        && snap.same_repo
        && binding_is_watched(storage, binding)
        && project_for_session(storage, binding.session_id.as_str())
            .and_then(|project| review_remote(&project, binding))
            .is_some()
}

/// Why an automatic review holds `snap`'s request back, or `None` when no
/// review is due or running (spec `prreview` FR-033).
///
/// An automatic review is **due** while `review_enabled` is on, the request is
/// an open GitHub pull request from a branch of the same repository (FR-012),
/// no review of it has been recorded, and one can actually start (`review_due`,
/// from [`automatic_review_can_start`] and a reviewer); it is **running** while
/// the latest recorded review is a `running` row that is not abandoned
/// ([`review_is_abandoned`]: its owner process is still running and it is
/// younger than
/// [`PR_REVIEW_ABANDONED_AFTER_MINS`](codemason_storage::PR_REVIEW_ABANDONED_AFTER_MINS)). A
/// posted review's findings hold the verdict themselves (FR-032), and a failed
/// or abandoned review, or turning the feature off, ends the hold.
///
/// A review state that cannot be read is a hold too: unknown is never reported
/// ready, and Auto-merge must not act on it either.
///
/// The Auto-fix watcher and **Merge it** both ask this, so the button refuses
/// what Auto-merge refuses.
#[must_use]
pub fn review_hold(
    storage: &Storage,
    binding: &SessionRequest,
    kind: RemoteKind,
    snap: &Snapshot,
    review_enabled: bool,
    review_due: bool,
) -> Option<String> {
    if !review_enabled {
        return None;
    }
    if kind != RemoteKind::GitHub || snap.state != RequestState::Open || !snap.same_repo {
        return None;
    }
    let last = match storage.last_pr_review(&binding.host, &binding.repo, binding.number) {
        Ok(last) => last,
        Err(e) => {
            tracing::warn!(
                error = %e,
                session_id = %binding.session_id,
                "autofix: could not read the recorded reviews"
            );
            return Some("the review state could not be read".to_string());
        }
    };
    match last {
        None if review_due => Some("an automatic review is due".to_string()),
        // No review is due, or the one that is cannot start: nothing will
        // record a row, so there is nothing to wait for.
        None => None,
        Some(review) if review.state == PrReviewState::Running => {
            // A running row whose owner process is gone is a review that died
            // mid-review (FR-017), and one past the abandonment window is
            // treated the same: neither is a review to wait for.
            (!review_is_abandoned(&review, chrono::Utc::now()))
                .then(|| "a review is running".to_string())
        }
        // Posted: its findings are known and FR-032 holds the verdict for
        // any that are still open. Failed: the automatic review gave up and
        // does not run again (FR-027).
        Some(_) => None,
    }
}

impl AutofixWatcher {
    /// A watcher over `storage`'s bindings.
    ///
    /// # Arguments
    ///
    /// * `storage` - bindings and trigger records.
    /// * `event_bus` - where triggers are published.
    /// * `sources` - API client per remote.
    /// * `config` - `vcs.autofix` settings (poll interval, attempt cap,
    ///   whether a green request wakes the session).
    #[must_use]
    pub fn new(
        storage: Arc<Storage>,
        event_bus: Arc<EventBus>,
        sources: SourceResolver,
        config: &codemason_config::VcsAutofixConfig,
    ) -> Self {
        Self {
            storage,
            event_bus,
            sources,
            max_attempts: config.max_attempts(),
            max_total_attempts: config.max_total_attempts(),
            poll: Duration::from_secs(config.poll_secs()),
            wake_on_green: config.wake_on_green(),
            review_enabled: Arc::new(|| false),
            reviewer: None,
            reviews_in_flight: Arc::new(Mutex::new(HashSet::new())),
            known_forks: Mutex::new(HashSet::new()),
            tick_budget: default_tick_budget(config.poll_secs()),
            backoff: Mutex::new(HashMap::new()),
            merge_refused: Mutex::new(HashMap::new()),
            resume_from: Mutex::new(None),
            wake: Arc::new(Notify::new()),
            polling: Arc::new(AtomicBool::new(false)),
            started_at: chrono::Utc::now().to_rfc3339(),
            lease_holder: uuid::Uuid::new_v4().to_string(),
            lease_rank: LEASE_RANK_HEADLESS,
        }
    }

    /// Gives this watcher the interactive front end's precedence for the poll
    /// lease ([`LEASE_RANK_INTERACTIVE`]): it takes the lease from a headless
    /// watcher at its next tick, and a headless one cannot take it back while
    /// it is live.
    ///
    /// The lease decides which process's bus a wake-up is published on. A
    /// window can open any session and show its notices; a headless consumer
    /// has no window and runs every turn as its default agent. So when both
    /// run, the window is the one that should hear about every request.
    #[must_use]
    pub fn interactive(mut self) -> Self {
        self.lease_rank = LEASE_RANK_INTERACTIVE;
        self
    }

    /// Sets how long one tick may run before the bindings it has not reached
    /// are deferred to the next one (see `AutofixWatcher::tick_budget`).
    ///
    /// The default is three poll periods (at least 30 s). Callers that need a
    /// tighter bound - a test, or an embedder with its own responsiveness
    /// target - say so explicitly.
    #[must_use]
    pub fn with_tick_budget(mut self, budget: Duration) -> Self {
        self.tick_budget = budget;
        self
    }

    /// Sets how the watcher reads whether automatic pull-request reviews are on
    /// (`vcs.review.enabled`, spec `prreview` FR-012, FR-033).
    ///
    /// Read on every poll rather than captured once, so `/review off` ends the
    /// hold an automatic review puts on the ready verdict and Auto-merge without
    /// a restart (FR-007). A watcher built without it reads `false`: with the
    /// feature off no review is due, so nothing is held back.
    #[must_use]
    pub fn with_review_enabled(
        mut self,
        enabled: impl Fn() -> bool + Send + Sync + 'static,
    ) -> Self {
        self.review_enabled = Arc::new(enabled);
        self
    }

    /// Gives this watcher the reviewer that runs its automatic first reviews
    /// (spec `prreview` FR-012, NFR-002).
    ///
    /// The window shares one [`PrReviewer`] between `/review` and this watcher,
    /// so the reviewer's single permit keeps at most one review running in the
    /// process however the review was started (NFR-002). A watcher built
    /// without one starts no review.
    #[must_use]
    pub fn with_reviewer(mut self, reviewer: Arc<PrReviewer>) -> Self {
        self.reviewer = Some(reviewer);
        self
    }

    /// Sets the interval the loop waits between ticks, and the base the poll
    /// backoff doubles from.
    ///
    /// The default is the configured `vcs.autofix.poll_secs`, which is never
    /// below 30 s. An embedder with its own schedule, or a test that needs a
    /// backoff window short enough to observe, says so explicitly.
    #[must_use]
    pub fn with_poll_interval(mut self, poll: Duration) -> Self {
        self.poll = poll;
        self
    }

    /// A handle that makes the running watcher poll now, e.g. after
    /// Auto-fix is turned on.
    #[must_use]
    pub fn wake_handle(&self) -> Arc<Notify> {
        Arc::clone(&self.wake)
    }

    /// A flag that is set while [`AutofixWatcher::tick`] runs.
    ///
    /// A wake sent during a tick is not lost: [`Notify`] keeps it as a permit,
    /// and the loop's next wait returns at once for another full round of
    /// forge calls. That is right when the watch list may have changed since
    /// the tick read it (`/autofix on`), and wasted when the caller only wants
    /// a scan to happen now ("Check now"): the tick in progress is that scan.
    #[must_use]
    pub fn polling_handle(&self) -> Arc<AtomicBool> {
        Arc::clone(&self.polling)
    }

    /// Starts polling every interval, and whenever the wake handle is
    /// notified, until the returned task is aborted.
    ///
    /// The schedule is measured from the *start* of each tick, not from its
    /// end: a tick that takes five seconds of a thirty-second period is
    /// followed by a twenty-five-second wait, so a slow forge does not stretch
    /// every other binding's interval. A tick that overruns the period starts
    /// the next one at once.
    #[must_use]
    pub fn spawn(self) -> tokio::task::JoinHandle<()> {
        tokio::spawn(async move {
            loop {
                let started = std::time::Instant::now();
                self.tick().await;
                let wait = delay_until_due(started, self.poll);
                tokio::select! {
                    () = tokio::time::sleep(wait) => {}
                    () = self.wake.notified() => {}
                }
            }
        })
    }

    /// Polls every watched binding once and publishes what is new.
    ///
    /// A panic inside the tick is caught and logged: the watcher is a detached
    /// task nobody awaits, so a panic escaping here would kill it permanently
    /// and leave only a stale heartbeat behind, with **Check now** silently
    /// doing nothing from then on.
    ///
    /// The catch wraps the future's *polling*, not its construction: an `async`
    /// body runs no code until it is awaited, so a `catch_unwind` around the
    /// call would guard a closure that cannot panic and let the real one
    /// escape.
    ///
    /// # Returns
    ///
    /// The events published, in order (for tests and logging).
    pub async fn tick(&self) -> Vec<Event> {
        if !self.hold_lease() {
            return Vec::new();
        }
        let _scanning = self.scanning();
        // The budget is checked between bindings, so one binding's paginated
        // reads can run past the lease. The keeper renews it while the tick
        // runs; `poll_all` asks [`Self::hold_lease`] again before each binding
        // and stops once another watcher has taken over.
        let _keeper = LeaseKeeper::hold(
            Arc::clone(&self.storage),
            self.lease_holder.clone(),
            self.lease_rank,
            self.lease_ttl(),
        );
        let polled = std::panic::AssertUnwindSafe(self.poll_all())
            .catch_unwind()
            .await;
        match polled {
            Ok(published) => published,
            Err(panic) => {
                let reason = panic_message(&*panic);
                tracing::error!(reason = %reason, "autofix: a poll panicked; the watcher continues");
                self.beat(0, 0, vec![format!("the last poll panicked: {reason}")]);
                Vec::new()
            }
        }
    }

    /// Takes or renews the poll lease ([`LEASE_KEY`]); false when another
    /// watcher on this database holds it.
    ///
    /// The lease outlives a tick that runs to its budget and the wait after
    /// it, with a period to spare, so a live holder never loses it between
    /// ticks. A database error does not stop polling: one watcher too many is
    /// the state before the lease existed, and none at all is worse.
    fn hold_lease(&self) -> bool {
        let ttl = self.lease_ttl();
        match self
            .storage
            .try_take_lease(LEASE_KEY, &self.lease_holder, self.lease_rank, ttl)
        {
            Ok(held) => {
                if !held {
                    tracing::trace!("autofix: another watcher holds the poll lease");
                }
                held
            }
            Err(e) => {
                tracing::warn!(error = %e, "autofix: could not read the poll lease; polling anyway");
                true
            }
        }
    }

    /// How long a taken or renewed lease lasts.
    fn lease_ttl(&self) -> Duration {
        self.poll * 2 + self.tick_budget
    }

    /// Marks a tick as running for as long as the guard lives, including when
    /// the tick unwinds.
    ///
    /// The flag is what **Check now** reads to avoid asking for a scan that is
    /// already happening; a flag left set by an unwind would make the button
    /// do nothing for the rest of the process's life, so it is cleared by
    /// `Drop` rather than by the last statement of the tick.
    fn scanning(&self) -> Scanning<'_> {
        self.polling.store(true, Ordering::SeqCst);
        Scanning(&self.polling)
    }

    /// The body of [`AutofixWatcher::tick`].
    async fn poll_all(&self) -> Vec<Event> {
        let bindings = match self.storage.autofix_watch_list() {
            Ok(bindings) => bindings,
            Err(e) => {
                tracing::warn!(error = %e, "autofix: could not read bindings");
                return Vec::new();
            }
        };
        let mut published = Vec::new();
        let mut problems = Vec::new();
        // One tick is bounded: a forge that answers slowly cannot make a tick
        // run for ever, which would leave every other binding unpolled and
        // **Check now** doing nothing. What is left over is named in the
        // heartbeat rather than dropped in silence.
        let deadline = tokio::time::Instant::now() + self.tick_budget();
        let mut scope = PollScope::default();
        let mut skipped = 0usize;
        let mut backed_off = 0usize;
        // Start where the last tick ran out of budget. `bindings` is sorted by
        // session id, so the first one at or after the deferred id is the
        // place to resume even when bindings came or went in between.
        let start = self
            .resume_from
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .take()
            .and_then(|id| bindings.iter().position(|b| b.session_id >= id))
            .unwrap_or(0);
        let mut first_deferred: Option<String> = None;
        let mut lease_lost = false;
        for binding in bindings[start..].iter().chain(&bindings[..start]) {
            // Another watcher took the lease during this tick (one with a
            // window outranks a headless one): it polls from now on, and
            // carrying on here would publish the same wake-ups twice.
            if lease_lost || !self.hold_lease() {
                lease_lost = true;
                continue;
            }
            if tokio::time::Instant::now() >= deadline {
                skipped += 1;
                if first_deferred.is_none() {
                    first_deferred = Some(binding.session_id.clone());
                }
                continue;
            }
            // A binding that recently failed is left alone until its backoff
            // expires. It is counted rather than silently skipped: an operator
            // looking at a stalled request has to be able to see that the
            // watcher is waiting, and why.
            if let Some(wait) = self.backoff_remaining(binding) {
                backed_off += 1;
                problems.push(format!(
                    "{} ({}): not polled for another {}s after a failed poll",
                    request_label(RemoteKind::parse(&binding.forge), binding.number),
                    binding.repo,
                    wait.as_secs().max(1)
                ));
                continue;
            }
            let failed = self.check(binding, &mut problems, &mut scope).await;
            for event in failed {
                self.event_bus.publish(event.clone());
                published.push(event);
            }
        }
        *self
            .resume_from
            .lock()
            .unwrap_or_else(PoisonError::into_inner) = first_deferred;
        if !lease_lost {
            self.review_unwatched(&mut problems, &mut scope, deadline)
                .await;
        }
        if lease_lost {
            tracing::info!("autofix: another watcher took the poll lease mid-tick; stopping");
            return published;
        }
        if skipped > 0 {
            problems.push(format!(
                "{skipped} binding(s) not polled: the tick's budget of {}s ran out",
                self.tick_budget().as_secs()
            ));
        }
        if backed_off > 0 {
            tracing::debug!(
                backed_off,
                "autofix: bindings deferred by their poll backoff"
            );
        }
        problems.truncate(MAX_PROBLEMS);
        self.beat(bindings.len(), published.len(), problems);
        published
    }

    /// Starts the automatic first review of open pull requests whose Auto-fix is
    /// off (spec `prreview` FR-012): reviewing and fixing are separate settings,
    /// so Auto-fix being off must not cost a pull request its review.
    ///
    /// Only the pull request itself is read, and only while a review of it is
    /// due: nothing here wakes a session, reports a request ready or merges it.
    async fn review_unwatched(
        &self,
        problems: &mut Vec<String>,
        scope: &mut PollScope,
        deadline: tokio::time::Instant,
    ) {
        if self.reviewer.is_none() || !(self.review_enabled)() {
            return;
        }
        let bindings = match self.storage.review_only_list() {
            Ok(bindings) => bindings,
            Err(e) => {
                tracing::warn!(error = %e, "autofix: could not read the bindings to review");
                return;
            }
        };
        let kind = RemoteKind::GitHub;
        for binding in &bindings {
            if tokio::time::Instant::now() >= deadline || !self.hold_lease() {
                return;
            }
            let host = (kind, binding.host.clone());
            let key: RequestKey = (binding.host.clone(), binding.repo.clone(), binding.number);
            let known_fork = self
                .known_forks
                .lock()
                .unwrap_or_else(PoisonError::into_inner)
                .contains(&key);
            if known_fork
                || scope.rate_limited.contains(&host)
                || self.backoff_remaining(binding).is_some()
                || self.automatic_review_target(binding, kind, true).is_none()
            {
                continue;
            }
            let remote = ProjectRemote {
                kind,
                host: binding.host.clone(),
                path: binding.repo.clone(),
                url: String::new(),
                remote_name: String::new(),
                default_branch: None,
            };
            let label = request_label(Some(kind), binding.number);
            let Some(source) = (self.sources)(&remote) else {
                problems.push(format!(
                    "{label} ({}): no {kind} credentials for {}",
                    binding.repo, binding.host
                ));
                continue;
            };
            let RequestSource::GitHub(client) = &source else {
                continue;
            };
            let path = format!("/repos/{}/pulls/{}", binding.repo, binding.number);
            let read = client
                .get(&path)
                .await
                .map_err(|e| FetchError::from_api(&e))
                .and_then(|pull| {
                    RequestInfo::from_github(&pull)
                        .map(|info| (info.state, github_same_repo(&pull, &remote.path)))
                        .ok_or_else(|| FetchError::Other("unexpected response".to_string()))
                });
            let (state, same_repo) = match read {
                Ok(read) => read,
                Err(e) => {
                    let hint = match &e {
                        FetchError::RateLimited { retry_after, .. } => {
                            scope.rate_limited.insert(host);
                            *retry_after
                        }
                        _ => None,
                    };
                    // The error embeds the forge's response body, so only its
                    // redacted text is logged and reported.
                    let text = codemason_types::sanitize::redact_secrets(&e.to_string());
                    let short: String = text.chars().take(200).collect();
                    tracing::warn!(error = %short, session_id = %binding.session_id, "autofix: could not read a pull request to review");
                    let wait = self.record_backoff(binding, hint);
                    problems.push(format!(
                        "{label} ({}): {short} (next poll in {}s)",
                        binding.repo,
                        wait.as_secs().max(1)
                    ));
                    continue;
                }
            };
            self.clear_backoff(binding);
            if state == RequestState::Open && !same_repo {
                self.known_forks
                    .lock()
                    .unwrap_or_else(PoisonError::into_inner)
                    .insert(key);
            } else if state == RequestState::Open {
                self.start_automatic_review(binding, kind, same_repo, &source);
            } else if let Err(e) = self
                .storage
                .record_review_only_state(binding, state.as_str())
            {
                tracing::warn!(error = %e, session_id = %binding.session_id, "autofix: could not record the request's state");
            }
        }
    }

    /// How long one tick may run before the bindings it has not reached are
    /// deferred to the next one.
    fn tick_budget(&self) -> Duration {
        self.tick_budget
    }

    /// Stores the heartbeat for this tick.
    fn beat(&self, watched: usize, triggered: usize, problems: Vec<String>) {
        let beat = WatcherHeartbeat {
            pid: std::process::id(),
            started_at: self.started_at.clone(),
            last_tick_at: chrono::Utc::now().to_rfc3339(),
            poll_secs: self.poll.as_secs(),
            max_attempts: self.max_attempts,
            watched,
            triggered,
            problems,
        };
        let stored = serde_json::to_string(&beat)
            .map_err(anyhow::Error::from)
            .and_then(|json| self.storage.set_setting(HEARTBEAT_KEY, &json));
        if let Err(e) = stored {
            tracing::warn!(error = %e, "autofix: could not store heartbeat");
        }
    }

    /// How much longer `binding` is backed off for, or `None` when it may be
    /// polled now.
    fn backoff_remaining(&self, binding: &SessionRequest) -> Option<Duration> {
        let key = backoff_key(binding);
        let backoff = self.backoff.lock().unwrap_or_else(PoisonError::into_inner);
        let entry = backoff.get(&key)?;
        let now = tokio::time::Instant::now();
        (entry.retry_at > now).then(|| entry.retry_at - now)
    }

    /// Clears `binding`'s backoff after a poll that reached the forge.
    fn clear_backoff(&self, binding: &SessionRequest) {
        let key = backoff_key(binding);
        let mut backoff = self.backoff.lock().unwrap_or_else(PoisonError::into_inner);
        backoff.remove(&key);
    }

    /// Records a failed poll of `binding`, doubling its backoff.
    ///
    /// `hint` is the wait the forge named, when it named one: it is obeyed in
    /// preference to the doubling (up to [`MAX_BACKOFF`]), because a forge that
    /// says "come back in two minutes" knows better than a fixed schedule.
    fn record_backoff(&self, binding: &SessionRequest, hint: Option<Duration>) -> Duration {
        let key = backoff_key(binding);
        let mut backoff = self.backoff.lock().unwrap_or_else(PoisonError::into_inner);
        let failures = backoff.get(&key).map_or(1, |entry| entry.failures + 1);
        // Doubling from one poll period, capped. The shift is bounded so a long
        // outage cannot overflow it.
        let doubled = self
            .poll
            .checked_mul(1u32 << failures.min(16))
            .unwrap_or(MAX_BACKOFF);
        let wait = hint
            .map_or(doubled, |hint| hint.max(self.poll))
            .min(MAX_BACKOFF);
        backoff.insert(
            key,
            PollBackoff {
                failures,
                retry_at: tokio::time::Instant::now() + wait,
            },
        );
        wait
    }

    /// Starts the automatic first review of `binding`'s pull request when one
    /// is due (spec `prreview` FR-012, FR-016, FR-027, NFR-001, NFR-002).
    ///
    /// A review is due while `vcs.review.enabled` is on, the request is an open
    /// GitHub pull request from a branch of the same repository, this watcher
    /// has a reviewer, and no review of the request has been recorded. A posted
    /// review, a failed automatic one (FR-027) and a running one all turn it
    /// away, so a second tick or a new head commit starts no second review; a
    /// request this watcher has only just started is in `reviews_in_flight`
    /// until its claim is recorded.
    ///
    /// The review runs on its own task - the claim inside [`PrReviewer::run`]
    /// decides a race between two processes (FR-017) - so a tick never waits
    /// for it (NFR-001). When the review posts, the watcher is woken so the
    /// findings it carries are picked up at once (FR-014, FR-029).
    ///
    /// A request that cannot be reviewed automatically is logged and left for
    /// the next tick: nothing here fails or delays the poll.
    ///
    /// # Returns
    ///
    /// Whether an automatic review of the request is due or running: this call
    /// started one, or one it started earlier is still in flight. `false` when
    /// none is due, and when one cannot start at all (no reviewer, reviews off,
    /// the request ineligible, the session's project or its remote not
    /// resolvable, or no async runtime). [`review_hold`] holds the ready
    /// verdict only for what this returns `true` for, so a review that can
    /// never be recorded never blocks the verdict (FR-033).
    fn start_automatic_review(
        &self,
        binding: &SessionRequest,
        kind: RemoteKind,
        same_repo: bool,
        source: &RequestSource,
    ) -> bool {
        let Some(AutomaticReview {
            reviewer,
            project,
            remote,
        }) = self.automatic_review_target(binding, kind, same_repo)
        else {
            return false;
        };
        let session_id = binding.session_id.as_str();
        let key: RequestKey = (binding.host.clone(), binding.repo.clone(), binding.number);
        {
            let mut in_flight = self
                .reviews_in_flight
                .lock()
                .unwrap_or_else(PoisonError::into_inner);
            if !in_flight.insert(key.clone()) {
                // A review this watcher started earlier is still in flight.
                return true;
            }
        }
        let Ok(handle) = tokio::runtime::Handle::try_current() else {
            self.reviews_in_flight
                .lock()
                .unwrap_or_else(PoisonError::into_inner)
                .remove(&key);
            tracing::debug!(
                session_id,
                "autofix: no async runtime for an automatic review"
            );
            return false;
        };
        let target = ReviewTarget {
            project,
            remote,
            source: source.clone(),
            number: binding.number,
            session_id: binding.session_id.clone(),
            // FR-019: an automatic review has no window's main model; the
            // reviewer uses `vcs.review.model` or the stored selected model.
            main_model: None,
            // FR-017: an automatic claim only inserts when the pull request has
            // no review row of any state.
            mode: PrReviewClaimMode::Automatic,
        };
        tracing::debug!(
            session_id,
            number = binding.number,
            repo = %binding.repo,
            "autofix: starting the automatic review"
        );
        let in_flight = Arc::clone(&self.reviews_in_flight);
        let wake = Arc::clone(&self.wake);
        handle.spawn(async move {
            let posted = reviewer.run(&target).await.is_ok();
            in_flight
                .lock()
                .unwrap_or_else(PoisonError::into_inner)
                .remove(&key);
            if posted {
                // FR-029: the review's comments and body are work for Auto-fix
                // to pick up now rather than at the next scheduled poll.
                wake.notify_one();
            }
        });
        true
    }

    /// What an automatic first review of `binding`'s request runs with, or
    /// `None` when nothing can start one (spec `prreview` FR-012, FR-013).
    ///
    /// `None` when this watcher has no reviewer, `vcs.review.enabled` is off,
    /// the request is not a GitHub pull request from a branch of the same
    /// repository, a review of it has already been recorded, the bound
    /// session's project cannot be resolved, or that project's stored remote is
    /// not the bound request's repository. The review fetches the pull request's
    /// commits from the project's checkout (FR-013), so both the checkout and
    /// the name of the remote to fetch from must be known.
    ///
    /// The recorded-review read comes before the project lookup so a poll of a
    /// request that already has a review resolves and logs nothing.
    ///
    /// [`AutofixWatcher::start_automatic_review`] is where this is asked, and
    /// its answer is what tells [`review_hold`] whether a review is really
    /// coming (FR-033).
    fn automatic_review_target(
        &self,
        binding: &SessionRequest,
        kind: RemoteKind,
        same_repo: bool,
    ) -> Option<AutomaticReview> {
        let reviewer = Arc::clone(self.reviewer.as_ref()?);
        if !(self.review_enabled)() {
            return None;
        }
        if kind != RemoteKind::GitHub || !same_repo {
            return None;
        }
        let session_id = binding.session_id.as_str();
        match self
            .storage
            .last_pr_review(&binding.host, &binding.repo, binding.number)
        {
            Ok(None) => {}
            Ok(Some(_)) => return None,
            Err(e) => {
                tracing::warn!(
                    error = %e,
                    session_id,
                    "autofix: could not read the recorded reviews"
                );
                return None;
            }
        }
        let project = project_for_session(&self.storage, session_id)?;
        let remote = review_remote(&project, binding)?;
        Some(AutomaticReview {
            reviewer,
            project,
            remote,
        })
    }

    /// The events one binding's poll produces; records what it acts on.
    ///
    /// A poll that could not read the forge records a backoff, so the next
    /// ticks leave the binding alone; a poll that read the request - whether or
    /// not it found anything new - clears it.
    async fn check(
        &self,
        binding: &SessionRequest,
        problems: &mut Vec<String>,
        scope: &mut PollScope,
    ) -> Vec<Event> {
        let Some(kind) = RemoteKind::parse(&binding.forge) else {
            return Vec::new();
        };
        let remote = ProjectRemote {
            kind,
            host: binding.host.clone(),
            path: binding.repo.clone(),
            url: String::new(),
            remote_name: String::new(),
            default_branch: None,
        };
        let noun = kind.noun();
        let request = format!("{} {}{}", noun.short, noun.sigil, binding.number);
        let host = (kind, binding.host.clone());
        if scope.rate_limited.contains(&host) {
            // The host refused an earlier binding this poll: asking again
            // only spends more of the exhausted budget (AF-06). The next poll
            // tries again.
            problems.push(format!(
                "{request} ({}): skipped, {} is rate limited",
                binding.repo, binding.host
            ));
            return Vec::new();
        }
        let Some(source) = (self.sources)(&remote) else {
            // A binding with no credentials silently stops watching, so this is a
            // misconfiguration worth a `warn` - the same level as its sibling
            // "poll failed" problem, which also only lands in the report.
            tracing::warn!(session_id = %binding.session_id, "autofix: no credentials");
            problems.push(format!(
                "{request} ({}): no {} credentials for {}",
                binding.repo, kind, binding.host
            ));
            return Vec::new();
        };
        // The reviews codemason recorded as posted on this request (spec
        // `prreview` FR-029): their comments and review bodies are written by
        // the token's user but are the reviewer's work, so Auto-fix must treat
        // them as review items instead of the agent's own notes. GitLab merge
        // requests are not reviewed by codemason, so there is nothing to read.
        let recorded = if kind == RemoteKind::GitHub {
            match self
                .storage
                .posted_pr_reviews(&binding.host, &binding.repo, binding.number)
            {
                Ok(reviews) => RecordedReviews::from_reviews(&reviews),
                Err(e) => {
                    tracing::warn!(
                        error = %e,
                        session_id = %binding.session_id,
                        "autofix: could not read the recorded reviews"
                    );
                    problems.push(format!(
                        "{request} ({}): could not read the recorded reviews",
                        binding.repo
                    ));
                    return Vec::new();
                }
            }
        } else {
            RecordedReviews::default()
        };
        let snap = match fetch_snapshot_with(
            &source,
            &remote,
            binding.number,
            &mut scope.users,
            &recorded,
        )
        .await
        {
            Ok(snap) => snap,
            Err(e) => {
                if matches!(e, FetchError::RateLimited { .. }) {
                    scope.rate_limited.insert(host);
                }
                // `FetchError::Other` embeds the forge's response body, so the log
                // gets the redacted text the report is built from, not the raw
                // error.
                let text = codemason_types::sanitize::redact_secrets(&e.to_string());
                let short: String = text.chars().take(200).collect();
                tracing::warn!(error = %short, session_id = %binding.session_id, "autofix: poll failed");
                // A forge that refused the call or answered with a failure is
                // not helped by being asked again next period. The wait is the
                // forge's own when it named one, else a doubling backoff.
                let hint = match &e {
                    FetchError::RateLimited { retry_after, .. } => *retry_after,
                    _ => None,
                };
                let wait = self.record_backoff(binding, hint);
                problems.push(format!(
                    "{request} ({}): {short} (next poll in {}s)",
                    binding.repo,
                    wait.as_secs().max(1)
                ));
                return Vec::new();
            }
        };
        // The poll reached the forge and read the request: whatever it found,
        // earlier failures are history.
        self.clear_backoff(binding);
        // A request that can never be announced ready says why. Recorded per
        // binding rather than per poll: the heartbeat holds the last tick's
        // problems, so one line per binding per tick is what a reader sees, and
        // the same line is not repeated for each item.
        if let Some(reason) = &snap.not_ready_reason {
            problems.push(format!(
                "{request} ({}): cannot report ready - {reason}",
                binding.repo
            ));
        }
        let session_id = binding.session_id.as_str();
        match self.storage.record_autofix_poll(
            binding,
            snap.state.as_str(),
            &snap.title,
            &snap.head_sha,
        ) {
            Ok(true) => {}
            Ok(false) => {
                // Rebound or turned off while this poll ran.
                tracing::debug!(session_id, "autofix: binding changed; poll dropped");
                return Vec::new();
            }
            Err(e) => {
                tracing::warn!(error = %e, "autofix: could not record poll");
                return Vec::new();
            }
        }
        if snap.state != RequestState::Open {
            self.record_forge_status(binding, &snap.status, false);
            let summary = format!("{request} {}; auto-fix stopped", snap.state.as_str());
            // Recorded before it is published so two processes polling one
            // database announce the merge once: the row insert is the gate.
            let recorded = match self.storage.record_autofix_lifecycle_notice(
                binding,
                &snap.head_sha,
                CLOSED_KIND,
                &snap.head_sha,
                &summary,
            ) {
                Ok(recorded) => recorded,
                Err(e) => {
                    tracing::warn!(
                        error = %e,
                        session_id,
                        "autofix: could not record the closed notice"
                    );
                    return Vec::new();
                }
            };
            if !recorded {
                return Vec::new();
            }
            return vec![Event::AutofixTrigger {
                session_id: session_id.to_string(),
                kind: CLOSED_KIND.to_string(),
                summary,
                prompt: String::new(),
                request: request_identity(binding),
            }];
        }
        // spec `prreview` FR-012: an open pull request of the same repository
        // that has no recorded review is reviewed once, on its own task so this
        // tick never waits for it (NFR-001). A fork's pull request is reviewed
        // only when the user asks with `/review`.
        let review_due = self.start_automatic_review(binding, kind, snap.same_repo, &source);
        // spec `prreview` FR-033: an automatic review that is due or running
        // holds the ready verdict and Auto-merge back, so a small pull request
        // cannot merge before its review arrives. Only the good-news verdict is
        // held - the wake-ups below are what gets findings fixed - and the
        // reason is named the way every other not-ready reason is, when nothing
        // else already holds the verdict.
        let hold = if snap.ready {
            review_hold(
                &self.storage,
                binding,
                kind,
                &snap,
                (self.review_enabled)(),
                review_due,
            )
        } else {
            None
        };
        // Stored only now, so that a held request is never stored as ready.
        self.record_forge_status(binding, &snap.status, snap.ready && hold.is_none());
        if let Some(reason) = &hold {
            problems.push(format!(
                "{request} ({}): cannot report ready - {reason}",
                binding.repo
            ));
        }
        let mut events = Vec::new();
        for (trigger, items) in &snap.items {
            let woke = !events.is_empty();
            let woken = self
                .wake_for(
                    binding, &source, &remote, &request, &snap, *trigger, items, woke, scope,
                )
                .await;
            match woken {
                Ok(Some(event)) => {
                    let paused =
                        matches!(&event, Event::AutofixTrigger { kind, .. } if kind == "paused");
                    events.push(event);
                    if paused {
                        break;
                    }
                }
                Ok(None) => {}
                Err(e) => {
                    // A wake-up that cannot be recorded is work the user asked
                    // for that will never run, so it is reported with the poll's
                    // problems rather than only logged. On a database missing a
                    // column the recording write names, the watcher otherwise
                    // polled for ever, found the same review comment on every
                    // tick and said nothing: `triggered` stayed 0 and the
                    // heartbeat had no problem to show.
                    let text = codemason_types::sanitize::redact_secrets(&e.to_string());
                    let short: String = text.chars().take(200).collect();
                    problems.push(format!(
                        "{request} ({}): the {} wake-up could not be recorded: {short}",
                        binding.repo,
                        trigger.label()
                    ));
                    tracing::warn!(error = %e, session_id, "autofix: could not record trigger");
                }
            }
        }
        // `ready` is the one good-news case: nothing is outstanding, so there
        // is no `items` entry to fire and the poll would otherwise say
        // nothing at all. It is reported once per head commit (a new commit is
        // a new verdict) and carries no prompt - the user merges - unless
        // `vcs.autofix.wake_on_green` asks for the session to be woken about it.
        if snap.ready && hold.is_none() {
            let quiet = events.is_empty();
            // Auto-merge acts on this very verdict. Waking the session to
            // "verify and report" a request that is about to merge would spend a
            // turn the merge makes pointless, and the `merged` notice that
            // follows says more than the wake could, so the merge wins.
            let wake = self.wake_on_green && !self.merges_when_ready(binding);
            if let Some(event) = self.ready_notice(binding, &request, &snap, quiet, wake) {
                events.push(event);
            }
            // Auto-merge acts on the same verdict but keeps its own claim, so
            // turning it on after the notice was published still merges this
            // commit on the next poll.
            // A host that refused a call this poll is not asked to merge: the
            // next poll tries again (AF-06).
            if quiet && !scope.rate_limited.contains(&host) {
                if let Some(event) = self
                    .auto_merge(binding, &source, &remote, &request, &snap, scope)
                    .await
                {
                    events.push(event);
                }
            }
        }
        events
    }

    /// Stores what this poll read from the forge, with the watcher's final
    /// verdict, for the Auto-fix panel's card and the session map.
    ///
    /// It is shown, not decided on, so a failed write is only logged: it costs
    /// one stale card line until the next poll.
    fn record_forge_status(&self, binding: &SessionRequest, status: &ForgeStatus, ready: bool) {
        let status = ForgeStatus {
            ready,
            ..status.clone()
        };
        match serde_json::to_string(&status) {
            Ok(json) => {
                if let Err(e) = self.storage.record_autofix_forge_status(binding, &json) {
                    tracing::warn!(error = %e, "autofix: could not record forge status");
                }
            }
            Err(e) => tracing::warn!(error = %e, "autofix: forge status unserialisable"),
        }
    }

    /// Merges a ready request when its session has Auto-merge on.
    ///
    /// The attempt is claimed first with [`Storage::claim_autofix_merge`]: the
    /// same gate as the ready notice (still bound, on, not paused, not woken
    /// about this commit, decided in one immediate transaction) and one attempt
    /// per head commit, so a refused merge is reported once and a second
    /// process cannot merge too. The binding is checked again right before the
    /// forge call ([`Storage::automerge_armed`]).
    ///
    /// # Returns
    ///
    /// A `merged` or `automerge_failed` notice, or `None` when Auto-merge is
    /// off (or its state cannot be read, which is never taken as on), the
    /// commit was already attempted, or the merge was cancelled.
    async fn auto_merge(
        &self,
        binding: &SessionRequest,
        source: &RequestSource,
        remote: &ProjectRemote,
        request: &str,
        snap: &Snapshot,
        scope: &mut PollScope,
    ) -> Option<Event> {
        let session_id = binding.session_id.as_str();
        let armed = || match self.storage.automerge_armed(binding) {
            Ok(armed) => armed,
            Err(e) => {
                tracing::warn!(error = %e, session_id, "autofix: auto-merge state unreadable");
                false
            }
        };
        if !armed() {
            return None;
        }
        let refusal_key = (binding.session_id.clone(), snap.head_sha.clone());
        let refused_recently = self
            .merge_refused
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .get(&refusal_key)
            .is_some_and(|at| at.elapsed() < MERGE_REFUSAL_COOLDOWN);
        if refused_recently {
            return None;
        }
        // A claim left behind by a process that died between the claim and its
        // withdrawal would retire this commit for ever. Withdraw it before
        // claiming, so the poll gets a fair attempt at the head commit.
        //
        // The same window is the lease this poll renews while it merges, so a
        // claim that is still being worked on is never old enough to sweep.
        let lease = self.poll;
        let window =
            chrono::Duration::from_std(lease).unwrap_or_else(|_| chrono::Duration::minutes(5));
        match self.storage.reclaim_stale_autofix_claim(
            binding,
            &snap.head_sha,
            READY_KIND,
            MERGE_ITEM,
            window,
        ) {
            Ok(true) => tracing::info!(session_id, "autofix: withdrew a stale merge claim"),
            Ok(false) => {}
            Err(e) => tracing::warn!(error = %e, session_id, "autofix: stale claim sweep failed"),
        }
        let claim = self.storage.claim_autofix_merge(
            binding,
            &snap.head_sha,
            READY_KIND,
            MERGE_ITEM,
            &format!("{request} auto-merge started"),
        );
        let claim = match claim {
            Ok(Some(claim)) => claim,
            Ok(None) => return None,
            Err(e) => {
                tracing::warn!(error = %e, session_id, "autofix: could not claim the merge");
                return None;
            }
        };
        // The sweep's window is shorter than a merge can take, so the claim is
        // renewed while the forge is asked: without this a second process could
        // withdraw it mid-merge and merge the same commit again.
        let renewal = ClaimLease::hold(Arc::clone(&self.storage), claim.clone(), lease);
        let outcome = merge_request(source, remote, binding.number, snap, &armed).await;
        drop(renewal);
        // Every outcome that did not merge withdraws the claim, so a later poll
        // can try again: a transient 5xx, a timeout, a kill between claim and
        // merge, or a 200 that did not merge. Keeping it would retire this
        // commit for ever while the request keeps reading "ready to merge".
        // Withdrawal is matched on the claim's own token, never on the item id:
        // a rebind clears the history, so by now another watcher can hold a
        // claim for the same commit under the same ids, and removing that one
        // would let a third poll merge while the second is still in flight.
        // A queued request keeps its claim too: the queue now owns the merge,
        // and asking again would only be refused as already queued.
        let settled = matches!(
            outcome,
            Ok(MergeOutcome::Merged(_) | MergeOutcome::Queued(_))
        );
        if settled {
            // The claim now records a merge the forge owns. Nobody renews it
            // from here on, so it is settled rather than left for the
            // stale-claim sweep, which would otherwise withdraw a queued
            // request's claim after one poll and ask the forge again.
            if let Err(e) = self.storage.settle_autofix_claim(&claim) {
                tracing::warn!(error = %e, session_id, "autofix: could not settle the merge claim");
            }
        } else {
            self.withdraw_claim(&claim, session_id);
        }
        let refused = match &outcome {
            Ok(MergeOutcome::Failed(_)) => true,
            Err(FetchError::Other(text)) => is_merge_refusal(text),
            Ok(MergeOutcome::Merged(_) | MergeOutcome::Queued(_) | MergeOutcome::Cancelled)
            | Err(FetchError::RateLimited { .. } | FetchError::Malformed { .. }) => false,
        };
        if refused {
            self.merge_refused
                .lock()
                .unwrap_or_else(std::sync::PoisonError::into_inner)
                .insert(refusal_key, std::time::Instant::now());
        }
        let (kind, summary) = match outcome {
            Ok(MergeOutcome::Cancelled) => {
                tracing::info!(session_id, "autofix: auto-merge cancelled before merging");
                return None;
            }
            Ok(MergeOutcome::Merged(None)) => ("merged", format!("{request} merged by auto-merge")),
            Ok(MergeOutcome::Merged(Some(note))) => {
                ("merged", format!("{request} merged by auto-merge; {note}"))
            }
            Ok(MergeOutcome::Queued(position)) => (
                "merge_queued",
                match position {
                    Some(position) => {
                        format!(
                            "{request} added to the merge queue by auto-merge (position {position})"
                        )
                    }
                    None => format!("{request} added to the merge queue by auto-merge"),
                },
            ),
            Ok(MergeOutcome::Failed(reason)) => {
                // The claim is gone, so the next poll tries the forge again;
                // the *notice* is recorded once per commit, through the same
                // dedup the ready notice uses, so a request that keeps failing
                // says so once instead of on every interval.
                let summary = format!("{request} auto-merge failed: {reason}");
                return self.failure_notice(binding, &snap.head_sha, &summary);
            }
            Err(e) => {
                // A **rate-limited** merge backs the binding off exactly as a
                // failed poll does: the forge said its budget is gone, so asking
                // again next period only spends more of it. Any other refusal (a
                // 405 "merging is not allowed", a conflict) leaves the poll
                // period alone - the poll itself just succeeded, and the next one
                // still has to see this request's new CI failures and comments.
                let note = match &e {
                    FetchError::RateLimited { retry_after, .. } => {
                        // The whole host's budget is gone, so the remaining
                        // bindings on it wait for the next poll, exactly as one
                        // whose poll or log read was refused does (AF-06).
                        scope
                            .rate_limited
                            .insert((remote.kind, remote.host.clone()));
                        let wait = self.record_backoff(binding, *retry_after);
                        format!(" (next poll in {}s)", wait.as_secs().max(1))
                    }
                    _ => String::new(),
                };
                // `FetchError` embeds the forge's response body, so the log, the
                // notice and the prompt all get the redacted text.
                let text = codemason_types::sanitize::redact_secrets(&e.to_string());
                let short: String = text.chars().take(200).collect();
                tracing::warn!(error = %short, session_id, "autofix: auto-merge failed");
                let summary = format!("{request} auto-merge failed: {short}{note}");
                return self.failure_notice(binding, &snap.head_sha, &summary);
            }
        };
        tracing::info!(session_id, kind, "autofix: auto-merge");
        Some(Event::AutofixTrigger {
            session_id: session_id.to_string(),
            kind: kind.to_string(),
            summary,
            prompt: String::new(),
            request: request_identity(binding),
        })
    }

    /// The one `automerge_failed` notice per head commit, or `None` when it was
    /// already published for this commit.
    ///
    /// Recorded under [`READY_KIND`] with its own item id, so it neither blocks
    /// nor is blocked by the merge claim ([`MERGE_ITEM`]) or the ready notice
    /// (`ready`): the attempt is retried while the failure is reported once.
    fn failure_notice(
        &self,
        binding: &SessionRequest,
        head_sha: &str,
        summary: &str,
    ) -> Option<Event> {
        match self.storage.record_autofix_ready_notice(
            binding,
            head_sha,
            READY_KIND,
            FAILED_ITEM,
            summary,
        ) {
            Ok(true) => Some(Event::AutofixTrigger {
                session_id: binding.session_id.clone(),
                kind: "automerge_failed".to_string(),
                summary: summary.to_string(),
                prompt: String::new(),
                request: request_identity(binding),
            }),
            Ok(false) => None,
            Err(e) => {
                tracing::warn!(
                    error = %e,
                    session_id = %binding.session_id,
                    "autofix: could not record the auto-merge failure"
                );
                None
            }
        }
    }

    /// Withdraws `claim` so the head commit can be attempted again.
    ///
    /// `false` from [`Storage::release_autofix_claim`] is not an error: the
    /// claim was already superseded by a rebind's fresh one, or withdrawn.
    fn withdraw_claim(&self, claim: &codemason_storage::AutofixClaim, session_id: &str) {
        match self.storage.release_autofix_claim(claim) {
            Ok(true) => tracing::info!(session_id, "autofix: withdrew the merge claim"),
            Ok(false) => tracing::debug!(
                session_id,
                "autofix: the merge claim had already been superseded"
            ),
            Err(e) => tracing::warn!(
                error = %e,
                session_id,
                "autofix: could not withdraw the merge claim"
            ),
        }
    }

    /// Whether Auto-merge will act on the ready verdict for `binding`, making a
    /// green wake-up redundant.
    ///
    /// An unreadable state is `false`, and that is safe: the merge path re-reads
    /// [`Storage::automerge_armed`] inside its own claim immediately before it
    /// calls the forge, so this read decides only whether a wake would be
    /// pointless. It never decides whether a merge happens.
    fn merges_when_ready(&self, binding: &SessionRequest) -> bool {
        match self.storage.automerge_armed(binding) {
            Ok(armed) => armed,
            Err(e) => {
                tracing::warn!(
                    error = %e,
                    session_id = %binding.session_id,
                    "autofix: could not read Auto-merge"
                );
                false
            }
        }
    }

    /// The "nothing is outstanding, this request can be merged" event for a
    /// ready snapshot, if it has not been reported for this head commit
    /// already.
    ///
    /// Nothing is reported for a commit the session was already woken about.
    /// Any recorded wake-up means the session was asked to change this commit,
    /// so the commit that carries the fix is the one whose merge decision is
    /// worth announcing - saying "ready to merge" while the fix is still in
    /// flight would tell the user to land work that is not finished. A
    /// resolved thread or a re-run check on an untouched commit is therefore
    /// silent; that is the price of never reporting a request ready while it
    /// is being worked on.
    ///
    /// That condition and the dedup are both applied by
    /// [`Storage::record_autofix_ready_notice`] inside its own immediate
    /// transaction, not read here first: another process polling the same
    /// binding can record a wake-up for this commit between any read and the
    /// write, and the notice would then be published over work in progress.
    ///
    /// `wake` is the only difference between the two shapes the event takes, and
    /// it changes nothing about the recording: the same row, the same dedup, the
    /// same refusal for a commit being worked on. A prompt makes it a wake-up
    /// (`App::handle_autofix_trigger` dispatches a message for a non-empty prompt
    /// and appends a notice for an empty one), so a project that wants the agent
    /// to confirm and report a mergeable commit sets
    /// `vcs.autofix.wake_on_green`.
    ///
    /// # Arguments
    ///
    /// * `binding` - the polled binding.
    /// * `request` - `PR #7` / `MR !7`, for the summary.
    /// * `snap` - this poll's snapshot; its `head_sha` is the dedup key and
    ///   the commit the wake-up history is read for.
    /// * `quiet` - whether nothing was published in this tick.
    /// * `wake` - whether the event carries a prompt that wakes the session.
    ///
    /// # Returns
    ///
    /// The notice or wake-up, or `None` when it does not apply or was already
    /// reported.
    fn ready_notice(
        &self,
        binding: &SessionRequest,
        request: &str,
        snap: &Snapshot,
        quiet: bool,
        wake: bool,
    ) -> Option<Event> {
        if !quiet {
            return None;
        }
        let session_id = binding.session_id.as_str();
        // Worded to claim only what was checked: a comment that is not part of
        // a review thread (a PR conversation comment, a GitLab note that cannot
        // be resolved) is not a review thread and does not hold a merge back.
        let summary = format!(
            "{request} ready to merge: checks are green, no conflicts, no unresolved review threads"
        );
        let recorded = match self.storage.record_autofix_ready_notice(
            binding,
            &snap.head_sha,
            READY_KIND,
            "ready",
            &summary,
        ) {
            Ok(recorded) => recorded,
            Err(e) => {
                tracing::warn!(error = %e, session_id, "autofix: could not record ready notice");
                return None;
            }
        };
        if !recorded {
            return None;
        }
        Some(Event::AutofixTrigger {
            session_id: session_id.to_string(),
            kind: READY_KIND.to_string(),
            summary,
            prompt: if wake {
                ready_prompt(request, snap)
            } else {
                String::new()
            },
            request: request_identity(binding),
        })
    }

    /// The event for the new `items` of one trigger kind, if any: a wake-up,
    /// or a pause once the attempt cap is reached.
    #[allow(clippy::too_many_arguments)] // reason: one call site, all borrowed context
    async fn wake_for(
        &self,
        binding: &SessionRequest,
        source: &RequestSource,
        remote: &ProjectRemote,
        request: &str,
        snap: &Snapshot,
        kind: TriggerKind,
        items: &[TriggerItem],
        woke_this_poll: bool,
        scope: &mut PollScope,
    ) -> anyhow::Result<Option<Event>> {
        let session_id = binding.session_id.as_str();
        let ids: Vec<String> = items.iter().map(|i| i.id.clone()).collect();
        let fresh = self.storage.new_autofix_items(
            session_id,
            &snap.head_sha,
            kind.as_str(),
            &ids,
            kind.dedup_scope(),
        )?;
        if fresh.is_empty() {
            return Ok(None);
        }
        let attempts = self
            .storage
            .autofix_attempts(session_id, &snap.head_sha, kind.as_str())?;
        // The per-commit count restarts on every push, so an agent that
        // pushes on each wake-up would never reach it; the request's total
        // across commits is what bounds that loop.
        let total = self.storage.autofix_total_attempts(session_id)?;
        let over_total = total >= self.max_total_attempts;
        if (attempts >= self.max_attempts || over_total) && woke_this_poll {
            // This poll has already woken the session. Pausing now would make
            // the app drop that wake-up (it refuses a paused binding's prompt)
            // after its items were recorded as handled. These items stay
            // unrecorded, so the next poll finds them and pauses then.
            return Ok(None);
        }
        if attempts >= self.max_attempts || over_total {
            // Record what tripped the cap *before* pausing. A cap that left the
            // items "fresh" made `/autofix on` resume straight back onto the
            // identical unchanged commit: `set_session_autofix` clears
            // `autofix_resumed_at`, the attempts drop to zero, and the next tick
            // wakes on the same work again - an endless pause/resume loop, each
            // resume burning a full attempt budget on work already done. The
            // record is what makes the commit's items "already seen", so a
            // resume only re-wakes on genuinely new work.
            //
            // The order matters: `record_autofix_wakeup` re-checks the binding
            // in its own transaction and a *paused* binding is not current, so
            // a record written after the pause below writes nothing at all.
            let summary = if over_total && attempts < self.max_attempts {
                format!(
                    "{request} auto-fix paused: {total} wake-ups since it was turned on; needs you"
                )
            } else {
                format!(
                    "{request} auto-fix paused: {} after {attempts} attempts; needs you",
                    kind.label()
                )
            };
            match self.storage.record_autofix_wakeup(
                binding,
                &snap.head_sha,
                kind.as_str(),
                &fresh,
                &summary,
                kind.dedup_scope(),
            ) {
                Ok(_) => {}
                Err(e) => tracing::warn!(
                    error = %e,
                    session_id,
                    "autofix: could not record the items that tripped the attempt cap"
                ),
            }
            // Then pause inside one transaction that re-reads the binding, so it
            // happens only while the session is still bound to this request
            // with Auto-fix on and still at the cap, and only the process whose
            // write paused it announces it (audit AF-02). The count it returns
            // is not the one in the message: recording the items above counts as
            // one more wake-up, and the message names the attempt that tripped
            // the cap.
            if self
                .storage
                .pause_autofix_if_current(
                    binding,
                    &snap.head_sha,
                    kind.as_str(),
                    self.max_attempts,
                    self.max_total_attempts,
                )?
                .is_none()
            {
                return Ok(None);
            }
            return Ok(Some(Event::AutofixTrigger {
                session_id: session_id.to_string(),
                kind: "paused".to_string(),
                summary,
                prompt: String::new(),
                request: request_identity(binding),
            }));
        }
        let attempt = attempts + 1;
        let summary = format!(
            "{request} auto-fix: {} (attempt {attempt}/{})",
            kind.label(),
            self.max_attempts
        );
        let mut details = Vec::new();
        for item in items.iter().filter(|i| fresh.contains(&i.id)) {
            // A rate-limited host is not asked for more logs this poll; the
            // wake-up still goes out, without the log tail (AF-06).
            let host = (remote.kind, remote.host.clone());
            let log = match &item.log {
                Some(log) if !scope.rate_limited.contains(&host) => {
                    match job_log(source, remote, log).await {
                        Ok(log) => log,
                        Err(_) => {
                            scope.rate_limited.insert(host);
                            None
                        }
                    }
                }
                Some(_) | None => None,
            };
            // A reviewer's comment is attacker-controlled free text (anyone who
            // can open a request against the bound repository writes it), so it is
            // redacted like a CI log tail before it leaves this function: the text
            // is both sent to the model and stored as the session's message.
            let text = codemason_types::sanitize::redact_secrets(&item.text);
            details.push(match log {
                Some(log) => format!("{}, log tail:\n```\n{log}\n```", text),
                None => text,
            });
        }
        // Dedup is decided again inside this write, in one immediate
        // transaction: the `new_autofix_items` read above only shapes the
        // prompt, and two polls landing either side of a push could both have
        // seen the same comment as fresh.
        // The total cap is checked again inside this write, so two processes
        // that both read the last free attempt cannot both spend it.
        let recorded = self.storage.record_autofix_wakeup_within_budget(
            binding,
            &snap.head_sha,
            kind.as_str(),
            &fresh,
            &summary,
            kind.dedup_scope(),
            self.max_total_attempts,
        )?;
        if recorded.is_empty() {
            // Another process recorded these first, the request reached its
            // total cap meanwhile (the next poll pauses it), or the binding
            // changed or Auto-fix was turned off meanwhile.
            return Ok(None);
        }
        Ok(Some(Event::AutofixTrigger {
            session_id: session_id.to_string(),
            kind: kind.as_str().to_string(),
            summary,
            prompt: prompt(request, remote.kind, snap, kind, &details),
            request: request_identity(binding),
        }))
    }
}

/// Which request `binding` names, for the trigger it publishes.
///
/// Carried on every wake-up so the handler can refuse one whose request is no
/// longer the session's binding (a rebind between publish and handle).
fn request_identity(binding: &SessionRequest) -> RequestIdentity {
    RequestIdentity {
        forge: binding.forge.clone(),
        host: binding.host.clone(),
        repo: binding.repo.clone(),
        number: binding.number,
    }
}

/// The text of one forge-derived line, safe to put on a line of the prompt.
///
/// A forge title or branch name is attacker-controlled: anyone who can open a
/// request against the bound repository chooses it. A title carrying a line
/// break would otherwise put text on a line of its own *above* the guard-rail
/// instruction ("Never merge the ..."), and the model reads the last word as
/// the instruction. Folding every control character and every run of
/// whitespace into one space keeps the value on the line it is quoted on, so
/// nothing it contains can read as a line of its own.
fn inline(value: &str) -> String {
    let mut out = String::with_capacity(value.len());
    let mut spaced = false;
    for ch in value.chars() {
        if ch.is_whitespace() || ch.is_control() {
            spaced = true;
            continue;
        }
        if spaced && !out.is_empty() {
            out.push(' ');
        }
        spaced = false;
        out.push(ch);
    }
    out
}

/// Backtick-quotes `value` so it cannot close the code span it is drawn in: a
/// branch named `` `x` `` would otherwise end the span and let what follows read
/// as prose. A run of backticks is replaced by the same run in single quotes.
fn quoted_branch(branch: &str) -> String {
    let folded = inline(branch);
    let mut out = String::with_capacity(folded.len());
    for ch in folded.chars() {
        match ch {
            '`' => out.push('\''),
            other => out.push(other),
        }
    }
    out
}

/// What a review wake-up asks for, per forge.
///
/// The definition of done for a review comment is not the pushed commit: the
/// reviewer who wrote it reads the answer on the thread, and an unresolved
/// thread holds the request back from being reported ready. So the ask names
/// the two tools that finish it - reply on the conversation, then resolve it -
/// and says what to do with the comments that have no conversation to resolve
/// (a review body, a pull request conversation comment, a discussion GitLab
/// reports as not resolvable).
///
/// A comment that *has* a thread but whose id this poll could not read is not
/// one of those. The GraphQL thread walk can fail or stop at its budget, and
/// the REST comment it leaves behind is still an inline comment on a thread
/// the reviewer is watching, so the ask sends the agent to `github_get_pr` for
/// the missing id rather than to the pull request conversation: answering there
/// would leave the thread it was written on open for ever.
///
/// Both tool names and both parameter names are this module's own words, so a
/// commenter cannot rename them; the ids themselves reach the prompt beside the
/// comment ([`ThreadRef`]).
fn review_ask(forge: RemoteKind) -> String {
    match forge {
        RemoteKind::GitHub => {
            "Address each comment with a code change where one is needed, then commit and push. \
             Pushing is not the end of the job: reply on each review thread with \
             `github_reply_review_thread` - one line saying what you changed, passing the \
             `thread_id` quoted beside the comment - then resolve that thread with \
             `github_resolve_review_thread`. An inline comment - one quoted with the file and \
             line it is on - that carries no `thread_id` is still an inline comment: the \
             review-thread state could not be read this poll. Do not answer that one on the \
             conversation. Call `github_get_pr`, which lists the request's review threads with \
             their ids, find the thread holding that comment, and reply and resolve there. Only a \
             review body (quoted with no file and line) or a pull request conversation comment \
             has no thread: answer those with `github_comment_issue`. Leave a `changes \
             requested` review to its reviewer - only they can clear it."
                .to_string()
        }
        RemoteKind::GitLab => {
            "Address each comment with a code change where one is needed, then commit and push. \
             Pushing is not the end of the job: reply on each discussion with \
             `gitlab_reply_to_discussion` - one line saying what you changed, passing the merge \
             request `iid` and the `discussion_id` quoted beside the comment - then resolve it \
             with `gitlab_resolve_discussion`. GitLab refuses a discussion it reports as not \
             resolvable; that one is a plain merge request comment - reply to it and skip the \
             resolve."
                .to_string()
        }
    }
}

/// The user-role message that wakes the session.
///
/// The model that reads this prompt then runs tools against the user's
/// checkout, and every free-text part of it except this module's own words is
/// chosen by whoever can comment on the bound request. Its shape is therefore
/// fixed, and the order matters:
///
/// 1. one `Auto-fix: ` line naming what happened and which request. This is
///    what `split_autofix_prompt` (in `codemason-app-core`) keys on to draw the
///    wake-up as one collapsible row, so it must stay the first line and must
///    carry no forge-chosen text;
/// 2. the guard rail - never merge, never force-push, resolve the threads -
///    **before** any forge-derived text, so nothing a commenter wrote can
///    precede the instruction;
/// 3. the request's title and branch, each folded onto one line;
/// 4. the quoted items, capped by [`quote_details`];
/// 5. what to do, and the reminder not to wait for CI.
///
/// The ask for a review wake-up names the forge's own reply and resolve tools,
/// because pushing the fix is only half of answering a review: the reviewer
/// reads the answer on the thread they wrote, and an open thread keeps the
/// request from being reported ready whatever the code does.
fn prompt(
    request: &str,
    forge: RemoteKind,
    snap: &Snapshot,
    kind: TriggerKind,
    details: &[String],
) -> String {
    let short_sha = codemason_types::strutil::short_prefix(&snap.head_sha, 10);
    let (what, ask) = match kind {
        TriggerKind::Ci => (
            codemason_types::autofix_text::CI_LABEL,
            "Find the cause, fix it, then commit and push.".to_string(),
        ),
        TriggerKind::Conflict => (
            codemason_types::autofix_text::CONFLICT_HEADLINE,
            "Merge or rebase onto the target branch, resolve the conflicts, run the \
             tests, then commit and push."
                .to_string(),
        ),
        TriggerKind::Review => (
            codemason_types::autofix_text::REVIEW_HEADLINE,
            review_ask(forge),
        ),
    };
    // Both values are forge-derived and therefore attacker-controlled, so
    // neither may reach the prompt as more than one line: a title with a blank
    // line in it would otherwise write text on a line of its own, and a branch
    // with a backtick would close its code span.
    let title = inline(&codemason_types::sanitize::redact_secrets(&snap.title));
    let branch = quoted_branch(&snap.source_branch);
    // The guard rail leads. It used to be the last sentence before the ask, so
    // it followed the title: a request's author could put an instruction of
    // their own above it and a model reading top-down met theirs first. The
    // headline it now follows carries only this module's words and the
    // binding's number, never a forge-chosen string.
    let head = format!(
        "Auto-fix: {what} on {request} (commit {short_sha}).\n\n{}\n\n\
         {request} \"{title}\" (branch `{branch}`).",
        guard_rail(request)
    );
    let tail = format!("{ask}\n\n{}", no_wait(request));
    // The quoted items are the only unbounded part, so they get what the fixed
    // text leaves of the budget, less what the FR-031 line that follows them
    // would need at its longest (one line per item left out).
    let note_reserve = if kind == TriggerKind::Review {
        omitted_findings_note(details.len()).len() + 2
    } else {
        0
    };
    let budget = MAX_PROMPT_BYTES.saturating_sub(head.len() + tail.len() + 4 + note_reserve);
    let (quoted, omitted) = quote_details(details, budget);
    // A wake-up that cannot quote every finding tells the session how many were
    // left out and to read every unresolved review thread before it ends the
    // turn (FR-031): without it a finding past the quote cap would be skipped,
    // and only its open thread would hold the request back from ready.
    let note = if omitted > 0 && kind == TriggerKind::Review {
        omitted_findings_note(omitted)
    } else {
        String::new()
    };
    let mut out = String::with_capacity(head.len() + quoted.len() + note.len() + tail.len() + 6);
    out.push_str(&head);
    if !quoted.is_empty() {
        out.push_str("\n\n");
        out.push_str(&quoted);
    }
    if !note.is_empty() {
        if quoted.is_empty() {
            out.push_str("\n\n");
        } else {
            out.push('\n');
        }
        out.push_str(&note);
    }
    out.push_str("\n\n");
    out.push_str(&tail);
    out
}

/// The line [`prompt`] adds when some findings of a review could not be quoted
/// (spec `prreview` FR-031): the number left out, and the instruction to read
/// every unresolved review thread before ending the turn.
fn omitted_findings_note(left: usize) -> String {
    format!(
        "{left} finding(s) were not quoted above: read every unresolved review thread on the \
         request before you end the turn, so no finding is skipped."
    )
}

/// The guard rail every wake-up leads with, before any forge-chosen text.
///
/// It used to be the last sentence before the ask, which put it *after* the
/// request's title - and anyone who can open a request against the bound
/// repository writes that title, so a model reading top-down met a stranger's
/// instruction before this module's. The headline above it carries only this
/// module's words and the binding's number.
fn guard_rail(request: &str) -> String {
    format!(
        "Never merge the {request} and never force-push; always resolve review threads once you \
         have addressed them."
    )
}

/// The closing instruction every wake-up ends with: act, then stop.
///
/// Without it a session woken about a red check tends to sit in `gh run watch`
/// for the length of the CI run, spending turns on a wait the watcher already
/// performs.
fn no_wait(request: &str) -> String {
    format!(
        "When the work is done - or there is nothing to act on - end the turn. \
         Auto-fix polls this {request} and wakes this session again when CI fails, the branch \
         conflicts or someone comments, so never wait for CI yourself: no `gh run watch`, no \
         `gh pr checks --watch`, no sleep or polling loop. Nothing new to do means stop, not watch."
    )
}

/// The wake-up for a request that went green (`vcs.autofix.wake_on_green`,
/// which is on unless it is turned off).
///
/// The same shape and the same guard rail as [`prompt`], for the same reason: a
/// green request still carries a forge-chosen title and branch, and this session
/// still must not merge it. Merging is Auto-merge's decision or the user's, so
/// the ask is to confirm and report the commit that can land, not to land it.
///
/// There are no items to quote - that is what green means - so the text is the
/// fixed part alone and never approaches [`MAX_PROMPT_BYTES`].
fn ready_prompt(request: &str, snap: &Snapshot) -> String {
    let short_sha = codemason_types::strutil::short_prefix(&snap.head_sha, 10);
    let title = inline(&codemason_types::sanitize::redact_secrets(&snap.title));
    let branch = quoted_branch(&snap.source_branch);
    let ask = "Nothing is outstanding: the checks passed on this commit, the forge reports the \
               request mergeable and every review thread is resolved, so this is the commit that \
               can land. Report that in one line - the commit that is ready to merge - and end the \
               turn. Do not merge it: merging is Auto-merge's call or the user's.";
    format!(
        "Auto-fix: {request} went green (commit {short_sha}).\n\n{}\n\n\
         {request} \"{title}\" (branch `{branch}`).\n\n{ask}\n\n{}",
        guard_rail(request),
        no_wait(request)
    )
}

/// One item, cut to [`MAX_ITEM_BYTES`] with [`CUT_MARKER`].
fn cut_item(item: &str) -> String {
    if item.len() <= MAX_ITEM_BYTES {
        return item.to_string();
    }
    let end = codemason_types::strutil::floor_char_boundary(item, MAX_ITEM_BYTES);
    let mut out = String::with_capacity(end + CUT_MARKER.len());
    out.push_str(&item[..end]);
    out.push_str(CUT_MARKER);
    out
}

/// The items, quoted within `budget` bytes, and how many were not quoted.
///
/// Two things bound a wake-up: how many items it quotes
/// ([`MAX_QUOTED_ITEMS`], which keeps a hundred-comment review readable) and
/// how many bytes it may spend (`budget`, which keeps the prompt inside the
/// model's context). Whichever bites first stops the list, and the rest are
/// counted in one `- N more not quoted` line, and returned as the count so the
/// caller can tell the session to read the threads it did not quote (FR-031):
/// the model then knows it is not seeing everything and can fetch the rest,
/// instead of reading a truncated quote as the whole story.
fn quote_details(details: &[String], budget: usize) -> (String, usize) {
    if details.is_empty() || budget <= OMITTED_MARKER_RESERVE {
        return (String::new(), details.len());
    }
    // The marker is charged whether or not anything is left out, so the text
    // plus the marker can never exceed the budget.
    let spendable = budget - OMITTED_MARKER_RESERVE;
    let mut kept = String::new();
    let mut quoted = 0usize;
    for item in details {
        if quoted == MAX_QUOTED_ITEMS {
            break;
        }
        let text = cut_item(item);
        // +1 for the newline the kept items are joined with.
        if kept.len() + text.len() + 1 > spendable {
            break;
        }
        if quoted > 0 {
            kept.push('\n');
        }
        kept.push_str(&text);
        quoted += 1;
    }
    let left = details.len().saturating_sub(quoted);
    if left > 0 {
        if !kept.is_empty() {
            kept.push('\n');
        }
        kept.push_str(&format!("- {left} more not quoted"));
    }
    (kept, left)
}

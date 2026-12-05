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
//!   commit; one more pauses Auto-fix and tells the user instead.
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
//!   commit with no prompt, so the user is told the request can land instead
//!   of the poll being silent. CI has to be a positive result for that commit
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
//!
//! Depends on the GitHub and GitLab clients in `codemason-tools-vcs` and the
//! request helpers in [`crate::project::requests`].

use std::collections::{HashMap, HashSet};
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::Duration;

use codemason_storage::{DedupScope, SessionRequest, Storage};
use serde_json::Value;
use tokio::sync::Notify;

use crate::event::{Event, EventBus};
use crate::project::requests::{
    FetchError, RequestInfo, RequestSource, RequestState, github_conflicts, github_list,
    gitlab_conflicts,
};
use crate::project::{ProjectRemote, RemoteKind};

/// Lines of a failed job's log included in a wake-up prompt.
const LOG_TAIL_LINES: usize = 40;
/// Largest job log read, in bytes; only its tail is used.
const LOG_LIMIT_BYTES: usize = 4 * 1024 * 1024;
/// Items per page; the maximum both APIs allow.
const PER_PAGE: usize = 100;
/// Pages read per list endpoint per poll.
const MAX_PAGES: u32 = 10;
/// Stored spelling of the informational "nothing is outstanding" notice. It is
/// not a [`TriggerKind`]: it carries no prompt and wakes nothing.
///
/// The spelling itself lives in the table's owner
/// ([`codemason_storage::NOTICE_KIND`]), so a reader of `autofix_events` cannot
/// disagree with the writer about it.
pub const READY_KIND: &str = codemason_storage::NOTICE_KIND;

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
    /// The stored spelling: `ci`, `conflict` or `review`.
    #[must_use]
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::Ci => "ci",
            Self::Conflict => "conflict",
            Self::Review => "review",
        }
    }

    /// Status-line wording, e.g. `CI failed`.
    const fn label(self) -> &'static str {
        match self {
            Self::Ci => "CI failed",
            Self::Conflict => "merge conflict",
            Self::Review => "new review comments or discussion notes",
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
}

/// Reads request `number` of the repository at `remote`: state, head
/// commit, failed CI jobs, conflict and review comments by anyone but the
/// token's own user. Every list endpoint is read page by page, up to
/// [`MAX_PAGES`] pages. When the token's user cannot be determined (for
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
    fetch_snapshot_with(source, remote, number, &mut TokenUsers::new()).await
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
) -> Result<Snapshot, FetchError> {
    let key = (remote.kind, remote.host.clone());
    match source {
        RequestSource::GitHub(client) => {
            github_snapshot(client, remote, number, users.entry(key)).await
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

/// The last [`LOG_TAIL_LINES`] lines of a failed job's log, with
/// credentials redacted; `None` when the log cannot be read or is empty.
pub async fn fetch_job_log(
    source: &RequestSource,
    remote: &ProjectRemote,
    log: &JobLog,
) -> Option<String> {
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
        _ => return None,
    };
    match fetched {
        Ok(text) => {
            let tail = log_tail(&text);
            // CI logs are where secrets get echoed (`set -x`, a failed
            // `curl -H "Authorization: ..."`); this text goes to the model
            // and the session store.
            (!tail.trim().is_empty()).then(|| codemason_types::sanitize::redact_secrets(&tail))
        }
        Err(e) => {
            tracing::debug!(error = %e, ?log, "autofix: job log unavailable");
            None
        }
    }
}

/// The last [`LOG_TAIL_LINES`] lines of `log`.
fn log_tail(log: &str) -> String {
    let lines: Vec<&str> = log.lines().collect();
    lines[lines.len().saturating_sub(LOG_TAIL_LINES)..].join("\n")
}

/// Prompt text for one review comment.
fn comment_text(author: &str, location: Option<String>, body: &str) -> String {
    let place = location.map(|l| format!(" on `{l}`")).unwrap_or_default();
    let quoted: String = body.lines().map(|l| format!("  > {l}\n")).collect();
    format!("- {author}{place}:\n{}", quoted.trim_end())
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
    /// Threads left open that hold a comment by someone other than the token's
    /// user. A thread of the user's own is theirs to resolve and must not hold
    /// a request back from being reported ready.
    unresolved: usize,
    /// Whether the thread state could be read at all. False when the query
    /// failed: an unread thread list is never taken as "all resolved".
    known: bool,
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
    let mut comments: Vec<Value> = connection["nodes"].as_array().cloned().unwrap_or_default();
    let mut has_next = has_next;
    let mut cursor = cursor;
    for _ in 1..MAX_PAGES {
        if !has_next {
            return Ok(Some(comments));
        }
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
                if let FetchError::RateLimited(text) = FetchError::from_api(&e) {
                    return Err(FetchError::RateLimited(text));
                }
                tracing::debug!(
                    error = %e,
                    "autofix: GitHub review-thread comments unreadable past the first page"
                );
                return Ok(None);
            }
        };
        let connection = &body["data"]["node"]["comments"];
        let Some((next, next_cursor)) = page_info(connection) else {
            return Ok(None);
        };
        comments.extend(connection["nodes"].as_array().cloned().unwrap_or_default());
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
/// therefore reports the list as unread, never as empty.
async fn github_review_threads(
    client: &codemason_tools_vcs::github::client::GitHubClient,
    repo: &str,
    number: u64,
    me: &str,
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
        unresolved: 0,
        known: true,
    };
    let mut after: Option<String> = None;
    let mut pages = 0u32;
    loop {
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
                // heartbeat records it.
                if let FetchError::RateLimited(text) = FetchError::from_api(&e) {
                    return Err(FetchError::RateLimited(text));
                }
                tracing::debug!(
                    error = %e,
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
            let Some(comments) = github_thread_comments(client, thread).await? else {
                tracing::debug!(
                    "autofix: GitHub review-thread comments unread to their end; \
                     the thread list is not complete"
                );
                return Ok(ReviewThreads::default());
            };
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
            // settled.
            let mine = comments
                .iter()
                .all(|c| c["author"]["login"].as_str() == Some(me));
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
/// [`MAX_PAGES`] pages. `path` already has a query string.
async fn gitlab_list(
    client: &codemason_tools_vcs::gitlab::GitLabClient,
    path: &str,
) -> Result<Vec<Value>, FetchError> {
    let mut all = Vec::new();
    let mut page = 1;
    for _ in 0..MAX_PAGES {
        let (body, next) = client
            .get_paged(&format!("{path}&per_page={PER_PAGE}&page={page}"))
            .await
            .map_err(|e| FetchError::from_api(&e))?;
        all.extend(body.as_array().cloned().unwrap_or_default());
        match next {
            Some(next) => page = next,
            None => break,
        }
    }
    Ok(all)
}

/// The token user's name from a `/user` response, or `None` when it cannot
/// be read. A rate limit is still an error.
fn identity(result: anyhow::Result<Value>, field: &str) -> Result<Option<String>, FetchError> {
    match result {
        Ok(user) => Ok(user[field].as_str().map(str::to_string)),
        Err(e) => match FetchError::from_api(&e) {
            FetchError::RateLimited(text) => Err(FetchError::RateLimited(text)),
            FetchError::Other(text) => {
                tracing::debug!(error = %text, "autofix: token user unknown; reviews skipped");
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

async fn github_snapshot(
    client: &codemason_tools_vcs::github::client::GitHubClient,
    remote: &ProjectRemote,
    number: u64,
    user: UserSlot<'_>,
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
    let mut failed = Vec::new();
    // CI: failed check runs and failed commit statuses for the head commit.
    let mut in_flight = 0usize;
    let runs = github_list(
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
            continue;
        }
        if !matches!(conclusion, "failure" | "timed_out") {
            continue;
        }
        let Some(id) = run["id"].as_u64() else {
            continue;
        };
        let name = run["name"].as_str().unwrap_or("check");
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
    let suites = github_list(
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
        let Some(id) = suite["id"].as_u64() else {
            continue;
        };
        // The suite carries no workflow name, only the app that owns it, so
        // that is what the prompt can honestly name.
        let app = suite["app"]["name"]
            .as_str()
            .or_else(|| suite["app"]["slug"].as_str())
            .unwrap_or("CI");
        failed.push(TriggerItem::new(
            format!("suite:{id}"),
            format!("- {app} has a workflow that failed to start (no job ran)"),
        ));
    }
    let statuses = github_list(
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
            continue;
        }
        let (Some(id), Some("failure" | "error")) = (entry["id"].as_u64(), Some(state)) else {
            continue;
        };
        let detail = entry["description"].as_str().unwrap_or_default();
        failed.push(TriggerItem::new(
            format!("status:{id}"),
            format!("- status `{context}`: {detail}"),
        ));
    }
    // `push_kind` takes `failed`; its emptiness and the in-flight count still
    // matter for readiness, so read them first.
    let ci_failed = !failed.is_empty();
    let ci_in_flight = in_flight;
    push_kind(&mut items, TriggerKind::Ci, failed);

    // The forge's own verdict. A request it reports as behind, blocked or
    // unstable is not ready even with nothing in the item lists: GitHub's
    // `mergeable_state` is the authoritative answer and `mergeable` is null
    // while it is still being computed.
    let forge_mergeable = pull["mergeable"] == Value::Bool(true)
        && pull["mergeable_state"] == "clean"
        && pull["draft"] != Value::Bool(true);
    let mut conflicted = false;
    if github_conflicts(&pull) {
        conflicted = true;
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
        return Ok(snapshot(info, head_sha, items, false));
    };
    let mut comments = Vec::new();
    // Everything a reviewer has left open, which the forge itself will not
    // merge past: an inline comment that is not in a resolved thread, a review
    // that asks for changes, a review body nobody has answered. A PR
    // conversation comment is not counted - GitHub does not gate a merge on it
    // and it never resolves, so counting it would mean no request that anyone
    // has ever commented on could be reported ready.
    let mut review_outstanding = 0usize;
    let inline = github_list(
        client,
        &format!("/repos/{repo}/pulls/{number}/comments?sort=created"),
        None,
    )
    .await?;
    // The REST comment list carries no resolved state; the GraphQL review
    // threads do. A comment inside a resolved thread is answered and must
    // not wake the session, so read what has been resolved first.
    let threads = github_review_threads(client, repo, number, &me).await?;
    for c in &inline {
        if threads.resolved.contains(&github_comment_node_id(c)) {
            continue;
        }
        let author = c["user"]["login"].as_str().unwrap_or_default();
        let Some(id) = c["id"].as_u64().filter(|_| author != me) else {
            continue;
        };
        review_outstanding += 1;
        let location = c["path"].as_str().map(|path| match c["line"].as_u64() {
            Some(line) => format!("{path}:{line}"),
            None => path.to_string(),
        });
        comments.push(TriggerItem::new(
            format!("comment:{id}"),
            comment_text(author, location, c["body"].as_str().unwrap_or_default()),
        ));
    }
    // An open review thread also blocks the merge on its own, whatever the
    // page of inline comments the poll read: GitHub counts the thread, not the
    // comments in it. `threads.unresolved` is read separately below.
    let reviews = github_list(
        client,
        &format!("/repos/{repo}/pulls/{number}/reviews"),
        None,
    )
    .await?;
    // A "request changes" stands until that reviewer approves or the review is
    // dismissed; a later plain `COMMENTED` review does not clear it, which is
    // why this is a per-reviewer flag rather than the last state seen. The
    // list is oldest first.
    let mut blocking: HashMap<&str, bool> = HashMap::new();
    for r in &reviews {
        let author = r["user"]["login"].as_str().unwrap_or_default();
        match r["state"].as_str().unwrap_or_default() {
            "CHANGES_REQUESTED" => {
                blocking.insert(author, true);
            }
            "APPROVED" | "DISMISSED" => {
                blocking.insert(author, false);
            }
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
        if author == me || approved || (body.is_empty() && !changes_requested) {
            continue;
        }
        let Some(id) = r["id"].as_u64() else {
            continue;
        };
        let text = if body.is_empty() {
            format!("- {author} requested changes")
        } else if changes_requested {
            format!(
                "{}\n  (changes requested)",
                comment_text(author, None, body)
            )
        } else {
            comment_text(author, None, body)
        };
        comments.push(TriggerItem::new(format!("review:{id}"), text));
    }
    let changes_requested = blocking.values().filter(|blocking| **blocking).count();
    // PR conversation comments (`/issues/{n}/comments`), which carry no
    // review-thread state and are where a plain "please also do X" lands.
    let conversation = github_list(
        client,
        &format!("/repos/{repo}/issues/{number}/comments"),
        None,
    )
    .await?;
    for c in &conversation {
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
            comment_text(author, None, body),
        ));
    }
    push_kind(&mut items, TriggerKind::Review, comments);
    // Nothing outstanding, by this poll and by the forge's own verdict. A
    // conversation comment is deliberately absent from `review_outstanding`;
    // see its declaration.
    let ready = forge_mergeable
        && !conflicted
        && !ci_failed
        && ci_in_flight == 0
        && threads.known
        && threads.unresolved == 0
        && review_outstanding == 0
        && changes_requested == 0;
    let mut snap = snapshot(info, head_sha, items, ready);
    snap.same_repo = github_same_repo(&pull);
    Ok(snap)
}

/// Whether pull request `pull`'s head repository is its base repository, by
/// id, else by name; unknown counts as a fork.
fn github_same_repo(pull: &Value) -> bool {
    let (head, base) = (&pull["head"]["repo"], &pull["base"]["repo"]);
    match (head["id"].as_u64(), base["id"].as_u64()) {
        (Some(head), Some(base)) => head == base,
        _ => head["full_name"]
            .as_str()
            .is_some_and(|name| Some(name) == base["full_name"].as_str()),
    }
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
            .await?;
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

    // GitLab's own verdict, from the detailed merge status when the
    // installation reports one and from the older `merge_status` otherwise.
    // A draft MR is not a mergeable request whatever the status says.
    let forge_mergeable = if mr["detailed_merge_status"].is_string() {
        mr["detailed_merge_status"] == "mergeable"
    } else {
        mr["merge_status"] == "can_be_merged" && mr["has_conflicts"] != Value::Bool(true)
    } && mr["draft"] != Value::Bool(true)
        && mr["work_in_progress"] != Value::Bool(true);
    let mut conflicted = false;
    if gitlab_conflicts(&mr) {
        conflicted = true;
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
        return Ok(snapshot(info, head_sha, items, false));
    };
    let discussions = gitlab_list(
        client,
        &format!("/projects/{project}/merge_requests/{number}/discussions?"),
    )
    .await?;
    let mut comments = Vec::new();
    // An open resolvable thread blocks the merge: GitLab counts it as
    // "discussions not resolved". A note that is not resolvable has no such
    // state, so it never holds readiness back.
    let mut unresolved_resolvable = 0usize;
    for discussion in &discussions {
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
            comments.push(TriggerItem::new(
                format!("note:{id}"),
                comment_text(author, location, body),
            ));
        }
    }
    push_kind(&mut items, TriggerKind::Review, comments);
    let ready = forge_mergeable && !conflicted && ci_succeeded && unresolved_resolvable == 0;
    let mut snap = snapshot(info, head_sha, items, ready);
    snap.same_repo = mr["source_project_id"].as_u64().is_some()
        && mr["source_project_id"] == mr["target_project_id"];
    Ok(snap)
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
    }
}

/// Merges request `number` at exactly `snap.head_sha` (Auto-merge), with the
/// repository's default merge method, and deletes its source branch.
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
/// Returns the forge's (redacted) reason when the merge itself fails.
pub async fn merge_request(
    source: &RequestSource,
    remote: &ProjectRemote,
    number: u64,
    snap: &Snapshot,
    still_armed: &(dyn Fn() -> bool + Send + Sync),
) -> Result<MergeOutcome, String> {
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
                // allowed.
                Err(e) => tracing::debug!(error = %e, "autofix: merge settings unreadable"),
            }
            if !still_armed() {
                return Ok(MergeOutcome::Cancelled);
            }
            client
                .put(&format!("/repos/{repo}/pulls/{number}/merge"), &body)
                .await
                .map_err(|e| redact(&e))?;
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
            client
                .put(
                    &format!("/projects/{project}/merge_requests/{number}/merge"),
                    &serde_json::json!({
                        "sha": snap.head_sha,
                        "should_remove_source_branch": snap.same_repo,
                    }),
                )
                .await
                .map_err(|e| redact(&e))?;
            Ok(MergeOutcome::Merged(None))
        }
    }
}

/// What [`merge_request`] did.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum MergeOutcome {
    /// Merged; the note says what clean-up failed, if any.
    Merged(Option<String>),
    /// Not merged: the binding stopped asking for it before the merge call.
    Cancelled,
}

/// The item id of the auto-merge claim, recorded under [`READY_KIND`] beside
/// the ready notice's own `ready` item: one merge attempt per head commit,
/// claimed independently of whether the notice was already published.
///
/// The claim is taken with [`Storage::claim_autofix_merge`], which stamps a
/// token on the row so a cancelled attempt withdraws *its own* claim rather than
/// whatever claim is standing at that commit when the cancel is handled.
const MERGE_ITEM: &str = "merge";

/// Settings key of the watcher heartbeat ([`WatcherHeartbeat`]).
pub const HEARTBEAT_KEY: &str = "autofix.watcher";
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
    /// an API error), at most [`MAX_PROBLEMS`].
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

    /// Whether the watcher looks alive at `now`: its last poll finished
    /// within two intervals plus a minute (a poll can take a while).
    #[must_use]
    pub fn is_live(&self, now: chrono::DateTime<chrono::Utc>) -> bool {
        let Ok(last) = chrono::DateTime::parse_from_rfc3339(&self.last_tick_at) else {
            return false;
        };
        let grace = i64::try_from(self.poll_secs.saturating_mul(2) + 60).unwrap_or(i64::MAX);
        now.signed_duration_since(last.with_timezone(&chrono::Utc))
            .num_seconds()
            <= grace
    }
}

/// Resolves the API client for a remote; `None` when there are no usable
/// credentials for its host.
pub type SourceResolver = Arc<dyn Fn(&ProjectRemote) -> Option<RequestSource> + Send + Sync>;

/// Polls bound sessions with Auto-fix on and publishes
/// [`Event::AutofixTrigger`] for what is new (spec SESSIONMENU D5).
pub struct AutofixWatcher {
    storage: Arc<Storage>,
    event_bus: Arc<EventBus>,
    sources: SourceResolver,
    max_attempts: u32,
    poll: Duration,
    wake: Arc<Notify>,
    polling: Arc<AtomicBool>,
    started_at: String,
}

impl std::fmt::Debug for AutofixWatcher {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("AutofixWatcher")
            .field("max_attempts", &self.max_attempts)
            .field("poll", &self.poll)
            .finish_non_exhaustive()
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
    /// * `config` - `vcs.autofix` settings (poll interval, attempt cap).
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
            poll: Duration::from_secs(config.poll_secs()),
            wake: Arc::new(Notify::new()),
            polling: Arc::new(AtomicBool::new(false)),
            started_at: chrono::Utc::now().to_rfc3339(),
        }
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
    #[must_use]
    pub fn spawn(self) -> tokio::task::JoinHandle<()> {
        tokio::spawn(async move {
            loop {
                self.tick().await;
                tokio::select! {
                    () = tokio::time::sleep(self.poll) => {}
                    () = self.wake.notified() => {}
                }
            }
        })
    }

    /// Polls every watched binding once and publishes what is new.
    ///
    /// # Returns
    ///
    /// The events published, in order (for tests and logging).
    pub async fn tick(&self) -> Vec<Event> {
        self.polling.store(true, Ordering::SeqCst);
        let published = self.poll_all().await;
        self.polling.store(false, Ordering::SeqCst);
        published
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
        let mut scope = PollScope::default();
        for binding in &bindings {
            for event in self.check(binding, &mut problems, &mut scope).await {
                self.event_bus.publish(event.clone());
                published.push(event);
            }
        }
        problems.truncate(MAX_PROBLEMS);
        self.beat(bindings.len(), published.len(), problems);
        published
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

    /// The events one binding's poll produces; records what it acts on.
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
            tracing::debug!(session_id = %binding.session_id, "autofix: no credentials");
            problems.push(format!(
                "{request} ({}): no {} credentials for {}",
                binding.repo, kind, binding.host
            ));
            return Vec::new();
        };
        let snap = match fetch_snapshot_with(&source, &remote, binding.number, &mut scope.users)
            .await
        {
            Ok(snap) => snap,
            Err(e) => {
                if matches!(e, FetchError::RateLimited(_)) {
                    scope.rate_limited.insert(host);
                }
                tracing::warn!(error = %e, session_id = %binding.session_id, "autofix: poll failed");
                let text = codemason_types::sanitize::redact_secrets(&e.to_string());
                let short: String = text.chars().take(200).collect();
                problems.push(format!("{request} ({}): {short}", binding.repo));
                return Vec::new();
            }
        };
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
            return vec![Event::AutofixTrigger {
                session_id: session_id.to_string(),
                kind: "closed".to_string(),
                summary: format!("{request} {}; auto-fix stopped", snap.state.as_str()),
                prompt: String::new(),
            }];
        }
        let mut events = Vec::new();
        for (trigger, items) in &snap.items {
            let woken = self
                .wake_for(binding, &source, &remote, &request, &snap, *trigger, items)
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
                    tracing::warn!(error = %e, session_id, "autofix: could not record trigger")
                }
            }
        }
        // `ready` is the one good-news case: nothing is outstanding, so there
        // is no `items` entry to fire and the poll would otherwise say
        // nothing at all. It is reported once per head commit (a new commit is
        // a new verdict) and carries no prompt - the user merges.
        if snap.ready {
            let quiet = events.is_empty();
            if let Some(event) = self.ready_notice(binding, &request, &snap, quiet) {
                events.push(event);
            }
            // Auto-merge acts on the same verdict but keeps its own claim, so
            // turning it on after the notice was published still merges this
            // commit on the next poll.
            if quiet {
                if let Some(event) = self
                    .auto_merge(binding, &source, &remote, &request, &snap)
                    .await
                {
                    events.push(event);
                }
            }
        }
        events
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
        let outcome = merge_request(source, remote, binding.number, snap, &armed).await;
        let (kind, summary) = match outcome {
            Ok(MergeOutcome::Cancelled) => {
                // The claim bought an attempt the forge never saw. Keeping it
                // would retire this commit for good: a later poll re-arming
                // Auto-merge (or simply the next tick after the user turns it
                // back on) claims nothing and never merges, so the request
                // reports "ready to merge" for ever. Withdraw it instead - and
                // withdraw *this* claim, matched on its token: a rebind clears
                // the history, so by now another watcher can hold a claim for
                // the same commit under the same ids, and removing that one
                // would let a third poll merge while the second is in flight.
                match self.storage.release_autofix_claim(&claim) {
                    Ok(true) => {
                        tracing::info!(
                            session_id,
                            "autofix: withdrew the claim of a cancelled auto-merge"
                        );
                    }
                    Ok(false) => {
                        // Replaced by a rebind's fresh claim, or already gone:
                        // the claim this poll took is no longer standing, so
                        // there is nothing to withdraw and nothing to warn
                        // about.
                        tracing::debug!(
                            session_id,
                            "autofix: the cancelled merge's claim had already been superseded"
                        );
                    }
                    Err(e) => tracing::warn!(
                        error = %e,
                        session_id,
                        "autofix: could not withdraw the cancelled merge claim"
                    ),
                }
                tracing::info!(session_id, "autofix: auto-merge cancelled before merging");
                return None;
            }
            Ok(MergeOutcome::Merged(None)) => ("merged", format!("{request} merged by auto-merge")),
            Ok(MergeOutcome::Merged(Some(note))) => {
                ("merged", format!("{request} merged by auto-merge; {note}"))
            }
            Err(reason) => (
                "automerge_failed",
                format!("{request} auto-merge failed: {reason}"),
            ),
        };
        tracing::info!(session_id, kind, "autofix: auto-merge");
        Some(Event::AutofixTrigger {
            session_id: session_id.to_string(),
            kind: kind.to_string(),
            summary,
            prompt: String::new(),
        })
    }

    /// The informational "nothing is outstanding, this request can be merged"
    /// notice for a ready snapshot, if it has not been reported for this head
    /// commit already.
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
    /// # Arguments
    ///
    /// * `binding` - the polled binding.
    /// * `request` - `PR #7` / `MR !7`, for the summary.
    /// * `snap` - this poll's snapshot; its `head_sha` is the dedup key and
    ///   the commit the wake-up history is read for.
    /// * `quiet` - whether nothing was published in this tick.
    ///
    /// # Returns
    ///
    /// The notice, or `None` when it does not apply or was already reported.
    fn ready_notice(
        &self,
        binding: &SessionRequest,
        request: &str,
        snap: &Snapshot,
        quiet: bool,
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
            prompt: String::new(),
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
        if attempts >= self.max_attempts {
            // Only while the session is still bound to this request with
            // Auto-fix on and still at the cap, and only the process whose
            // write paused it says so, with the count it paused at (audit
            // AF-02).
            let Some(attempts) = self.storage.pause_autofix_if_current(
                binding,
                &snap.head_sha,
                kind.as_str(),
                self.max_attempts,
            )?
            else {
                return Ok(None);
            };
            return Ok(Some(Event::AutofixTrigger {
                session_id: session_id.to_string(),
                kind: "paused".to_string(),
                summary: format!(
                    "{request} auto-fix paused: {} after {attempts} attempts; needs you",
                    kind.label()
                ),
                prompt: String::new(),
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
            let log = match &item.log {
                Some(log) => fetch_job_log(source, remote, log).await,
                None => None,
            };
            details.push(match log {
                Some(log) => format!("{}, log tail:\n```\n{log}\n```", item.text),
                None => item.text.clone(),
            });
        }
        // Dedup is decided again inside this write, in one immediate
        // transaction: the `new_autofix_items` read above only shapes the
        // prompt, and two polls landing either side of a push could both have
        // seen the same comment as fresh.
        let recorded = self.storage.record_autofix_wakeup(
            binding,
            &snap.head_sha,
            kind.as_str(),
            &fresh,
            &summary,
            kind.dedup_scope(),
        )?;
        if recorded.is_empty() {
            // Another process recorded these first, or the binding changed
            // or Auto-fix was turned off meanwhile.
            return Ok(None);
        }
        Ok(Some(Event::AutofixTrigger {
            session_id: session_id.to_string(),
            kind: kind.as_str().to_string(),
            summary,
            prompt: prompt(request, snap, kind, &details),
        }))
    }
}

/// The user-role message that wakes the session.
fn prompt(request: &str, snap: &Snapshot, kind: TriggerKind, details: &[String]) -> String {
    let short_sha: String = snap.head_sha.chars().take(10).collect();
    let (what, ask) = match kind {
        TriggerKind::Ci => ("CI failed", "Find the cause, fix it, then commit and push."),
        TriggerKind::Conflict => (
            "the branch has merge conflicts",
            "Merge or rebase onto the target branch, resolve the conflicts, run the \
             tests, then commit and push.",
        ),
        TriggerKind::Review => (
            "there are new review comments or discussion notes",
            "Address each comment with a code change where one is needed, then commit \
             and push. Reply to a comment only if asked.",
        ),
    };
    format!(
        "Auto-fix: {what} on {request} \"{}\" (branch `{}`, commit {short_sha}).\n\n{}\n\n{ask} \
         Never merge the {request} and never force-push; always resolve review threads \
         once you have addressed them.\n\nWhen the work is done - or there is nothing to act \
         on - end the turn. Auto-fix polls this {request} and wakes this session again when \
         CI fails, the branch conflicts or someone comments, so never wait for CI yourself: \
         no `gh run watch`, no `gh pr checks --watch`, no sleep or polling loop. Nothing new \
         to do means stop, not watch.",
        snap.title,
        snap.source_branch,
        details.join("\n")
    )
}

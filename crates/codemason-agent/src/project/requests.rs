//! Pull/merge request counts per session branch (spec `projects`, T-015).
//!
//! The sessions sidebar shows, beside a session's branch, how many pull
//! requests (GitHub) or merge requests (GitLab) have that branch as their
//! source. The count is fetched with one paginated list call per project,
//! grouped by source branch in memory, never one call per session.
//!
//! [`PullRequestCounts`] owns the schedule: a project is refreshed at most
//! once per interval, the interval doubles (up to one hour) after a rate
//! limit, and any failure leaves the stored counts as they were. The last
//! known count is kept in `sessions.pr_count` so it is available at startup
//! before the first fetch completes.
//!
//! Depends on the GitHub and GitLab API clients in `codemason-tools-vcs`.

use std::collections::HashMap;
use std::sync::{Arc, Mutex, PoisonError};
use std::time::{Duration, Instant};

use anyhow::Result;
use codemason_storage::Storage;
use codemason_tools_vcs::github::client::GitHubClient;
use codemason_tools_vcs::gitlab::GitLabClient;
use serde_json::Value;

use super::{Project, ProjectRemote, RemoteKind};
use crate::event::{Event, EventBus};

/// Interval between refreshes of one project.
pub const BASE_INTERVAL: Duration = Duration::from_mins(5);
/// Longest interval a rate-limited project backs off to.
pub const MAX_INTERVAL: Duration = Duration::from_hours(1);
/// Shortest gap between two refreshes of one project that an activity hint
/// ([`PullRequestCounts::nudge`]) can bring about.
pub const NUDGE_GAP: Duration = Duration::from_mins(1);
/// Schedule key of the PR/MR history refresh
/// ([`PullRequestCounts::refresh_request_history`]); never a project id.
const HISTORY_KEY: &str = "\0request-history";
/// Requests per page; the maximum both APIs allow.
const PER_PAGE: usize = 100;
/// Pages read per project per refresh. A repository with more requests than
/// `MAX_PAGES * PER_PAGE` yields an incomplete result (see
/// [`RequestCountsPage::complete`]).
const MAX_PAGES: u32 = 10;

/// Request counts by source branch, and whether every request was read.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct RequestCountsPage {
    /// Requests seen per source branch.
    pub counts: HashMap<String, i64>,
    /// `false` when the repository has more requests than one refresh
    /// reads. The counts are then lower bounds, and a branch that is absent
    /// may still have requests.
    pub complete: bool,
}

/// An API client able to list a project's pull/merge requests.
///
/// Cloneable so a caller that already resolved the credentials for a remote
/// (the Auto-fix watcher starting a review on its own task, spec `prreview`
/// FR-012, NFR-001) can hand a copy to that task without reading them again.
#[derive(Clone)]
pub enum RequestSource {
    /// The GitHub REST API.
    GitHub(GitHubClient),
    /// The GitLab REST API.
    GitLab(GitLabClient),
}

impl std::fmt::Debug for RequestSource {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        // The clients hold a token; never print them.
        f.write_str(match self {
            Self::GitHub(_) => "RequestSource::GitHub",
            Self::GitLab(_) => "RequestSource::GitLab",
        })
    }
}

/// Why request counts could not be fetched.
#[derive(Debug, thiserror::Error)]
pub enum FetchError {
    /// The API refused the call because its rate limit is exhausted.
    #[error("rate limited: {detail}")]
    RateLimited {
        /// The client's wording.
        detail: String,
        /// How long the forge asked the caller to wait, when it said. The
        /// watcher waits this long rather than polling back into the same
        /// refusal; `None` means the forge sent no instruction and the caller
        /// falls back to its own backoff.
        retry_after: Option<Duration>,
    },
    /// The API answered successfully with a body this poll cannot read: a
    /// missing or wrong-typed key on a 200. It is never treated as an empty
    /// list, because "no items" is the answer that reads as *nothing is
    /// wrong* - a malformed CI list would otherwise turn a red repository
    /// green.
    #[error("malformed response from {path}")]
    Malformed {
        /// The endpoint whose body did not have the expected shape.
        path: String,
    },
    /// Any other failure (network, authentication, unexpected response).
    #[error("{0}")]
    Other(String),
}

impl FetchError {
    /// Classifies an API client's error.
    ///
    /// The forge's own back-off hint is read from the **typed** error the
    /// clients return, not from the message: the message is for a human, and
    /// the wait it used to spell out (`Resets at epoch 1700000000`) could not
    /// be turned into a sleep without parsing prose. A rate limit reported some
    /// other way (a tool, a test double) still classifies as one, with no hint.
    pub(crate) fn from_api(error: &anyhow::Error) -> Self {
        if let Some(limited) = error.downcast_ref::<codemason_tools_vcs::vcs_error::RateLimited>() {
            return Self::RateLimited {
                detail: format!("{error:#}"),
                retry_after: limited.retry_after(),
            };
        }
        let text = format!("{error:#}");
        let lower = text.to_ascii_lowercase();
        if lower.contains("rate limit") || lower.contains(" 429") {
            Self::RateLimited {
                detail: text,
                retry_after: None,
            }
        } else {
            Self::Other(text)
        }
    }
}

/// The array `body` holds under `key` (`None` for a bare array), or
/// [`FetchError::Malformed`] when it is absent or not an array.
///
/// Every list this crate reads is a page of items, and an empty page is a
/// meaningful answer ("nothing failed", "no more pages"). A body that does not
/// carry the array is not that answer - it is a shape change, a proxy rewrite
/// or a partial response - so it must fail the read rather than masquerade as
/// an empty list.
///
/// # Errors
///
/// Returns [`FetchError::Malformed`] naming `path`.
pub(crate) fn expect_array(
    body: &Value,
    key: Option<&str>,
    path: &str,
) -> std::result::Result<Vec<Value>, FetchError> {
    let found = match key {
        Some(key) => body.get(key).and_then(Value::as_array),
        None => body.as_array(),
    };
    found.cloned().ok_or_else(|| FetchError::Malformed {
        path: path.to_string(),
    })
}

/// Counts the pull/merge requests of the repository at `remote`, by source
/// branch. Requests in every state (open, merged, closed) are counted;
/// requests whose source branch lives in a fork are not, because a fork's
/// branch of the same name is a different branch. At most
/// `MAX_PAGES * PER_PAGE` requests are read; the result says whether that
/// was all of them.
///
/// # Errors
///
/// Returns [`FetchError::RateLimited`] when the API's rate limit is
/// exhausted, and [`FetchError::Other`] for any other failure.
pub async fn fetch_request_counts(
    source: &RequestSource,
    remote: &ProjectRemote,
) -> std::result::Result<RequestCountsPage, FetchError> {
    let mut counts: HashMap<String, i64> = HashMap::new();
    // Set when the last page was reached; stays false if the page limit
    // stopped the read first.
    let mut complete = false;
    match source {
        RequestSource::GitHub(client) => {
            for page in 1..=MAX_PAGES {
                let path = format!(
                    "/repos/{}/pulls?state=all&per_page={PER_PAGE}&page={page}",
                    remote.path
                );
                let body = client
                    .get(&path)
                    .await
                    .map_err(|e| FetchError::from_api(&e))?;
                let items = expect_array(&body, None, &path)?;
                for item in &items {
                    // Same predicate the branch lookup uses: comparing the
                    // name alone drops every count once the repository is
                    // renamed, because `origin` still names the old
                    // `owner/name` while the response names the new one.
                    let same_repo = github_same_repo(item, &remote.path);
                    if let (true, Some(branch)) = (same_repo, item["head"]["ref"].as_str()) {
                        *counts.entry(branch.to_string()).or_default() += 1;
                    }
                }
                if items.len() < PER_PAGE {
                    complete = true;
                    break;
                }
            }
        }
        RequestSource::GitLab(client) => {
            let project = codemason_tools_vcs::percent::encode_project_path(&remote.path);
            let mut page = Some(1u32);
            let mut read = 0u32;
            while let Some(current) = page.filter(|_| read < MAX_PAGES) {
                let path = format!(
                    "/projects/{project}/merge_requests?state=all&per_page={PER_PAGE}&page={current}"
                );
                let (body, next) = client
                    .get_paged(&path)
                    .await
                    .map_err(|e| FetchError::from_api(&e))?;
                for item in expect_array(&body, None, &path)? {
                    let same_project = match (
                        item.get("source_project_id").filter(|v| !v.is_null()),
                        item.get("target_project_id").filter(|v| !v.is_null()),
                    ) {
                        (Some(source), Some(target)) => source == target,
                        _ => true,
                    };
                    if let (true, Some(branch)) = (
                        same_project,
                        item.get("source_branch").and_then(Value::as_str),
                    ) {
                        *counts.entry(branch.to_string()).or_default() += 1;
                    }
                }
                read += 1;
                page = next;
            }
            complete = page.is_none();
        }
    }
    Ok(RequestCountsPage { counts, complete })
}

/// The state of one pull/merge request.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum RequestState {
    /// Open (GitHub `open`; GitLab `opened` or `locked`).
    Open,
    /// Merged.
    Merged,
    /// Closed without merging.
    Closed,
}

impl RequestState {
    /// The stored spelling: `open`, `merged` or `closed`.
    #[must_use]
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::Open => "open",
            Self::Merged => "merged",
            Self::Closed => "closed",
        }
    }
}

/// One pull/merge request, as far as binding a session to it needs.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct RequestInfo {
    /// PR number (GitHub) or MR iid (GitLab).
    pub number: u64,
    /// Title.
    pub title: String,
    /// Browser URL.
    pub web_url: String,
    /// Source branch.
    pub source_branch: String,
    /// Target branch; empty when the forge did not say.
    pub target_branch: String,
    /// Current state.
    pub state: RequestState,
    /// Lines added and removed, when the forge reports them: GitHub's
    /// single-request read does, its list reads and GitLab do not.
    pub diff_stats: Option<codemason_storage::DiffStats>,
    /// Why an open request cannot land, as the single-request read reports
    /// it: a conflict with the target branch, or failed CI for the head
    /// commit. A list read reports neither and leaves this clean.
    pub problem: codemason_storage::RequestProblem,
    /// Whether [`Self::problem`]'s `ci_failed` is a verdict this read reached
    /// (`true`) or the clean default of a read that never saw the checks
    /// (`false`). GitHub's checks are a second and third call, which can fail
    /// while the request itself was read fine.
    pub ci_known: bool,
    /// The head commit the CI result is about, when the read that produced
    /// this info reported one. Empty for a list read.
    pub head_sha: Option<String>,
}

impl RequestInfo {
    /// Reads a GitHub pull request object.
    ///
    /// Public so the parse can be tested against a recorded API response
    /// without a live forge (see `tests/test_request_problems.rs`).
    #[must_use]
    pub fn from_github(item: &Value) -> Option<Self> {
        let state = if item["merged_at"].is_string() || item["merged"] == Value::Bool(true) {
            RequestState::Merged
        } else if item["state"] == "open" {
            RequestState::Open
        } else {
            RequestState::Closed
        };
        Some(Self {
            number: item["number"].as_u64()?,
            title: item["title"].as_str().unwrap_or_default().to_string(),
            web_url: item["html_url"].as_str().unwrap_or_default().to_string(),
            source_branch: item["head"]["ref"].as_str().unwrap_or_default().to_string(),
            target_branch: item["base"]["ref"].as_str().unwrap_or_default().to_string(),
            state,
            diff_stats: item["additions"]
                .as_u64()
                .zip(item["deletions"].as_u64())
                .map(|(additions, deletions)| codemason_storage::DiffStats {
                    additions,
                    deletions,
                }),
            // A conflict is read from the pull request itself and so is
            // reported here; a failed check needs a second call, which only
            // `get_request` makes.
            problem: codemason_storage::RequestProblem {
                conflict: github_conflicts(item),
                ci_failed: false,
            },
            // The pull request object carries no checks at all, so nothing
            // here is a CI verdict; `get_request` makes the calls that are.
            ci_known: false,
            head_sha: None,
        })
    }

    /// Reads a GitLab merge request object.
    ///
    /// Public so the parse can be tested against a recorded API response
    /// without a live forge (see `tests/test_request_problems.rs`).
    #[must_use]
    pub fn from_gitlab(item: &Value) -> Option<Self> {
        // Fail closed, as `from_github` does: a state this parse does not
        // recognise (an unreadable field, a state a newer GitLab introduced)
        // must not count as open, or a closed request keeps being watched and
        // its branch keeps being counted.
        let state = match item["state"].as_str() {
            Some("merged") => RequestState::Merged,
            // `locked` is an open request whose discussion was locked.
            Some("opened" | "locked") => RequestState::Open,
            _ => RequestState::Closed,
        };
        Some(Self {
            number: item["iid"].as_u64()?,
            title: item["title"].as_str().unwrap_or_default().to_string(),
            web_url: item["web_url"].as_str().unwrap_or_default().to_string(),
            source_branch: item["source_branch"]
                .as_str()
                .unwrap_or_default()
                .to_string(),
            target_branch: item["target_branch"]
                .as_str()
                .unwrap_or_default()
                .to_string(),
            state,
            diff_stats: None,
            // GitLab reports a conflict on the merge request itself and puts
            // its head pipeline in the same response, so both are free here.
            problem: codemason_storage::RequestProblem {
                conflict: gitlab_conflicts(item),
                ci_failed: gitlab_ci_failed(item),
            },
            // The head pipeline is in this same response, so the verdict is
            // read whether or not it is about the commit being watched.
            ci_known: true,
            head_sha: None,
        })
    }

    /// The problem a history refresh may store for this read, or `None` when
    /// the read cannot describe the row honestly.
    ///
    /// A merged or closed request has no CI left to fail. A read that never saw
    /// the checks has no verdict to report either: its `ci_failed` is the clean
    /// default, not an answer, so storing it would erase a failure the row
    /// already carries and dress a broken request as a healthy one. A conflict
    /// is read from the request itself, so a conflicted row is stored either
    /// way - it is drawn red regardless, and its CI is read again on the first
    /// poll after the conflict clears.
    #[must_use]
    pub fn problem_to_store(&self) -> Option<codemason_storage::RequestProblem> {
        if self.state != RequestState::Open {
            return None;
        }
        if !self.ci_known && !self.problem.conflict {
            return None;
        }
        Some(self.problem)
    }
}

/// Whether a GitHub pull request object reports a conflict with its target
/// branch.
///
/// `mergeable` is `null` until GitHub has computed it, and `mergeable_state`
/// is a separate hint, so both are read: a request is conflicting when the
/// forge says it cannot merge, or names the state `dirty`. This is the one
/// definition of the predicate: the sidebar's red badge and the Auto-fix
/// watcher's conflict trigger both call it, so they agree by construction.
#[must_use]
pub(crate) fn github_conflicts(item: &Value) -> bool {
    item["mergeable"] == Value::Bool(false) || item["mergeable_state"] == "dirty"
}

/// Whether a GitLab merge request object reports a conflict with its target
/// branch: `has_conflicts`, or the `conflict` merge status (GitLab renamed
/// `merge_status` to `detailed_merge_status`, so both are read; the legacy
/// `cannot_be_merged` is its git-level conflict verdict). This is the one
/// definition of the predicate: the sidebar's red badge and the Auto-fix
/// watcher's conflict trigger both call it, so a merge request the badge draws
/// red is one the watcher wakes the session about, and vice versa (audit
/// AG3-12: the watcher tested only the first two and stayed silent).
#[must_use]
pub(crate) fn gitlab_conflicts(item: &Value) -> bool {
    item["has_conflicts"] == Value::Bool(true)
        || item["detailed_merge_status"] == "conflict"
        || item["merge_status"] == "cannot_be_merged"
}

/// Whether a GitLab merge request object's head pipeline has failed.
///
/// The pipeline rides on the merge request response, so this costs no extra
/// call. A pipeline for another commit is a stale result and is ignored, as
/// the Auto-fix watcher ignores it.
fn gitlab_ci_failed(item: &Value) -> bool {
    let pipeline = &item["head_pipeline"];
    let head = item["sha"].as_str();
    pipeline["status"] == "failed" && pipeline["sha"].as_str().is_none_or(|sha| Some(sha) == head)
}

/// Whether CI failed for a GitHub pull request's head commit: any completed
/// check run whose conclusion is a failure, any check suite that concluded
/// `startup_failure` (a workflow that never started a job, so it has no check
/// run), or any commit status whose latest state for its context is `failure`
/// or `error`.
///
/// A check still running is not a failure, and a passing check says nothing
/// about the others, so only failures are collected. These are the lists the
/// Auto-fix watcher reads (through the same [`github_list`]), so a red badge
/// and a wake-up agree.
///
/// # Errors
///
/// Returns [`FetchError::RateLimited`] when the API's rate limit is
/// exhausted, and [`FetchError::Other`] for any other failure.
async fn github_ci_failed(
    client: &GitHubClient,
    repo: &str,
    head_sha: &str,
) -> std::result::Result<bool, FetchError> {
    let runs = github_list(
        client,
        &format!("/repos/{repo}/commits/{head_sha}/check-runs?filter=latest"),
        Some("check_runs"),
    )
    .await?;
    let failed_run = runs.iter().any(|run| {
        let conclusion = run["conclusion"].as_str().unwrap_or_default();
        run["status"] == "completed" && matches!(conclusion, "failure" | "timed_out")
    });
    if failed_run {
        return Ok(true);
    }
    let suites = github_list(
        client,
        &format!("/repos/{repo}/commits/{head_sha}/check-suites"),
        Some("check_suites"),
    )
    .await?;
    if suites
        .iter()
        .any(|suite| suite["status"] == "completed" && suite["conclusion"] == "startup_failure")
    {
        return Ok(true);
    }
    let statuses = github_list(
        client,
        &format!("/repos/{repo}/commits/{head_sha}/statuses"),
        None,
    )
    .await?;
    // The list is newest first and keeps every state change, so only the
    // latest state of each context counts.
    let mut seen = std::collections::HashSet::new();
    Ok(statuses.iter().any(|entry| {
        let context = entry["context"].as_str().unwrap_or("status");
        if !seen.insert(context.to_string()) {
            return false;
        }
        matches!(entry["state"].as_str(), Some("failure" | "error"))
    }))
}

/// Every item of a paginated GitHub list, up to [`MAX_PAGES`] pages. `path`
/// is the endpoint, with a query string or without one; `key` names the array
/// inside an object response (`check_runs`, `statuses`), `None` for a bare
/// array.
///
/// This is the one paginated-list helper both `autofix` and this module use, so
/// the `?`/`&` separator and the malformed-body rule are written once. A
/// caller may pass a path that already carries a query (`?filter=latest`) or
/// that ends in `?`; the separator is chosen in [`page_url`], so a
/// caller cannot build `.../check-suites?&per_page=100`.
///
/// # Errors
///
/// Returns [`FetchError::RateLimited`] for a rate-limited call,
/// [`FetchError::Malformed`] when a page does not carry the expected array, and
/// [`FetchError::Other`] for any other failure.
pub(crate) async fn github_list(
    client: &GitHubClient,
    path: &str,
    key: Option<&str>,
) -> std::result::Result<Vec<Value>, FetchError> {
    Ok(github_list_complete(client, path, key).await?.0)
}

/// [`github_list`], also reporting whether the list was read to its end.
///
/// The second element is `false` when the list was still returning full pages
/// at [`MAX_PAGES`], so there is at least one item this call never saw. A
/// caller that decides something from the list *as a whole* - "no reviewer is
/// still asking for changes" - must fail closed on that, because a truncated
/// list is not a complete answer: the review that blocks the merge can be the
/// one on the page nobody read.
///
/// # Errors
///
/// Returns [`FetchError::RateLimited`] for a rate-limited call,
/// [`FetchError::Malformed`] when a page does not carry the expected array, and
/// [`FetchError::Other`] for any other failure.
pub(crate) async fn github_list_complete(
    client: &GitHubClient,
    path: &str,
    key: Option<&str>,
) -> std::result::Result<(Vec<Value>, bool), FetchError> {
    let mut all = Vec::new();
    for page in 1..=MAX_PAGES {
        let url = page_url(path, page);
        let body = client
            .get(&url)
            .await
            .map_err(|e| FetchError::from_api(&e))?;
        let items = expect_array(&body, key, &url)?;
        let last = items.len() < PER_PAGE;
        all.extend(items);
        if last {
            return Ok((all, true));
        }
    }
    Ok((all, false))
}

/// The URL of one page of a list endpoint `path`.
///
/// The `?`/`&` separator is chosen here rather than by the caller, and a path
/// that already ends in `?` or `&` adds none of its own: the one thing a
/// caller can get wrong about a paginated list - `.../check-suites?` becoming
/// `.../check-suites?&per_page=100&page=1`, or a GitLab path that forgot its
/// `?` becoming `.../discussions&per_page=100` - is not expressible. Both the
/// GitHub and the GitLab list readers page through this function.
pub(crate) fn page_url(path: &str, page: u32) -> String {
    let separator = if path.ends_with('?') || path.ends_with('&') {
        ""
    } else if path.contains('?') {
        "&"
    } else {
        "?"
    };
    format!("{path}{separator}per_page={PER_PAGE}&page={page}")
}

/// The open pull/merge requests of the repository at `remote` whose source
/// is `branch` in that same repository (a fork's branch of the same name is
/// a different branch and is left out).
///
/// # Errors
///
/// Returns [`FetchError::RateLimited`] when the API's rate limit is
/// exhausted, and [`FetchError::Other`] for any other failure.
pub async fn open_requests_for_branch(
    source: &RequestSource,
    remote: &ProjectRemote,
    branch: &str,
) -> std::result::Result<Vec<RequestInfo>, FetchError> {
    use codemason_tools_vcs::percent::{encode_component, encode_project_path};
    let found = match source {
        RequestSource::GitHub(client) => {
            let owner = remote.path.split('/').next().unwrap_or_default();
            let head = encode_component(&format!("{owner}:{branch}"));
            let path = format!(
                "/repos/{}/pulls?state=open&head={head}&per_page={PER_PAGE}",
                remote.path
            );
            let body = client
                .get(&path)
                .await
                .map_err(|e| FetchError::from_api(&e))?;
            body.as_array()
                .map_or(&[][..], Vec::as_slice)
                .iter()
                .filter(|item| github_same_repo(item, &remote.path))
                .filter_map(RequestInfo::from_github)
                .collect::<Vec<_>>()
        }
        RequestSource::GitLab(client) => {
            let path = format!(
                "/projects/{}/merge_requests?state=opened&source_branch={}&per_page={PER_PAGE}",
                encode_project_path(&remote.path),
                encode_component(branch)
            );
            let body = client
                .get(&path)
                .await
                .map_err(|e| FetchError::from_api(&e))?;
            body.as_array()
                .map_or(&[][..], Vec::as_slice)
                .iter()
                .filter(|item| {
                    match (
                        item.get("source_project_id").filter(|v| !v.is_null()),
                        item.get("target_project_id").filter(|v| !v.is_null()),
                    ) {
                        (Some(source), Some(target)) => source == target,
                        _ => true,
                    }
                })
                .filter_map(RequestInfo::from_gitlab)
                .collect::<Vec<_>>()
        }
    };
    Ok(found
        .into_iter()
        .filter(|r| r.source_branch == branch)
        .collect())
}

/// Whether pull request `pull` comes from the repository it targets
/// (`remote_path`, its `owner/name`) rather than from a fork.
///
/// The head and base repositories are compared first, because that answer is
/// in the response itself: by id when it carries both ids, by name otherwise.
/// Comparing the head with the remote's `owner/name` instead goes wrong after a
/// rename, where `origin` still names the old `owner/name` while the response
/// names the new one - the repository's own pull request then drops out of the
/// count and `autofix_add` opens a duplicate. Only a response that omits
/// `base.repo` (a deleted fork, or a trimmed body) is read against
/// `remote_path`, and an absent head repository is never this one.
///
/// This is the one definition of the predicate: `requests` uses it to count a
/// branch's requests in this repository, and `autofix` uses it to decide
/// whether a merged pull request's source branch is the repository's own (a
/// fork's branch is not deleted).
#[must_use]
pub(crate) fn github_same_repo(pull: &Value, remote_path: &str) -> bool {
    let head = &pull["head"]["repo"];
    let base = &pull["base"]["repo"];
    if let (Some(head_id), Some(base_id)) = (head["id"].as_u64(), base["id"].as_u64()) {
        return head_id == base_id;
    }
    let Some(head_name) = head["full_name"].as_str() else {
        return false;
    };
    match base["full_name"].as_str() {
        Some(base_name) => head_name.eq_ignore_ascii_case(base_name),
        None => head_name.eq_ignore_ascii_case(remote_path),
    }
}

/// Reads pull request `number` (GitHub) or merge request iid `number`
/// (GitLab) of the repository at `remote`.
///
/// GitHub's checks need further calls than the pull request itself. A check
/// read that fails leaves [`RequestInfo::ci_known`] `false` rather than failing
/// the whole read, so a caller may bind the request but must not store a CI
/// verdict it never saw (see [`RequestInfo::problem_to_store`]).
///
/// # Errors
///
/// Returns [`FetchError::RateLimited`] when the API's rate limit is
/// exhausted, and [`FetchError::Other`] when the request does not exist or
/// the call fails.
pub async fn get_request(
    source: &RequestSource,
    remote: &ProjectRemote,
    number: u64,
) -> std::result::Result<RequestInfo, FetchError> {
    let mut info = single_request(source, remote, number).await?;
    // GitHub reports a conflict on the pull request but not its checks, so
    // they need further calls. GitLab already answered on the same response.
    // A conflicting or closed request is not asked about at all. A check read
    // that fails for any reason but a rate limit (a token without the Checks
    // permission, a transient 5xx, a body that is not the list we asked for)
    // leaves CI unknown rather than losing the request that was already read:
    // binding it does not depend on its checks. Unknown is carried in
    // [`RequestInfo::ci_known`], so a history refresh keeps the failure the row
    // already reports instead of overwriting it with the clean default.
    if let RequestSource::GitHub(client) = source
        && info.state == RequestState::Open
        && !info.problem.conflict
        && let Some(head_sha) = info.head_sha.clone()
        && !head_sha.is_empty()
    {
        match github_ci_failed(client, &remote.path, &head_sha).await {
            Ok(failed) => {
                info.problem.ci_failed = failed;
                info.ci_known = true;
            }
            Err(e @ FetchError::RateLimited { .. }) => return Err(e),
            Err(e) => tracing::debug!(error = %e, number, "request CI state unreadable"),
        }
    }
    Ok(info)
}

/// The one-request read [`get_request`] starts from: the forge's object for
/// `number`, parsed into a [`RequestInfo`], with the head commit kept aside
/// because a pull request's object names it under `head.sha` rather than at
/// the top level.
///
/// # Errors
///
/// Returns [`FetchError::RateLimited`] when the API's rate limit is
/// exhausted, and [`FetchError::Other`] when the request does not exist or
/// the call fails.
async fn single_request(
    source: &RequestSource,
    remote: &ProjectRemote,
    number: u64,
) -> std::result::Result<RequestInfo, FetchError> {
    let (body, parsed) = match source {
        RequestSource::GitHub(client) => {
            let path = format!("/repos/{}/pulls/{number}", remote.path);
            let body = client
                .get(&path)
                .await
                .map_err(|e| FetchError::from_api(&e))?;
            let parsed = RequestInfo::from_github(&body);
            (body, parsed)
        }
        RequestSource::GitLab(client) => {
            let path = format!(
                "/projects/{}/merge_requests/{number}",
                codemason_tools_vcs::percent::encode_project_path(&remote.path)
            );
            let body = client
                .get(&path)
                .await
                .map_err(|e| FetchError::from_api(&e))?;
            let parsed = RequestInfo::from_gitlab(&body);
            (body, parsed)
        }
    };
    let mut info =
        parsed.ok_or_else(|| FetchError::Other(format!("unexpected response: {body}")))?;
    info.head_sha = body["head"]["sha"].as_str().map(str::to_string);
    Ok(info)
}

impl RequestInfo {
    /// The binding row for `session_id` to this request on `remote`.
    #[must_use]
    pub fn to_session_request(
        &self,
        session_id: &str,
        remote: &ProjectRemote,
    ) -> codemason_storage::SessionRequest {
        codemason_storage::SessionRequest {
            session_id: session_id.to_string(),
            forge: remote.kind.as_str().to_string(),
            host: remote.host.clone(),
            repo: remote.path.clone(),
            number: self.number,
            title: self.title.clone(),
            web_url: self.web_url.clone(),
            head_branch: self.source_branch.clone(),
            state: self.state.as_str().to_string(),
        }
    }
}

/// Which request [`bind_session`] binds.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum BindTarget {
    /// The request with this number (any state).
    Number(u64),
    /// The single open request whose source is this branch.
    Branch(String),
}

/// What [`bind_session`] did.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum BindOutcome {
    /// The session is now bound to this request.
    Bound(RequestInfo),
    /// The branch has no open request; nothing was bound.
    NoneOpen,
    /// The branch has several open requests; nothing was bound.
    Several(Vec<RequestInfo>),
}

/// Looks up the request `target` names on `remote` and binds it to the
/// top-level session of `session_id` (spec SESSIONMENU FR-14).
/// `autofix_default` turns Auto-fix on when the session had no binding.
///
/// # Errors
///
/// Returns a [`FetchError`] when the lookup fails or the request does not
/// exist, and [`FetchError::Other`] when the binding cannot be stored.
pub async fn bind_session(
    storage: &Storage,
    session_id: &str,
    source: &RequestSource,
    remote: &ProjectRemote,
    target: BindTarget,
    autofix_default: bool,
) -> std::result::Result<BindOutcome, FetchError> {
    let info = match target {
        BindTarget::Number(number) => get_request(source, remote, number).await?,
        BindTarget::Branch(branch) => {
            let mut open = open_requests_for_branch(source, remote, &branch).await?;
            match open.len() {
                0 => return Ok(BindOutcome::NoneOpen),
                1 => open.remove(0),
                _ => return Ok(BindOutcome::Several(open)),
            }
        }
    };
    storage
        .bind_session_request(
            &info.to_session_request(session_id, remote),
            autofix_default,
        )
        .map_err(|e| FetchError::Other(format!("could not store the binding: {e}")))?;
    Ok(BindOutcome::Bound(info))
}

/// What one call to [`PullRequestCounts::refresh`] did.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum RefreshOutcome {
    /// Counts were fetched; this many sessions' stored counts changed.
    Updated(usize),
    /// The project was refreshed too recently.
    NotDue,
    /// The project has no GitHub or GitLab remote.
    NoRemote,
    /// No live session of the project has a branch, so nothing would be shown.
    NoBranches,
    /// No stored credentials match the project's remote host.
    NoCredentials,
    /// The fetch failed; stored counts are unchanged.
    Failed {
        /// Whether the failure was a rate limit (the interval was doubled).
        rate_limited: bool,
    },
}

/// When a project may next be refreshed.
#[derive(Debug, Clone, Copy)]
struct Schedule {
    next_allowed: Instant,
    interval: Duration,
    last_attempt: Instant,
}

/// Fetches and stores request counts, at most once per interval per
/// project.
pub struct PullRequestCounts {
    storage: Arc<Storage>,
    event_bus: Arc<EventBus>,
    github_hosts: Vec<codemason_config::GitHubHost>,
    schedule: Mutex<HashMap<String, Schedule>>,
    /// Projects with a refresh running; guarded separately from the schedule
    /// only because the two are never needed together.
    in_flight: Mutex<std::collections::HashSet<String>>,
    /// The conditional-GET cache every GitHub client built here shares. The
    /// clients are built per request, so the cache lives here: the Auto-fix
    /// watcher re-reads the same URLs every poll, and a `304` for an
    /// unchanged one does not count against GitHub's rate limit.
    github_etags: Arc<codemason_tools_vcs::github::EtagCache>,
}

/// Marks a project's refresh as running until dropped, so a refresh that is
/// cancelled or panics still releases the project.
struct InFlight<'a> {
    service: &'a PullRequestCounts,
    project_id: String,
}

impl Drop for InFlight<'_> {
    fn drop(&mut self) {
        self.service
            .in_flight
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .remove(&self.project_id);
    }
}

impl std::fmt::Debug for PullRequestCounts {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("PullRequestCounts").finish_non_exhaustive()
    }
}

impl PullRequestCounts {
    /// Creates the service over the given storage and event bus.
    #[must_use]
    pub fn new(storage: Arc<Storage>, event_bus: Arc<EventBus>) -> Self {
        Self {
            storage,
            event_bus,
            github_hosts: Vec::new(),
            schedule: Mutex::new(HashMap::new()),
            in_flight: Mutex::new(std::collections::HashSet::new()),
            github_etags: Arc::default(),
        }
    }

    /// Serves remotes on these GitHub Enterprise Server hosts
    /// (`vcs.github.hosts`) through their configured `api_url`.
    #[must_use]
    pub fn with_github_hosts(mut self, hosts: Vec<codemason_config::GitHubHost>) -> Self {
        self.github_hosts = hosts;
        self
    }

    /// Reserves `project_id` for one refresh. Returns `None` when a refresh
    /// of that project is already running.
    fn begin(&self, project_id: &str) -> Option<InFlight<'_>> {
        self.in_flight
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .insert(project_id.to_string())
            .then(|| InFlight {
                service: self,
                project_id: project_id.to_string(),
            })
    }

    /// Whether `project_id` may be refreshed now: its interval has passed
    /// and no refresh of it is running.
    #[must_use]
    pub fn is_due(&self, project_id: &str) -> bool {
        if self
            .in_flight
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .contains(project_id)
        {
            return false;
        }
        self.schedule
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .get(project_id)
            .is_none_or(|s| Instant::now() >= s.next_allowed)
    }

    /// The current refresh interval of `project_id`.
    #[must_use]
    pub fn interval(&self, project_id: &str) -> Duration {
        self.schedule
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .get(project_id)
            .map_or(BASE_INTERVAL, |s| s.interval)
    }

    /// Lets `project_id` be refreshed immediately (an explicit user refresh).
    /// A rate-limit back-off is kept: if the next attempt is refused again
    /// the interval keeps widening from where it was.
    pub fn force_due(&self, project_id: &str) {
        if let Some(entry) = self
            .schedule
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .get_mut(project_id)
        {
            entry.next_allowed = Instant::now();
        }
    }

    /// Hints that something just happened in `project_id` that may have
    /// changed its requests (a turn ended, the project was focused). The
    /// project becomes due once [`NUDGE_GAP`] has passed since its last
    /// attempt, unless it is backing off after a rate limit.
    pub fn nudge(&self, project_id: &str) {
        if let Some(entry) = self
            .schedule
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .get_mut(project_id)
        {
            if entry.interval == BASE_INTERVAL {
                entry.next_allowed = entry.next_allowed.min(entry.last_attempt + NUDGE_GAP);
            }
        }
    }

    /// Records the outcome of an attempt and schedules the next one.
    fn reschedule(&self, project_id: &str, rate_limited: bool) {
        let mut schedule = self.schedule.lock().unwrap_or_else(PoisonError::into_inner);
        let previous = schedule
            .get(project_id)
            .map_or(BASE_INTERVAL, |s| s.interval);
        let interval = if rate_limited {
            (previous * 2).min(MAX_INTERVAL)
        } else {
            BASE_INTERVAL
        };
        let now = Instant::now();
        schedule.insert(
            project_id.to_string(),
            Schedule {
                next_allowed: now + interval,
                interval,
                last_attempt: now,
            },
        );
    }

    /// Builds an API client for `remote` from the stored credentials.
    ///
    /// A GitLab token is only ever used against the configured GitLab
    /// instance: a remote on any other host gets no client, so the token is
    /// never sent to a host the user did not configure. Likewise the
    /// github.com token is only sent to github.com: a GitHub Enterprise
    /// Server host uses its configured `api_url` and the enterprise token
    /// ([`codemason_config::github::enterprise_env_token`]).
    #[must_use]
    pub fn source_for(&self, remote: &ProjectRemote) -> Option<RequestSource> {
        match remote.kind {
            RemoteKind::GitHub => {
                if let Some(entry) = super::github_host_entry(&remote.host, &self.github_hosts) {
                    let token = codemason_config::github::enterprise_env_token()?;
                    return Some(RequestSource::GitHub(
                        GitHubClient::with_base_url(entry.api_url.clone(), token)
                            .with_etag_cache(Arc::clone(&self.github_etags)),
                    ));
                }
                let name = remote.host.split(':').next().unwrap_or(&remote.host);
                (name.strip_prefix("www.").unwrap_or(name) == "github.com")
                    .then(codemason_tools_vcs::github::auth::load_token)
                    .flatten()
                    .map(|token| {
                        RequestSource::GitHub(
                            GitHubClient::with_token(token)
                                .with_etag_cache(Arc::clone(&self.github_etags)),
                        )
                    })
            }
            RemoteKind::GitLab => {
                let client = GitLabClient::new(self.storage.as_ref()).ok()?;
                // Compare hosts only: the instance may be served under a
                // path (`https://host/gitlab`), which the client keeps in its
                // base URL and the remote's host never contains.
                let (instance_host, _prefix) = super::split_instance_url(client.instance_url());
                (instance_host == remote.host).then_some(RequestSource::GitLab(client))
            }
        }
    }

    /// Refreshes the request counts of `project` if it is due, using the
    /// stored credentials.
    pub async fn refresh(&self, project: &Project) -> RefreshOutcome {
        let source = project.remote.as_ref().and_then(|r| self.source_for(r));
        self.refresh_with(project, source.as_ref()).await
    }

    /// Refreshes the request counts of `project` if it is due, with an
    /// explicit API client (`None` when there are no credentials).
    ///
    /// On success every live session branch of the project gets its count
    /// stored (zero when no request has that branch) and
    /// [`Event::ProjectUpdated`] is published if any stored count changed.
    /// On failure nothing stored changes.
    pub async fn refresh_with(
        &self,
        project: &Project,
        source: Option<&RequestSource>,
    ) -> RefreshOutcome {
        let Some(remote) = project.remote.as_ref() else {
            return RefreshOutcome::NoRemote;
        };
        if !self.is_due(&project.id) {
            return RefreshOutcome::NotDue;
        }
        // One refresh per project at a time: a slow fetch must not be
        // joined by the next sweep or by an explicit refresh.
        let Some(_running) = self.begin(&project.id) else {
            return RefreshOutcome::NotDue;
        };
        let branches = match self.storage.project_session_branches(&project.id) {
            Ok(branches) => branches,
            Err(e) => {
                tracing::debug!(error = %e, "could not read session branches");
                return RefreshOutcome::Failed {
                    rate_limited: false,
                };
            }
        };
        if branches.is_empty() {
            return RefreshOutcome::NoBranches;
        }
        let Some(source) = source else {
            self.reschedule(&project.id, false);
            return RefreshOutcome::NoCredentials;
        };
        match fetch_request_counts(source, remote).await {
            Ok(page) => {
                self.reschedule(&project.id, false);
                match self.store(&project.id, &branches, &page) {
                    Ok(changed) => {
                        if changed > 0 {
                            self.event_bus.publish(Event::ProjectUpdated {
                                project_id: project.id.clone(),
                            });
                        }
                        RefreshOutcome::Updated(changed)
                    }
                    Err(e) => {
                        tracing::debug!(error = %e, "could not store request counts");
                        RefreshOutcome::Failed {
                            rate_limited: false,
                        }
                    }
                }
            }
            Err(e) => {
                let rate_limited = matches!(e, FetchError::RateLimited { .. });
                tracing::debug!(project = %project.name, error = %e, "request counts not refreshed");
                self.reschedule(&project.id, rate_limited);
                RefreshOutcome::Failed { rate_limited }
            }
        }
    }

    /// Whether the PR/MR history refresh
    /// ([`PullRequestCounts::refresh_request_history`]) may run now.
    #[must_use]
    pub fn is_due_history(&self) -> bool {
        self.is_due(HISTORY_KEY)
    }

    /// Refreshes the state, title and diff size of every request still
    /// recorded as open in a live session's PR/MR history, and reads the
    /// diff size of any GitHub request (in any state) that has none yet, if
    /// due. Requests whose
    /// session has Auto-fix off, and earlier requests after a rebind, are
    /// otherwise never read again. Shares the per-project schedule (one
    /// pass per [`BASE_INTERVAL`], backing off after a rate limit) under its
    /// own key; a request with no credentials or a failed read is left as
    /// it was.
    ///
    /// # Returns
    ///
    /// The number of history rows that changed.
    pub async fn refresh_request_history(&self) -> usize {
        self.refresh_request_history_with(|remote| self.source_for(remote))
            .await
    }

    /// [`PullRequestCounts::refresh_request_history`] with an explicit API
    /// client per remote (`None` when there are no credentials).
    ///
    /// # Returns
    ///
    /// The number of history rows that changed.
    pub async fn refresh_request_history_with(
        &self,
        sources: impl Fn(&ProjectRemote) -> Option<RequestSource>,
    ) -> usize {
        if !self.is_due(HISTORY_KEY) {
            return 0;
        }
        let Some(_running) = self.begin(HISTORY_KEY) else {
            return 0;
        };
        let rows = match (
            self.storage.open_request_history(),
            self.storage.request_history_missing_stats(),
        ) {
            (Ok(mut open), Ok(missing)) => {
                // A request can be in both lists: read it once.
                for row in missing {
                    let seen = open.iter().any(|o| {
                        o.host == row.host && o.repo == row.repo && o.number == row.number
                    });
                    if !seen {
                        open.push(row);
                    }
                }
                open
            }
            (Err(e), _) | (_, Err(e)) => {
                tracing::debug!(error = %e, "could not read request history");
                self.reschedule(HISTORY_KEY, false);
                return 0;
            }
        };
        let mut changed = 0;
        let mut rate_limited = false;
        for row in &rows {
            let before = changed;
            let Some(kind) = RemoteKind::parse(&row.forge) else {
                continue;
            };
            let remote = ProjectRemote {
                kind,
                host: row.host.clone(),
                path: row.repo.clone(),
                url: String::new(),
                remote_name: String::new(),
                default_branch: None,
            };
            let Some(source) = sources(&remote) else {
                continue;
            };
            let info = match get_request(&source, &remote, row.number).await {
                Ok(info) => info,
                Err(FetchError::RateLimited { .. }) => {
                    rate_limited = true;
                    break;
                }
                Err(e) => {
                    tracing::debug!(repo = %row.repo, number = row.number, error = %e,
                        "request state not refreshed");
                    continue;
                }
            };
            match self.storage.set_request_history_state(
                &row.host,
                &row.repo,
                row.number,
                info.state.as_str(),
                &info.title,
            ) {
                Ok(n) => changed += n,
                Err(e) => tracing::debug!(error = %e, "could not store request state"),
            }
            match self.storage.set_request_base(
                &row.host,
                &row.repo,
                row.number,
                &info.target_branch,
            ) {
                Ok(n) => changed += n,
                Err(e) => tracing::debug!(error = %e, "could not store request target branch"),
            }
            if let Some(stats) = info.diff_stats {
                match self.storage.set_request_diff_stats(
                    &row.host,
                    &row.repo,
                    row.number,
                    stats.additions,
                    stats.deletions,
                ) {
                    Ok(n) => changed += n,
                    Err(e) => tracing::debug!(error = %e, "could not store request diff size"),
                }
            }
            // Why the request cannot land, so a session row can draw its
            // badge red. A read that could not see the checks reports none:
            // storing its clean default would erase the failure the row
            // already carries.
            if let Some(problem) = info.problem_to_store() {
                match self
                    .storage
                    .set_request_problems(&row.host, &row.repo, row.number, problem)
                {
                    Ok(n) => changed += n,
                    Err(e) => tracing::debug!(error = %e, "could not store request problems"),
                }
            }
            if changed > before {
                // The sidebar's cached history is stale: reload it.
                self.event_bus.publish(Event::SessionUpdated {
                    session_id: row.session_id.clone(),
                });
            }
        }
        self.reschedule(HISTORY_KEY, rate_limited);
        changed
    }

    /// Stores the fetched counts for the project's session branches.
    ///
    /// A complete result is authoritative: a branch it does not mention has
    /// no requests and is stored as zero. An incomplete result only raises
    /// what is known: a branch it mentions gets that count unless a larger
    /// one is already stored, and a branch it does not mention keeps its
    /// last known count.
    fn store(
        &self,
        project_id: &str,
        branches: &[String],
        page: &RequestCountsPage,
    ) -> Result<usize> {
        let mut changed = 0;
        for branch in branches {
            let fetched = page.counts.get(branch).copied();
            let count = if page.complete {
                fetched.unwrap_or(0)
            } else {
                let Some(fetched) = fetched else {
                    continue;
                };
                let known = self.storage.branch_pr_count(project_id, branch)?;
                fetched.max(known.unwrap_or(0))
            };
            changed += self
                .storage
                .set_branch_pr_count(project_id, branch, Some(count))?;
        }
        Ok(changed)
    }
}

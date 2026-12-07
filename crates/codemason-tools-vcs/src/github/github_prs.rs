//! GitHub pull request tools: list, get, create, merge, and review PRs, and
//! reply on / resolve a review thread.

use anyhow::{Context, Result};
use serde_json::{Value, json};

use super::helpers::{detect, make_client};
use super::{Tool, ToolContext, ToolOutput};
use crate::limits::{DEFAULT_PAGE_LIMIT, MAX_PAGE_LIMIT, NOTES_PER_PAGE};
use crate::vocab::normalize_issue_state;

// -- helpers ------------------------------------------------------------------

/// Validate the optional `method` parameter for `github_merge_pr`.
///
/// Returns the canonical static method string, defaulting to `"merge"` when the
/// parameter is absent. Any value outside `{merge, squash, rebase}` is rejected
/// so an unrecognised input can never silently perform a real merge.
pub fn parse_merge_method(value: Option<&str>) -> Result<&'static str> {
    match value {
        None | Some("merge") => Ok("merge"),
        Some("squash") => Ok("squash"),
        Some("rebase") => Ok("rebase"),
        Some(other) => {
            anyhow::bail!("Invalid merge method '{other}'. Expected one of: merge, squash, rebase.")
        }
    }
}

// -- GitHubListPrsTool ---------------------------------------------------------

/// Tool that lists pull requests in a GitHub repository.
pub struct GitHubListPrsTool;

#[async_trait::async_trait]
impl Tool for GitHubListPrsTool {
    fn name(&self) -> &'static str {
        "github_list_prs"
    }

    fn description(&self) -> &'static str {
        "List GitHub pull requests in the repository detected from the current working directory. \
         No required parameters. 'state' (enum 'open', 'closed', 'all', default 'open') filters by PR state; \
         both 'open' and GitLab's 'opened' spelling are accepted. \
         'base' (string) filters by the target (base) branch name; 'limit' (integer, default 20, max 100) caps results. \
         Requires a configured GitHub authentication and a GitHub-backed git repo. \
         Common gotcha: 'base' must exactly match the branch name in the repository; the tool returns only the most recent PRs up to 'limit'. \
         Cross-provider note: GitHub calls these 'pull requests' filtered by 'base' where GitLab calls them 'merge requests' filtered by 'target_branch'."
    }

    fn parameters_schema(&self) -> Value {
        json!({
            "type": "object",
            "additionalProperties": false,
            "properties": {
                "state": {
                    "type": "string",
                    "enum": ["open", "closed", "all"],
                    "description": "Filter by PR state (GitLab's 'opened' is also accepted)"
                },
                "base": {
                    "type": "string",
                    "description": "Filter by base branch name"
                },
                "limit": {
                    "type": "integer",
                    "description": "Max PRs to return (default 20, max 100)"
                }
            }
        })
    }

    fn permission_category(&self) -> &'static str {
        "github:read"
    }

    async fn execute(&self, input: Value, ctx: &ToolContext) -> Result<ToolOutput> {
        let (client, owner, repo) = detect(ctx)?;

        let state = normalize_issue_state(input["state"].as_str().unwrap_or("open"));
        let limit = input["limit"]
            .as_u64()
            .unwrap_or(DEFAULT_PAGE_LIMIT)
            .min(MAX_PAGE_LIMIT);

        let mut path = format!("/repos/{owner}/{repo}/pulls?state={state}&per_page={limit}");
        if let Some(base) = input["base"].as_str() {
            // FUNC-063: percent-encode the branch name - a branch containing
            // `&`, `=`, `#`, or a non-ASCII character would otherwise inject
            // extra query parameters or an invalid fragment.
            path.push_str(&format!("&base={}", crate::percent::encode_component(base)));
        }

        let prs = client.get(&path).await?;
        let arr = prs
            .as_array()
            .context("Unexpected response format from GitHub")?;

        if arr.is_empty() {
            return Ok(ToolOutput {
                content: format!("No pull requests found (state={state})."),
                metadata: None,
            });
        }

        let mut lines = Vec::with_capacity(arr.len());
        for pr in arr {
            let number = pr["number"].as_u64().unwrap_or(0);
            let title = pr["title"].as_str().unwrap_or("(no title)");
            let state = pr["state"].as_str().unwrap_or("?");
            let author = pr["user"]["login"].as_str().unwrap_or("?");
            let head = pr["head"]["ref"].as_str().unwrap_or("?");
            let base = pr["base"]["ref"].as_str().unwrap_or("?");
            lines.push(format!(
                "#{number} [{state}] {title} (by {author}, from {head} -> {base})"
            ));
        }

        Ok(ToolOutput {
            content: lines.join("\n"),
            metadata: Some(json!({"count": arr.len()})),
        })
    }
}

// -- GitHubGetPrTool -----------------------------------------------------------

/// Tool that retrieves a single GitHub pull request by number.
pub struct GitHubGetPrTool;

#[async_trait::async_trait]
impl Tool for GitHubGetPrTool {
    fn name(&self) -> &'static str {
        "github_get_pr"
    }

    fn description(&self) -> &'static str {
        "Get details of a specific GitHub pull request including title, description, state, source and base branches, review comments, and the node id of each review thread. \
         Required parameter: 'number' (integer) - the PR number. \
         Requires a configured GitHub authentication and a GitHub-backed git repo. \
         Common gotcha: 'number' is the repository-scoped PR number; the tool returns the first batch of reviews and threads, not the full diff. A thread's node id is what 'github_reply_review_thread' and 'github_resolve_review_thread' take."
    }

    fn parameters_schema(&self) -> Value {
        json!({
            "type": "object",
            "additionalProperties": false,
            "properties": {
                "number": {
                    "type": "integer",
                    "description": "PR number"
                }
            },
            "required": ["number"]
        })
    }

    fn permission_category(&self) -> &'static str {
        "github:read"
    }

    async fn execute(&self, input: Value, ctx: &ToolContext) -> Result<ToolOutput> {
        let (client, owner, repo) = detect(ctx)?;
        let number = input["number"]
            .as_u64()
            .context("Missing required 'number' parameter")?;

        let pr_path = format!("/repos/{owner}/{repo}/pulls/{number}");
        let reviews_path =
            format!("/repos/{owner}/{repo}/pulls/{number}/reviews?per_page={NOTES_PER_PAGE}");

        let (pr, reviews) = tokio::try_join!(client.get(&pr_path), client.get(&reviews_path))?;

        let title = pr["title"].as_str().unwrap_or("(no title)");
        let state = pr["state"].as_str().unwrap_or("?");
        let author = pr["user"]["login"].as_str().unwrap_or("?");
        let head = pr["head"]["ref"].as_str().unwrap_or("?");
        let base = pr["base"]["ref"].as_str().unwrap_or("?");
        let body = pr["body"].as_str().unwrap_or("*(no description)*");
        let url = pr["html_url"].as_str().unwrap_or("");

        let mut md = format!(
            "## PR #{number}: {title}\n\n\
             **State**: {state}  \n\
             **Author**: {author}  \n\
             **Branch**: {head} -> {base}  \n\
             **URL**: {url}\n\n\
             ### Description\n\n{body}\n"
        );

        if let Some(rev_arr) = reviews.as_array()
            && !rev_arr.is_empty()
        {
            md.push_str("\n### Reviews\n\n");
            for rev in rev_arr {
                let reviewer = rev["user"]["login"].as_str().unwrap_or("?");
                let rev_state = rev["state"].as_str().unwrap_or("?");
                let rev_body = rev["body"].as_str().unwrap_or("");
                if rev_body.is_empty() {
                    md.push_str(&format!("- **{reviewer}**: {rev_state}\n"));
                } else {
                    md.push_str(&format!("- **{reviewer}** ({rev_state}): {rev_body}\n"));
                }
            }
        }

        // The review threads, each with the node id its reply and resolve tools
        // take. Best effort: a request whose threads cannot be read still has a
        // title, a state and its reviews to report.
        let thread_variables = json!({"owner": owner, "name": repo, "number": number});
        match client
            .graphql(GET_PR_REVIEW_THREADS_QUERY, &thread_variables)
            .await
        {
            Ok(body) => {
                let nodes = body["data"]["repository"]["pullRequest"]["reviewThreads"]["nodes"]
                    .as_array()
                    .map_or(&[][..], Vec::as_slice);
                if let Some(section) = review_thread_section(nodes) {
                    md.push_str(&section);
                }
            }
            Err(e) => {
                tracing::debug!(
                    error = %codemason_types::sanitize::redact_secrets(&e.to_string()),
                    "github_get_pr: the review-thread list could not be read"
                );
                md.push_str(
                    "\n### Review threads\n\n\
                     The review-thread list could not be read for this request. A reply on a \
                     review thread needs that thread's node id, and this report does not carry \
                     one: retry, and do not treat an inline comment as a conversation comment.\n",
                );
            }
        }

        Ok(ToolOutput {
            content: md,
            metadata: Some(json!({"pr_number": number, "state": state})),
        })
    }
}

/// GraphQL query for a pull request's review threads, with the node id each
/// thread is replied to and resolved by.
///
/// The arguments are variables, never query-string parameters: a bodyless GET
/// answers with the introspection schema, which parses fine and yields no
/// `reviewThreads` at all.
const GET_PR_REVIEW_THREADS_QUERY: &str = "query($owner: String!, $name: String!, $number: Int!) { \
     repository(owner: $owner, name: $name) { \
         pullRequest(number: $number) { \
             reviewThreads(first: 100) { \
                 nodes { id isResolved comments(first: 20) { \
                     nodes { path line body author { login } } } } \
             } \
         } \
     } \
 }";

/// How much of a review comment's body the thread list quotes.
const REVIEW_THREAD_BODY_CHARS: usize = 160;

/// `text` folded onto one line and cut at `limit` characters.
///
/// Backticks become single quotes: a path or a body is written by whoever
/// commented, and a backtick would close the code span it is drawn in.
fn fold_and_cut(text: &str, limit: usize) -> String {
    let mut out = String::new();
    let mut written = 0usize;
    let mut spaced = false;
    for ch in text.chars() {
        if ch.is_whitespace() || ch.is_control() {
            spaced = true;
            continue;
        }
        if written >= limit {
            out.push_str("...");
            return out;
        }
        if spaced && written > 0 {
            out.push(' ');
        }
        spaced = false;
        out.push(if ch == '`' { '\'' } else { ch });
        written += 1;
    }
    out
}

/// The `Review threads` section of a pull request report, or `None` when the
/// request has no review thread.
///
/// Each row carries the thread's node id, because that is what
/// `github_reply_review_thread` and `github_resolve_review_thread` take. The
/// Auto-fix wake-up quotes the id beside the comment it woke the session for,
/// and a poll whose thread walk failed leaves it out - this report is how the
/// agent recovers it instead of answering an inline review comment on the pull
/// request conversation and leaving its thread open.
///
/// Public because it is the whole of what this tool adds to the report and is
/// pinned on its own, without a GitHub client.
pub fn review_thread_section(threads: &[Value]) -> Option<String> {
    if threads.is_empty() {
        return None;
    }
    let mut md = String::from("\n### Review threads\n\n");
    for thread in threads {
        let Some(id) = thread["id"].as_str() else {
            continue;
        };
        md.push_str(&format!(
            "- `{id}` ({})",
            if thread["isResolved"] == Value::Bool(true) {
                "resolved"
            } else {
                "unresolved"
            }
        ));
        let first = thread["comments"]["nodes"]
            .as_array()
            .and_then(|comments| comments.first());
        let Some(first) = first else {
            md.push('\n');
            continue;
        };
        let author = first["author"]["login"].as_str().unwrap_or("?");
        let path = first["path"].as_str().unwrap_or_default();
        let place = if path.is_empty() {
            String::new()
        } else {
            match first["line"].as_u64() {
                Some(line) => format!(" `{}:{line}`", fold_and_cut(path, 120)),
                None => format!(" `{}`", fold_and_cut(path, 120)),
            }
        };
        let body = fold_and_cut(
            first["body"].as_str().unwrap_or_default(),
            REVIEW_THREAD_BODY_CHARS,
        );
        if body.is_empty() {
            md.push_str(&format!("{place} @{author}\n"));
        } else {
            md.push_str(&format!("{place} @{author}: {body}\n"));
        }
    }
    Some(md)
}

// -- GitHubCreatePrTool --------------------------------------------------------

/// Tool that creates a new GitHub pull request.
pub struct GitHubCreatePrTool;

#[async_trait::async_trait]
impl Tool for GitHubCreatePrTool {
    fn name(&self) -> &'static str {
        "github_create_pr"
    }

    fn description(&self) -> &'static str {
        "Create a new GitHub pull request in the repository detected from the working directory. \
         Required parameter: 'title' (string) - the PR title. \
         Optional: 'base' (string, default 'main') is the target branch; 'head' (string, default current git branch) is the source branch; \
         'body' (string) is the PR description in markdown; 'draft' (boolean, default false) creates a draft PR. \
         Requires a configured GitHub authentication and a GitHub-backed git repo. \
         Common gotcha: the 'head' branch must already be pushed to the same remote; otherwise GitHub will reject the PR with a missing head reference error."
    }

    fn parameters_schema(&self) -> Value {
        json!({
            "type": "object",
            "additionalProperties": false,
            "properties": {
                "title": {
                    "type": "string",
                    "description": "PR title"
                },
                "body": {
                    "type": "string",
                    "description": "PR description (markdown supported)"
                },
                "base": {
                    "type": "string",
                    "description": "Base branch (default: main)"
                },
                "head": {
                    "type": "string",
                    "description": "Head branch (default: current git branch)"
                },
                "draft": {
                    "type": "boolean",
                    "description": "Create as draft PR"
                }
            },
            "required": ["title"]
        })
    }

    fn permission_category(&self) -> &'static str {
        "github:write"
    }

    async fn execute(&self, input: Value, ctx: &ToolContext) -> Result<ToolOutput> {
        let (client, owner, repo) = detect(ctx)?;

        let title = input["title"]
            .as_str()
            .context("Missing required 'title' parameter")?;

        let head = if let Some(h) = input["head"].as_str() {
            h.to_string()
        } else {
            // FUNC-050: timeout-bounded git runner off the async runtime.
            let out = crate::git::run_git_async(
                vec![
                    "rev-parse".to_string(),
                    "--abbrev-ref".to_string(),
                    "HEAD".to_string(),
                ],
                ctx.working_dir.clone(),
            )
            .await
            .context("Failed to run git rev-parse")?;
            // `git rev-parse` output arrives as a String; a non-UTF-8 branch
            // name would have failed upstream as an output-decoding error
            // before reaching us, so `.trim()` is safe without re-validation.
            out.0.trim().to_string()
        };

        let base = input["base"].as_str().unwrap_or("main");
        let draft = input["draft"].as_bool().unwrap_or(false);

        let mut body_json = json!({
            "title": title,
            "head": head,
            "base": base,
            "draft": draft,
        });
        if let Some(b) = input["body"].as_str() {
            body_json["body"] = Value::String(b.to_string());
        }

        let resp = client
            .post(&format!("/repos/{owner}/{repo}/pulls"), &body_json)
            .await?;

        let pr_number = resp["number"].as_u64().unwrap_or(0);
        let url = resp["html_url"].as_str().unwrap_or("");
        crate::binding::bind_created(
            ctx,
            codemason_storage::SessionRequest {
                session_id: String::new(),
                forge: "github".to_string(),
                host: String::new(),
                repo: format!("{owner}/{repo}"),
                number: pr_number,
                title: title.to_string(),
                web_url: url.to_string(),
                head_branch: head.clone(),
                state: "open".to_string(),
            },
        );

        Ok(ToolOutput {
            content: format!("Created PR #{pr_number}: {url}"),
            metadata: Some(json!({"pr_number": pr_number, "url": url})),
        })
    }
}

// -- GitHubMergePrTool ---------------------------------------------------------

/// Tool that merges a GitHub pull request.
pub struct GitHubMergePrTool;

#[async_trait::async_trait]
impl Tool for GitHubMergePrTool {
    fn name(&self) -> &'static str {
        "github_merge_pr"
    }

    fn description(&self) -> &'static str {
        "Merge an open GitHub pull request using the configured merge method. \
         Required parameter: 'number' (integer) - the PR number. \
         Optional: 'method' (enum 'merge', 'squash', 'rebase', default 'merge') selects the merge strategy; \
         'message' (string) provides a custom merge commit message; \
         'sha' (string) is the head commit the merge is pinned to - the API's merge precondition. \
         Requires a configured GitHub authentication and a GitHub-backed git repo. \
         Common gotcha: the PR must be mergeable and all required checks must pass; protected branches may reject merges from this tool. \
         Pass 'sha' whenever the merge is the result of a readiness check: without it the forge merges whatever the branch head is by the time the call arrives, which may be a commit nobody looked at."
    }

    fn parameters_schema(&self) -> Value {
        json!({
            "type": "object",
            "additionalProperties": false,
            "properties": {
                "number": {
                    "type": "integer",
                    "description": "PR number"
                },
                "method": {
                    "type": "string",
                    "enum": ["merge", "squash", "rebase"],
                    "description": "Merge method (default: merge)"
                },
                "message": {
                    "type": "string",
                    "description": "Optional merge commit message"
                },
                "sha": {
                    "type": "string",
                    "description": "Head commit the merge is pinned to; the forge refuses the merge if the branch has moved past it"
                }
            },
            "required": ["number"]
        })
    }

    fn permission_category(&self) -> &'static str {
        "github:write"
    }

    async fn execute(&self, input: Value, ctx: &ToolContext) -> Result<ToolOutput> {
        let (client, owner, repo) = detect(ctx)?;

        let number = input["number"]
            .as_u64()
            .context("Missing required 'number' parameter")?;
        let method = parse_merge_method(input["method"].as_str())?;

        let mut body = json!({"merge_method": method});
        if let Some(msg) = input["message"].as_str() {
            body["commit_message"] = Value::String(msg.to_string());
        }
        // The API's `sha` precondition: the merge is refused unless the branch
        // still points at the commit the caller checked, so a push that landed
        // in between is never merged unseen. Omitted, the forge merges the head.
        if let Some(sha) = input["sha"].as_str() {
            body["sha"] = Value::String(sha.to_string());
        }

        client
            .put(
                &format!("/repos/{owner}/{repo}/pulls/{number}/merge"),
                &body,
            )
            .await?;

        Ok(ToolOutput {
            content: format!("PR #{number} merged successfully (method: {method})."),
            metadata: Some(json!({"pr_number": number, "method": method})),
        })
    }
}

// -- GitHubReviewPrTool --------------------------------------------------------

/// Tool that submits a review on a GitHub pull request.
pub struct GitHubReviewPrTool;

#[async_trait::async_trait]
impl Tool for GitHubReviewPrTool {
    fn name(&self) -> &'static str {
        "github_review_pr"
    }

    fn description(&self) -> &'static str {
        "Submit a review (approve, request changes, or comment) on a GitHub pull request. \
         Required parameters: 'number' (integer) - the PR number, and 'event' (enum 'APPROVE', 'REQUEST_CHANGES', 'COMMENT') - the review action. \
         Optional: 'body' (string) is the review comment text; required when 'event' is 'COMMENT' or 'REQUEST_CHANGES'. \
         Requires a configured GitHub authentication and a GitHub-backed git repo. \
         Common gotcha: 'APPROVE' cannot include a body in the GitHub API; if you need explanatory text use 'COMMENT' separately."
    }

    fn parameters_schema(&self) -> Value {
        json!({
            "type": "object",
            "additionalProperties": false,
            "properties": {
                "number": {
                    "type": "integer",
                    "description": "PR number"
                },
                "event": {
                    "type": "string",
                    "enum": ["APPROVE", "REQUEST_CHANGES", "COMMENT"],
                    "description": "Review type"
                },
                "body": {
                    "type": "string",
                    "description": "Review comment body"
                }
            },
            "required": ["number", "event"]
        })
    }

    fn permission_category(&self) -> &'static str {
        "github:write"
    }

    async fn execute(&self, input: Value, ctx: &ToolContext) -> Result<ToolOutput> {
        let (client, owner, repo) = detect(ctx)?;

        let number = input["number"]
            .as_u64()
            .context("Missing required 'number' parameter")?;
        let event = input["event"]
            .as_str()
            .context("Missing required 'event' parameter")?;

        let mut body = json!({"event": event});
        if let Some(b) = input["body"].as_str() {
            body["body"] = Value::String(b.to_string());
        }

        let resp = client
            .post(
                &format!("/repos/{owner}/{repo}/pulls/{number}/reviews"),
                &body,
            )
            .await?;

        let review_id = resp["id"].as_u64().unwrap_or(0);

        Ok(ToolOutput {
            content: format!(
                "Review submitted on PR #{number} (event: {event}, review ID: {review_id})."
            ),
            metadata: Some(json!({"pr_number": number, "event": event, "review_id": review_id})),
        })
    }
}

// -- GitHubReplyReviewThreadTool ------------------------------------------------

/// Tool that replies inside an existing pull request review thread.
///
/// A reviewer reads the answer where they wrote the comment, which is what a
/// pull request conversation comment cannot give them: this uses GraphQL's
/// `addPullRequestReviewThreadReply`, the only API that posts into a thread
/// rather than beside it.
pub struct GitHubReplyReviewThreadTool;

#[async_trait::async_trait]
impl Tool for GitHubReplyReviewThreadTool {
    fn name(&self) -> &'static str {
        "github_reply_review_thread"
    }

    fn description(&self) -> &'static str {
        "Reply on an existing GitHub pull request review thread, so the reviewer reads the answer \
         where they wrote the comment. \
         Required parameters: 'thread_id' (string) - the review thread's node id, quoted as \
         thread_id beside a comment in an Auto-fix wake-up - and 'body' (string) - the reply, \
         markdown supported. \
         Requires a configured GitHub authentication. \
         Common gotcha: this answers inside the thread; use 'github_comment_issue' for the pull \
         request's conversation instead. Resolve the thread with 'github_resolve_review_thread' \
         once the reply is posted."
    }

    fn parameters_schema(&self) -> Value {
        json!({
            "type": "object",
            "additionalProperties": false,
            "properties": {
                "thread_id": {
                    "type": "string",
                    "description": "Review thread node id (PRRT_...)"
                },
                "body": {
                    "type": "string",
                    "description": "Reply text (markdown supported)"
                }
            },
            "required": ["thread_id", "body"]
        })
    }

    fn permission_category(&self) -> &'static str {
        "github:write"
    }

    async fn execute(&self, input: Value, _ctx: &ToolContext) -> Result<ToolOutput> {
        // The thread's node id names the thread on its own, so no repository
        // detection is needed - and a thread the caller cannot name must not be
        // guessed at from the working directory.
        // The parameters are checked before the client is built, so a malformed
        // call says what is wrong instead of asking for a credential first.
        let thread_id = input["thread_id"]
            .as_str()
            .context("Missing required 'thread_id' parameter")?;
        let body = input["body"]
            .as_str()
            .context("Missing required 'body' parameter")?;
        let client = make_client()?;

        const MUTATION: &str = "mutation($thread: ID!, $body: String!) { \
            addPullRequestReviewThreadReply(\
                input: {pullRequestReviewThreadId: $thread, body: $body}) { \
                comment { id url } } }";
        let answer = client
            .graphql(MUTATION, &json!({"thread": thread_id, "body": body}))
            .await?;

        // The response body is the verdict, not the status: a mutation that
        // returned no comment did not post one.
        let comment = &answer["data"]["addPullRequestReviewThreadReply"]["comment"];
        let Some(comment_id) = comment["id"].as_str() else {
            anyhow::bail!(
                "GitHub returned no comment for review thread {thread_id}; the reply was not posted"
            );
        };
        let url = comment["url"].as_str().unwrap_or_default();

        Ok(ToolOutput {
            content: format!("Replied on review thread {thread_id}. {url}"),
            metadata: Some(json!({"thread_id": thread_id, "comment_id": comment_id, "url": url})),
        })
    }
}

// -- GitHubResolveReviewThreadTool ----------------------------------------------

/// Tool that marks a pull request review thread resolved.
///
/// This is the follow-through of answering a review comment: an open thread is
/// what keeps a pull request with nothing else wrong from being reported ready,
/// so the agent that fixed the code also closes the conversation it answered.
pub struct GitHubResolveReviewThreadTool;

#[async_trait::async_trait]
impl Tool for GitHubResolveReviewThreadTool {
    fn name(&self) -> &'static str {
        "github_resolve_review_thread"
    }

    fn description(&self) -> &'static str {
        "Mark a GitHub pull request review thread resolved, once the comment in it has been \
         addressed and answered. \
         Required parameter: 'thread_id' (string) - the review thread's node id, quoted as \
         thread_id beside a comment in an Auto-fix wake-up. \
         Requires a configured GitHub authentication. \
         Common gotcha: a 'changes requested' review is not a thread and only its reviewer can \
         clear it; reply with 'github_comment_issue' instead of trying to resolve it."
    }

    fn parameters_schema(&self) -> Value {
        json!({
            "type": "object",
            "additionalProperties": false,
            "properties": {
                "thread_id": {
                    "type": "string",
                    "description": "Review thread node id (PRRT_...)"
                }
            },
            "required": ["thread_id"]
        })
    }

    fn permission_category(&self) -> &'static str {
        "github:write"
    }

    async fn execute(&self, input: Value, _ctx: &ToolContext) -> Result<ToolOutput> {
        // Checked before the client is built, so a malformed call says what is
        // wrong instead of asking for a credential first.
        let thread_id = input["thread_id"]
            .as_str()
            .context("Missing required 'thread_id' parameter")?;
        let client = make_client()?;

        const MUTATION: &str = "mutation($thread: ID!) { \
            resolveReviewThread(input: {threadId: $thread}) { thread { id isResolved } } }";
        let answer = client
            .graphql(MUTATION, &json!({"thread": thread_id}))
            .await?;

        // A mutation that returned no resolved thread resolved nothing.
        let thread = &answer["data"]["resolveReviewThread"]["thread"];
        if thread["isResolved"] != Value::Bool(true) {
            anyhow::bail!("GitHub did not report review thread {thread_id} as resolved");
        }

        Ok(ToolOutput {
            content: format!("Review thread {thread_id} resolved."),
            metadata: Some(json!({"thread_id": thread_id, "resolved": true})),
        })
    }
}

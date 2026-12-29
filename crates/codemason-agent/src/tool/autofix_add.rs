//! `autofix_add` - open a pull request (GitHub) or merge request (GitLab)
//! for the current branch, bind it to the session and turn Auto-fix on
//! (spec SESSIONMENU), unless `vcs.autofix.default_on` is `false`: then a new
//! request starts with Auto-fix off and `/autofix on` turns it on.
//!
//! The request merges the working tree's current branch into the branch it
//! was derived from on the `origin` remote. Git does not record that, so
//! the base is the remote branch the current commit diverged from most
//! recently (fewest commits on `HEAD` that the branch lacks), preferring the
//! remote's default branch on a tie and falling back to it; a `base`
//! parameter overrides the guess. The branch is always pushed with a plain
//! (never forced) `git push --set-upstream` before the request is opened or
//! reused: the push checks the live remote, so a branch deleted there is
//! recreated and follow-up commits reach an existing request. When the
//! branch already has an open request, that one is bound instead of opening
//! a duplicate.

use std::path::{Path, PathBuf};
use std::sync::Arc;

use anyhow::{Context, Result, bail};
use serde_json::{Value, json};

use super::{Tool, ToolContext, ToolOutput};
use crate::project::requests::{
    PullRequestCounts, RequestInfo, RequestSource, open_requests_for_branch,
};
use crate::project::{ProjectRemote, RemoteKind, detect_remote_with_hosts};

/// Tool that opens (or finds) the current branch's PR/MR and turns Auto-fix
/// on for it.
pub struct AutofixAddTool;

/// Most commit subjects listed in a generated request description.
const MAX_BODY_COMMITS: usize = 50;
/// Most remote branches weighed as the base, newest commit first. Each costs
/// one `git rev-list`, so a repository with thousands of remote branches would
/// otherwise run thousands of processes; the default branch is always weighed.
const MAX_BASE_CANDIDATES: usize = 50;
/// Most remote branches offered by [`base_choices`], newest commit first. The
/// runner reads stdout only after git exits, so an unbounded list could fill
/// the pipe.
const MAX_BASE_CHOICES: usize = 500;

/// Picks the base branch from `candidates`: `(branch, ahead)` pairs where
/// `ahead` is how many commits `HEAD` has that the branch lacks. The branch
/// with the fewest wins (the one `HEAD` diverged from most recently); a tie
/// prefers `default`, then the first name in order. Branches `HEAD` is
/// already part of (`ahead == 0`) are skipped. Falls back to `default`.
///
/// # Arguments
///
/// * `candidates` - remote branches (short names, no remote prefix) and
///   their ahead counts.
/// * `default` - the remote's default branch, if known.
#[must_use]
pub fn pick_base(candidates: &[(String, u64)], default: Option<&str>) -> Option<String> {
    candidates
        .iter()
        .filter(|(_, ahead)| *ahead > 0)
        .min_by(|(a, an), (b, bn)| {
            an.cmp(bn)
                .then_with(|| (Some(b.as_str()) == default).cmp(&(Some(a.as_str()) == default)))
                .then_with(|| a.cmp(b))
        })
        .map(|(name, _)| name.clone())
        .or_else(|| default.map(str::to_string))
}

/// Runs git in `dir`; `Some(trimmed stdout)` on success, `None` when git
/// exits non-zero.
async fn git(dir: &Path, args: &[&str]) -> Result<Option<String>> {
    let output = codemason_tools_vcs::git::run_git_output_async(
        args.iter().map(|a| (*a).to_string()).collect(),
        dir.to_path_buf(),
    )
    .await?;
    if !output.success {
        return Ok(None);
    }
    Ok(Some(
        String::from_utf8_lossy(&output.stdout).trim().to_string(),
    ))
}

/// Runs git in `dir` and fails with its (redacted) stderr when it exits
/// non-zero.
async fn git_checked(dir: &Path, args: &[&str]) -> Result<String> {
    let output = codemason_tools_vcs::git::run_git_output_async(
        args.iter().map(|a| (*a).to_string()).collect(),
        dir.to_path_buf(),
    )
    .await?;
    if !output.success {
        let stderr = String::from_utf8_lossy(&output.stderr);
        bail!(
            "git {} failed: {}",
            args.first().copied().unwrap_or_default(),
            codemason_types::sanitize::redact_secrets(stderr.trim())
        );
    }
    Ok(String::from_utf8_lossy(&output.stdout).trim().to_string())
}

/// Pushes `branch` to the remote with a plain (never forced) push, setting
/// its upstream. Git compares against the live remote, so this recreates a
/// branch deleted there and sends commits the remote lacks.
///
/// # Returns
///
/// `false` when the remote already had every commit.
///
/// # Errors
///
/// Returns an error with git's (redacted) message when the push fails, for
/// example when the remote branch has commits this one lacks.
async fn push_branch(dir: &Path, remote_name: &str, branch: &str) -> Result<bool> {
    let output = codemason_tools_vcs::git::run_git_output_async(
        vec![
            "push".to_string(),
            "--porcelain".to_string(),
            "--set-upstream".to_string(),
            remote_name.to_string(),
            // Fully qualified, so a tag of the same name cannot make the
            // refspec ambiguous.
            format!("refs/heads/{branch}:refs/heads/{branch}"),
        ],
        dir.to_path_buf(),
    )
    .await?;
    if !output.success {
        let stderr = String::from_utf8_lossy(&output.stderr);
        bail!(
            "git push failed: {}",
            codemason_types::sanitize::redact_secrets(stderr.trim())
        );
    }
    // Porcelain lines are `<flag>\t<from>:<to>\t<summary>` and are never
    // translated: `=` means the ref was already up to date.
    let stdout = String::from_utf8_lossy(&output.stdout);
    Ok(stdout
        .lines()
        .filter(|line| line.contains('\t'))
        .any(|line| !line.starts_with('=')))
}

/// Commits on `HEAD` that `reference` lacks.
async fn ahead_of(dir: &Path, reference: &str) -> Result<Option<u64>> {
    Ok(
        git(dir, &["rev-list", "--count", &format!("{reference}..HEAD")])
            .await?
            .and_then(|n| n.parse().ok()),
    )
}

/// Whether the working tree has changes that a commit would pick up (staged,
/// unstaged or untracked). `None` when git cannot be asked: the caller reports
/// that as unknown rather than as a clean tree.
///
/// `--untracked-files=normal` is passed explicitly because it is a
/// command-line flag and so beats `status.showUntrackedFiles=no`: with that
/// setting in the user's config, a bare `--porcelain` lists only tracked
/// modifications, and a checkout whose only uncommitted work is new files read
/// as clean - the report then said nothing was missing from the request when
/// those files had in fact stayed behind.
///
/// This is a reporting-only check that runs after the push, so a failure to
/// run git at all (a spawn error, a timeout, an unreadable pipe) is logged and
/// reported as unknown rather than failing the call: aborting there would
/// leave the branch pushed but the request unopened, or an existing request
/// unbound with Auto-fix off.
///
/// Public so the unknown-tree path can be pinned by a test (see
/// `tests/test_autofix_add_tool.rs`): a directory git cannot run in is the one
/// way to reach it deterministically.
pub async fn has_uncommitted_changes(dir: &Path) -> Option<bool> {
    match git(dir, &["status", "--porcelain", "--untracked-files=normal"]).await {
        Ok(output) => output.map(|out| !out.is_empty()),
        Err(e) => {
            tracing::debug!(error = %e, "autofix_add: could not read the working tree state");
            None
        }
    }
}

/// `title` as a GitLab draft title: prefixed with `Draft:` unless it already
/// carries a draft marker.
///
/// GitLab reads both `Draft:` and the older `WIP:` prefix, in any case, and
/// treats a title that already has one as a draft, so adding a second prefix
/// only spoils the title.
#[must_use]
pub fn mark_gitlab_draft(title: &str) -> String {
    let head = title.trim_start();
    let first = head
        .split(|c: char| c == ':' || c.is_whitespace())
        .next()
        .unwrap_or_default();
    // The marker form only (`Draft:`, `draft:`, `WIP:`): `Drafting the plan`
    // is ordinary prose and is prefixed.
    let already_marked = (first.eq_ignore_ascii_case("draft") || first.eq_ignore_ascii_case("wip"))
        && head[first.len()..].starts_with(':');
    if already_marked {
        title.to_string()
    } else {
        format!("Draft: {title}")
    }
}

/// The base branch for `branch`: see [`pick_base`].
///
/// Weighs the [`MAX_BASE_CANDIDATES`] remote branches with the newest
/// commits, plus the default branch, as last fetched (nothing is fetched
/// here). Refs are read by their full name: `%(refname:short)` turns
/// `refs/remotes/origin/x` into `remotes/origin/x` when a local branch is
/// also named `origin/x`, and the candidate was then silently dropped.
async fn guess_base(dir: &Path, remote: &ProjectRemote, branch: &str) -> Result<Option<String>> {
    let default = remote.default_branch.as_deref();
    let names = remote_branches(dir, &remote.remote_name, branch, MAX_BASE_CANDIDATES).await?;
    let candidates = weigh_bases(dir, &remote.remote_name, &names, default, branch).await?;
    Ok(pick_base(&candidates, default))
}

/// The `limit` branches of `remote_name` with the newest commits, as last
/// fetched, newest first and without `branch` itself.
async fn remote_branches(
    dir: &Path,
    remote_name: &str,
    branch: &str,
    limit: usize,
) -> Result<Vec<String>> {
    let namespace = format!("refs/remotes/{remote_name}/");
    let count = format!("--count={limit}");
    let refs = git(
        dir,
        &[
            "for-each-ref",
            "--sort=-committerdate",
            &count,
            "--format=%(refname)",
            &namespace,
        ],
    )
    .await?
    .unwrap_or_default();
    Ok(refs
        .lines()
        .filter_map(|full| full.trim().strip_prefix(&namespace))
        .filter(|name| *name != branch && *name != "HEAD")
        .map(str::to_string)
        .collect())
}

/// The candidates [`pick_base`] chooses from: the first [`MAX_BASE_CANDIDATES`]
/// of `names`, plus `default`, each with how far `HEAD` is ahead of it.
async fn weigh_bases(
    dir: &Path,
    remote_name: &str,
    names: &[String],
    default: Option<&str>,
    branch: &str,
) -> Result<Vec<(String, u64)>> {
    let mut weighed: Vec<&str> = names
        .iter()
        .take(MAX_BASE_CANDIDATES)
        .map(String::as_str)
        .collect();
    if let Some(default) = default
        && default != branch
        && !weighed.contains(&default)
    {
        weighed.push(default);
    }
    let mut candidates = Vec::new();
    for name in weighed {
        if let Some(ahead) = ahead_of(dir, &format!("refs/remotes/{remote_name}/{name}")).await? {
            candidates.push((name.to_string(), ahead));
        }
    }
    Ok(candidates)
}

/// The branches a request from `branch` can merge into, for a person to choose
/// from: first the one [`add_request`] would pick by itself once the session's
/// work is committed, then `default`, then the others, newest commit first (at
/// most `MAX_BASE_CHOICES`).
///
/// Uncommitted work counts as the commit it is about to become. Without that, a
/// branch with no commit of its own yet is "already part of" its parent, which
/// [`pick_base`] skips, and the default branch would be offered instead.
///
/// # Arguments
///
/// * `dir` - the checkout to read; nothing is fetched.
/// * `remote_name` - the remote whose branches are listed.
/// * `default` - the remote's default branch, if known.
/// * `branch` - the branch the request comes from, which is left out.
///
/// # Errors
///
/// Returns an error when git cannot be run.
pub async fn base_choices(
    dir: &Path,
    remote_name: &str,
    default: Option<&str>,
    branch: &str,
) -> Result<Vec<String>> {
    let names = remote_branches(dir, remote_name, branch, MAX_BASE_CHOICES).await?;
    let mut candidates = weigh_bases(dir, remote_name, &names, default, branch).await?;
    if has_uncommitted_changes(dir).await == Some(true) {
        for (_, ahead) in &mut candidates {
            *ahead += 1;
        }
    }
    let parent = pick_base(&candidates, default);
    let first = parent.into_iter().chain(default.map(str::to_string));
    let mut choices: Vec<String> = Vec::with_capacity(names.len() + 1);
    for name in first.filter(|name| name != branch) {
        if !choices.contains(&name) {
            choices.push(name);
        }
    }
    let leading = choices.len();
    for name in names {
        if !choices[..leading].contains(&name) {
            choices.push(name);
        }
    }
    Ok(choices)
}

/// What [`add_request`] did.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum AddOutcome {
    /// A new request was opened (after pushing when `pushed`).
    Opened {
        /// The request.
        info: RequestInfo,
        /// Its target branch.
        base: String,
        /// Whether the branch was pushed first.
        pushed: bool,
        /// Whether the working tree had changes that were not committed and
        /// so are not in the request (`None` when that could not be read).
        /// Reported, never committed: staging the user's work is their call.
        dirty: Option<bool>,
    },
    /// The branch already had one open request; it was bound (after
    /// pushing when `pushed`).
    Existing {
        /// The request.
        info: RequestInfo,
        /// Whether follow-up commits were pushed to it first.
        pushed: bool,
        /// Whether the working tree had changes that are not in the request
        /// (`None` when that could not be read).
        dirty: Option<bool>,
    },
}

/// Opens or finds the current branch's request on `remote`, binds it to
/// the top-level session of `ctx.session_id` and turns Auto-fix on, unless
/// `vcs.autofix.default_on` is `false` (then a request already bound keeps its
/// setting and any other one starts with Auto-fix off).
///
/// # Arguments
///
/// * `ctx` - the tool context: working directory, session and storage.
/// * `input` - the tool input (`base`, `title`, `body`, `draft`).
/// * `remote` - the working directory's `origin` remote.
/// * `source` - the API client for `remote`.
///
/// # Errors
///
/// Returns an error on a detached `HEAD`, on the remote's default branch, when
/// the branch has several open requests, when there is nothing to merge into
/// the base, or when a git or API call fails.
pub async fn add_request(
    ctx: &ToolContext,
    input: &Value,
    remote: &ProjectRemote,
    source: &RequestSource,
) -> Result<AddOutcome> {
    let storage = ctx
        .storage
        .as_ref()
        .context("Storage is not available in this session.")?;
    let dir = ctx.working_dir.as_path();
    let noun = remote.kind.noun();
    let branch = codemason_tools_vcs::git::current_branch_async(dir.to_path_buf())
        .await?
        .context("HEAD is detached; check out a branch first")?;
    codemason_tools_vcs::git::reject_option_like(&branch, "branch")?;
    // The remote's default branch is the branch requests merge *into*; a request
    // from it would merge the trunk into some other branch and, once Auto-fix is
    // on, wake this session over the whole repository's CI. This is refused for
    // an existing request exactly as it is for a new one, so it is checked
    // before the lookup: reusing (and pushing to) an open request on the trunk
    // bypassed the refusal and bound it with Auto-fix on.
    refuse_default_branch(remote, &branch)?;

    let open = open_requests_for_branch(source, remote, &branch)
        .await
        .map_err(|e| anyhow::anyhow!("could not look up open {}s: {e}", noun.long))?;
    let outcome = match open.as_slice() {
        [one] => {
            let pushed = push_branch(dir, &remote.remote_name, &branch).await?;
            AddOutcome::Existing {
                info: one.clone(),
                pushed,
                dirty: has_uncommitted_changes(dir).await,
            }
        }
        [] => open_new(dir, input, remote, source, &branch).await?,
        several => {
            let list: Vec<String> = several
                .iter()
                .map(|r| format!("{}{}", noun.sigil, r.number))
                .collect();
            bail!(
                "`{branch}` already has several open {}s ({}); bind one with /autofix bind",
                noun.long,
                list.join(", ")
            );
        }
    };
    let info = match &outcome {
        AddOutcome::Opened { info, .. } | AddOutcome::Existing { info, .. } => info,
    };
    let request = info.to_session_request(&ctx.session_id, remote);
    if autofix_default(ctx) {
        storage.bind_session_request_watched(&request)
    } else {
        storage.bind_session_request(&request, false)
    }
    .context("could not store the binding")?;
    Ok(outcome)
}

/// Whether a new request starts with Auto-fix on (`vcs.autofix.default_on`).
fn autofix_default(ctx: &ToolContext) -> bool {
    ctx.config
        .as_ref()
        .is_none_or(|c| c.vcs.autofix.default_on())
}

/// Whether Auto-fix is on for the request the calling session is bound to. The
/// request is already open when this is asked, so a failed read is logged and
/// answered with the configured default rather than failing the call.
fn autofix_is_on(ctx: &ToolContext, storage: &codemason_storage::Storage) -> bool {
    let state = storage
        .root_session_id(&ctx.session_id)
        .and_then(|root| storage.session_autofix(&root));
    match state {
        Ok(state) => state.is_some_and(|s| s.enabled),
        Err(e) => {
            tracing::warn!(error = %e, "autofix_add: could not read the Auto-fix state");
            autofix_default(ctx)
        }
    }
}

/// Refuses `branch` when it is `remote`'s default branch.
///
/// The default branch is the branch requests merge *into*; a request from it
/// would merge the trunk into some other branch and, once Auto-fix is on, wake
/// the session over the whole repository's CI. An explicit `base` does not make
/// that right, so there is no override.
///
/// # Errors
///
/// Returns the refusal, naming the branch and the way out.
fn refuse_default_branch(remote: &ProjectRemote, branch: &str) -> Result<()> {
    if remote.default_branch.as_deref() == Some(branch) {
        bail!(
            "`{branch}` is the remote's default branch; create a branch for the change first \
             (git switch -c <name>) and run autofix_add on it"
        );
    }
    Ok(())
}

/// Pushes when needed and opens the request.
async fn open_new(
    dir: &Path,
    input: &Value,
    remote: &ProjectRemote,
    source: &RequestSource,
    branch: &str,
) -> Result<AddOutcome> {
    let remote_name = remote.remote_name.as_str();
    let base = match input["base"]
        .as_str()
        .map(str::trim)
        .filter(|b| !b.is_empty())
    {
        Some(base) => base.to_string(),
        None => guess_base(dir, remote, branch)
            .await?
            .context("could not tell which branch this one came from; pass 'base'")?,
    };
    codemason_tools_vcs::git::reject_option_like(&base, "base")?;
    if base == branch {
        bail!("`{branch}` cannot be merged into itself; pass a different 'base'");
    }
    // Fully qualified: a local branch named `origin/<base>` would otherwise
    // be the one `origin/<base>` resolves to.
    let base_ref = format!("{remote_name}/{base}");
    if let Some(0) = ahead_of(dir, &format!("refs/remotes/{base_ref}")).await? {
        bail!("`{branch}` has no commits that `{base_ref}` lacks; nothing to merge");
    }

    let pushed = push_branch(dir, remote_name, branch).await?;
    // Read after the push, so it describes what the request does not contain.
    let dirty = has_uncommitted_changes(dir).await;
    let title = match input["title"]
        .as_str()
        .map(str::trim)
        .filter(|t| !t.is_empty())
    {
        Some(title) => title.to_string(),
        None => git_checked(dir, &["log", "-1", "--format=%s"]).await?,
    };
    let body = match input["body"].as_str() {
        Some(body) => body.to_string(),
        None => {
            // Bounded in git itself: the runner reads stdout only after git
            // exits, so an unbounded log could fill the pipe.
            let log = git(
                dir,
                &[
                    "log",
                    &format!("--max-count={MAX_BODY_COMMITS}"),
                    "--format=- %s",
                    &format!("{base_ref}..HEAD"),
                ],
            )
            .await?
            .unwrap_or_default();
            format!("Commits:\n\n{log}")
        }
    };
    let draft = input["draft"].as_bool().unwrap_or(false);
    let info = match source {
        RequestSource::GitHub(client) => {
            let created = client
                .post(
                    &format!("/repos/{}/pulls", remote.path),
                    &json!({
                        "title": title, "head": branch, "base": base,
                        "body": body, "draft": draft
                    }),
                )
                .await?;
            RequestInfo::from_github(&created)
        }
        RequestSource::GitLab(client) => {
            // GitLab marks a draft with the title prefix; a title the user
            // already wrote as `Draft:` (or `WIP:`) must not be prefixed a
            // second time, which would render as "Draft: Draft: ...".
            let title = if draft {
                mark_gitlab_draft(&title)
            } else {
                title
            };
            let created = client
                .post(
                    &format!(
                        "/projects/{}/merge_requests",
                        codemason_tools_vcs::percent::encode_project_path(&remote.path)
                    ),
                    &json!({
                        "source_branch": branch, "target_branch": base,
                        "title": title, "description": body
                    }),
                )
                .await?;
            RequestInfo::from_gitlab(&created)
        }
    }
    .with_context(|| {
        format!(
            "unexpected response creating the {}",
            remote.kind.noun().long
        )
    })?;
    Ok(AddOutcome::Opened {
        info,
        base,
        pushed,
        dirty,
    })
}

/// The `origin` remote of `dir`, recognising the configured GitHub
/// Enterprise hosts and GitLab instance.
async fn detect(dir: PathBuf, ctx: &ToolContext) -> Result<ProjectRemote> {
    let storage = ctx
        .storage
        .as_ref()
        .context("Storage is not available in this session.")?;
    let gitlab_host =
        codemason_tools_vcs::gitlab::auth::load_config(storage.as_ref()).map(|c| c.instance_url);
    let hosts = ctx
        .config
        .as_ref()
        .map(|c| c.vcs.github.hosts.clone())
        .unwrap_or_default();
    tokio::task::spawn_blocking(move || {
        detect_remote_with_hosts(&dir, gitlab_host.as_deref(), &hosts)
    })
    .await?
    .context("the working directory has no GitHub or GitLab `origin` remote")
}

#[async_trait::async_trait]
impl Tool for AutofixAddTool {
    fn name(&self) -> &'static str {
        "autofix_add"
    }

    fn description(&self) -> &'static str {
        "Open a pull request (GitHub) or merge request (GitLab) on the `origin` remote that \
         merges the current branch into the branch it was derived from, bind it to this \
         session and turn Auto-fix on, so the session is woken when CI fails, the branch \
         conflicts or a reviewer comments (when the user's settings turn Auto-fix off for new \
         requests, it stays off and the report says so). The base branch is the remote branch the current \
         commit diverged from most recently (else the default branch), judged from the \
         remote branches as last fetched; pass 'base' to choose it. Only committed work is \
         in the request: uncommitted changes stay local and the report says so. Refused on \
         the remote's default branch. The branch is pushed first when needed (never forced). \
         If the branch already has an open PR/MR, that one is bound instead. Optional: 'base', \
         'title' (default: last commit subject), 'body' (default: commit list), 'draft' \
         (boolean)."
    }

    fn parameters_schema(&self) -> Value {
        json!({
            "type": "object",
            "properties": {
                "base": {
                    "type": "string",
                    "description": "Target branch (default: the branch the current one was derived from)"
                },
                "title": {
                    "type": "string",
                    "description": "PR/MR title (default: the last commit's subject)"
                },
                "body": {
                    "type": "string",
                    "description": "PR/MR description in markdown (default: the list of commits)"
                },
                "draft": {
                    "type": "boolean",
                    "description": "Open as a draft (default false)"
                }
            },
            "additionalProperties": false
        })
    }

    fn permission_category(&self) -> &'static str {
        "git:write"
    }

    async fn execute(&self, input: Value, ctx: &ToolContext) -> Result<ToolOutput> {
        super::param_schema::validate_tool_input(&self.parameters_schema(), &input)?;
        let storage = ctx
            .storage
            .as_ref()
            .context("Storage is not available in this session.")?;
        let remote = detect(ctx.working_dir.clone(), ctx).await?;
        let hosts = ctx
            .config
            .as_ref()
            .map(|c| c.vcs.github.hosts.clone())
            .unwrap_or_default();
        let source = PullRequestCounts::new(Arc::clone(storage), Arc::clone(&ctx.event_bus))
            .with_github_hosts(hosts)
            .source_for(&remote)
            .with_context(|| format!("no {} credentials for {}", remote.kind, remote.host))?;
        let outcome = add_request(ctx, &input, &remote, &source).await?;
        Ok(render(remote.kind, &outcome, autofix_is_on(ctx, storage)))
    }
}

/// The tool output for `outcome` - the text the model and the CLI read.
/// `autofix` says whether Auto-fix is on for the bound request.
///
/// Public so the text can be pinned by a test: the lines about a push and
/// about uncommitted changes are the only place the caller learns what did
/// *not* reach the request (see `tests/test_autofix_add_tool.rs`).
#[must_use]
pub fn render(kind: RemoteKind, outcome: &AddOutcome, autofix: bool) -> ToolOutput {
    let (info, verb, base, pushed, dirty) = match outcome {
        AddOutcome::Opened {
            info,
            base,
            pushed,
            dirty,
        } => (info, "Opened", Some(base), *pushed, *dirty),
        AddOutcome::Existing {
            info,
            pushed,
            dirty,
        } => (info, "Found open", None, *pushed, *dirty),
    };
    let label = crate::autofix::request_label(Some(kind), info.number);
    let into = base.map(|b| format!(" into `{b}`")).unwrap_or_default();
    let push_note = if pushed {
        " Pushed the branch's new commits first."
    } else {
        ""
    };
    // The request contains the branch's commits and nothing else, so an
    // uncommitted change is silently absent from it. Say so: the agent (or the
    // person reading the report) otherwise believes the fix is in the request.
    // An unread working tree says that instead of claiming the tree is clean.
    let dirty_note = match dirty {
        Some(true) => {
            " The working tree has uncommitted changes, which are NOT in the request: commit \
             them, then run autofix_add again to push."
        }
        Some(false) => "",
        None => {
            " Could not read whether the working tree has uncommitted changes, so anything not \
             committed may be missing from the request."
        }
    };
    let autofix_note = if autofix {
        "Auto-fix on: the session is woken when CI fails, the branch conflicts or a reviewer \
         comments."
    } else {
        "Auto-fix off, as the user's settings ask for new requests; the user can turn it on \
         with /autofix on."
    };
    ToolOutput {
        content: format!(
            "{verb} {label} \"{}\": `{}`{into}. {}\n\nBound to this session with \
             {autofix_note}{push_note}{dirty_note}",
            info.title, info.source_branch, info.web_url
        ),
        metadata: Some(json!({
            "action": if base.is_some() { "opened" } else { "existing" },
            "forge": kind.as_str(),
            "number": info.number,
            "title": info.title,
            "url": info.web_url,
            "branch": info.source_branch,
            "base": base,
            "pushed": pushed,
            "uncommitted_changes": dirty,
            "autofix": if autofix { "on" } else { "off" },
        })),
    }
}

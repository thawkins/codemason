//! Pull-request review engine (spec `prreview`).
//!
//! The pure parts - diff parsing (`diff`), prompt construction and answer
//! parsing (`prompt`) and review composition (`compose`) - take strings and
//! values; the I/O (GitHub, git, model) lives in [`PrReviewer`].
//!
//! [`PrReviewer::prepare`] runs one review up to (not including) posting. It
//! reads the pull request and every page of its changed files (FR-013), picks
//! the model in effect (FR-018, FR-019), claims the review (FR-012, FR-017),
//! fetches the head and base commits into the project's repository, checks the
//! head out in a detached review worktree, runs the built-in `general` agent
//! there with the review-focused tool surface and parses its JSON answer,
//! asking the same
//! model once to restate an answer that does not parse (FR-022). The review
//! worktree is removed on every exit (FR-034), and a claimed review that ends
//! without a review to post is recorded as failed with the reason (FR-025,
//! FR-026, FR-027, NFR-002).
//!
//! [`PrReviewer::post`] posts the composed review as one `COMMENT` review on the
//! head commit that was reviewed (FR-003), posts it again with every finding in
//! the body and no inline comments when GitHub answers 422 (FR-024), discards it
//! when the feature has been turned off in the meantime (FR-028), and records and
//! announces the outcome (FR-012, FR-014). [`PrReviewer::run`] is both steps in
//! one call, announcing a refused or failed review as well (FR-014, FR-025).
//!
//! [`PrReviewer::run`]: crate::pr_review::PrReviewer::run
//! [`PrReviewer::post`]: crate::pr_review::PrReviewer::post
//! [`PrReviewer::prepare`]: crate::pr_review::PrReviewer::prepare

/// Compose the review body, inline comments and suggestion blocks.
pub mod compose;
/// Parse a GitHub `patch` value into the lines a review comment may anchor to.
pub mod diff;
/// The review prompt, the restatement prompt and the answer parser.
pub mod prompt;

pub use compose::{
    ChangedFile, ComposedReview, InlineComment, body_only_review, clean_outgoing, compose_review,
};
pub use diff::{FilePatch, PatchHunk};
pub use prompt::{
    Finding, ReviewAnswer, ReviewPrompt, Severity, build_restate_prompt, build_review_prompt,
    parse_review_answer,
};

use std::collections::HashSet;
use std::path::PathBuf;
use std::sync::{Arc, Mutex};

use codemason_storage::{PrReview, PrReviewClaimMode, PrReviewFinish, Storage};
use codemason_tools_vcs::git::{reject_option_like, run_git_output};
use codemason_tools_vcs::github::client::GitHubClient;
use codemason_tools_vcs::vcs_error::is_unprocessable;
use serde_json::Value;
use tokio::sync::Semaphore;

use crate::agent::ModelRef;
use crate::event::Event;
use crate::project::requests::RequestSource;
use crate::project::worktree::{
    create_review_worktree, default_worktree_root, remove_review_worktree,
};
use crate::project::{Project, ProjectRemote, RemoteKind};
use crate::sanitize::redact_secrets;
use crate::task::AgentManager;

/// The agent a review runs as: the built-in `general` agent.
pub const REVIEW_AGENT: &str = "general";

/// The review-relevant tool surface offered to the reviewing sub-agent.
///
/// The review runs in a temporary worktree and reports findings; it needs to
/// read code, search the repository, run git/text commands and finish with
/// its answer. Offering the whole general-agent catalogue (~157 tools) made
/// every review request far too large for smaller context windows, so the
/// review advertises only the tools it actually uses (plus the always-allowed
/// control/code-index tools the loop adds automatically).
pub const REVIEW_ALLOWED_TOOLS: &[&str] = &["read", "Glob", "Grep", "list", "Bash", "git_diff"];

/// The longest one review run may take, in seconds, before it ends as failed
/// (NFR-002).
pub const REVIEW_TIME_LIMIT_SECS: u64 = 30 * 60;

/// Files per page of GitHub's changed-files endpoint (its maximum).
const FILES_PER_PAGE: usize = 100;

/// Pages of changed files read at most: GitHub stops listing after 3000 files
/// (FR-013).
const MAX_CHANGED_FILE_PAGES: u32 = 30;

/// The stored setting holding the user's selected model; the main model of an
/// automatic review.
const SELECTED_MODEL_SETTING: &str = "selected_model";

/// One pull request to review, and what the review needs from its caller.
///
/// The caller resolves the credentials and the API client; a caller with no
/// usable client reports that itself (FR-025) and never starts a review.
#[derive(Debug)]
pub struct ReviewTarget {
    /// The project whose checkout hosts the review worktree. Its own branch and
    /// working tree are left untouched.
    pub project: Project,
    /// The project's remote. Only a GitHub remote can be reviewed (FR-025).
    pub remote: ProjectRemote,
    /// The API client for the remote. A GitLab client is refused (FR-025).
    pub source: RequestSource,
    /// Pull request number.
    pub number: u64,
    /// Session that started the review: the reviewing sub-agent's parent, and
    /// the session the outcome notice is published in (FR-014).
    pub session_id: String,
    /// The main model in `provider/model` form, used when `vcs.review.model` is
    /// not set (FR-019). `None` falls back to the stored `selected_model`
    /// setting, as an automatic review does.
    pub main_model: Option<String>,
    /// Whether this is the watcher's automatic first review or one the user
    /// asked for (FR-012, FR-017).
    pub mode: PrReviewClaimMode,
}

/// A review that has run and been composed, waiting to be posted.
///
/// The claim row is still `running`: [`PrReviewer::post`] posts the review and
/// finishes the claim with [`Storage::finish_pr_review`]. If anything goes wrong
/// before the claim is finished, the row is left for the abandoned-review rule
/// (FR-017) or completed by the caller with a failed finish.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PreparedReview {
    /// The running claim row this review holds.
    pub claim: PrReview,
    /// The composed review: summary body, inline comments and counts (T-006).
    pub review: ComposedReview,
}

/// A review that was posted to GitHub and recorded (FR-003, FR-012, FR-024).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PostedReview {
    /// The forge's id of the posted review.
    pub review_id: u64,
    /// The posted review's web URL.
    pub url: String,
    /// How many findings the review reported (FR-004).
    pub findings: usize,
    /// How many findings are in the review body rather than as inline comments:
    /// the ones outside the diff, or all of them after the 422 fallback (FR-021,
    /// FR-024).
    pub body_findings: usize,
    /// Whether GitHub refused the inline comments and the review was posted
    /// again as a body-only review (FR-024).
    pub body_only: bool,
}

/// Why a review did not end with a review to post.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ReviewFailure {
    /// The review was not started and nothing was recorded: the target cannot
    /// be reviewed (FR-025) or another review of it holds the claim (FR-012,
    /// FR-017).
    NotStarted {
        /// Why the review was refused.
        reason: String,
    },
    /// The review was claimed and ended without a review to post. The claim
    /// row is recorded as failed with `reason` (FR-022, FR-026, FR-027,
    /// NFR-002).
    Failed {
        /// Why the review failed.
        reason: String,
    },
}

impl ReviewFailure {
    /// The human-readable reason, suitable for a notice or a stored detail.
    #[must_use]
    pub fn reason(&self) -> &str {
        match self {
            Self::NotStarted { reason } | Self::Failed { reason } => reason,
        }
    }
}

impl std::fmt::Display for ReviewFailure {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(self.reason())
    }
}

impl std::error::Error for ReviewFailure {}

/// Runs pull-request reviews: the only part of the review engine that does I/O
/// (GitHub, git and the reviewing agent).
///
/// One instance is shared as an `Arc` by `/review` and the Auto-fix watcher.
/// The one-permit [`Semaphore`] inside it makes at most one review run at a
/// time in the process (NFR-002), and a claim made before the permit is taken
/// makes a second review of the same pull request refuse while the first is
/// running (FR-017).
pub struct PrReviewer {
    storage: Arc<Storage>,
    agent_manager: Arc<AgentManager>,
    worktree_root: Option<PathBuf>,
    time_limit_secs: u64,
    permits: Semaphore,
    /// The review worktrees this engine is holding right now: a path is here
    /// from the moment a review creates it until its guard removes it (FR-034).
    /// The Cleanup dialog asks so it never lists or deletes one under a running
    /// review.
    active_worktrees: Arc<Mutex<HashSet<PathBuf>>>,
}

impl std::fmt::Debug for PrReviewer {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("PrReviewer")
            .field("time_limit_secs", &self.time_limit_secs)
            .finish_non_exhaustive()
    }
}

impl PrReviewer {
    /// Creates a reviewer over `storage` that runs its reviewing agent through
    /// `agent_manager` (which supplies the provider registry, config and event
    /// bus through its processor).
    ///
    /// Review worktrees are created under
    /// [`default_worktree_root`]
    /// unless [`PrReviewer::with_worktree_root`] overrides it, and a review run
    /// is bounded by [`REVIEW_TIME_LIMIT_SECS`] unless
    /// [`PrReviewer::with_time_limit_secs`] overrides it.
    #[must_use]
    pub fn new(storage: Arc<Storage>, agent_manager: Arc<AgentManager>) -> Self {
        Self {
            storage,
            agent_manager,
            worktree_root: None,
            time_limit_secs: REVIEW_TIME_LIMIT_SECS,
            permits: Semaphore::new(1),
            active_worktrees: Arc::new(Mutex::new(HashSet::new())),
        }
    }

    /// The review worktrees this engine is holding right now (spec `prreview`
    /// FR-013, FR-034): each exists from the moment its review creates it until
    /// the review's guard removes it.
    #[must_use]
    pub fn active_worktrees(&self) -> Vec<PathBuf> {
        self.active_worktrees
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .iter()
            .cloned()
            .collect()
    }

    /// Sets the directory review worktrees are created under, overriding
    /// [`default_worktree_root`].
    #[must_use]
    pub fn with_worktree_root(mut self, root: PathBuf) -> Self {
        self.worktree_root = Some(root);
        self
    }

    /// Sets the bound, in seconds, on one review run (NFR-002).
    #[must_use]
    pub fn with_time_limit_secs(mut self, secs: u64) -> Self {
        self.time_limit_secs = secs;
        self
    }

    /// Runs one review up to (not including) posting: claims the review, checks
    /// the change out in a temporary worktree, runs the reviewing agent with
    /// the review-focused tool surface on the model in effect, parses its answer
    /// and composes the review.
    ///
    /// The settings under `vcs.review` are read here, as the review starts, so
    /// the model chosen by `/review model` applies to the next review without a
    /// restart (FR-018, FR-019). The pull request is read and its changed files
    /// paged through before the claim is made (FR-013); a pull request that is a
    /// GitLab merge request, is not open, cannot be read or cannot be checked
    /// out is refused with that reason and nothing is claimed (FR-025). A
    /// provider that is not registered or has no usable key ends the review as
    /// failed without running it on another provider (FR-026).
    ///
    /// The reviewing agent is the built-in `general` agent started through
    /// `AgentManager::spawn_sync_with_allowed_tools` with the starting session
    /// as parent, the review worktree as working directory, the model passed
    /// explicitly and
    /// [`REVIEW_TIME_LIMIT_SECS`] as its bound (FR-005, NFR-002). Its answer is
    /// parsed as JSON; when that fails, the same model is asked once through
    /// [`send_one_shot`](crate::one_shot::send_one_shot) to restate it, and a
    /// second failure ends the review as failed without posting (FR-022).
    ///
    /// Every exit removes the review worktree, discarding any change left in it
    /// (FR-034). Every exit after the claim finishes the claim as failed,
    /// except success: on success the claim stays `running` for the caller to
    /// finish once the review is posted.
    ///
    /// # Arguments
    ///
    /// * `target` - the pull request to review and the caller's context.
    ///
    /// # Returns
    ///
    /// The composed review and its running claim, ready for the caller to post.
    ///
    /// # Errors
    ///
    /// Returns [`ReviewFailure::NotStarted`] when nothing was claimed (the
    /// target cannot be reviewed or another review holds it), and
    /// [`ReviewFailure::Failed`] when the claimed review failed (with the
    /// reason, and the claim recorded as failed).
    pub async fn prepare(&self, target: &ReviewTarget) -> Result<PreparedReview, ReviewFailure> {
        let processor = self.agent_manager.processor();

        // FR-025: only a GitHub pull request can be reviewed.
        let client = match &target.source {
            RequestSource::GitHub(client) => client,
            RequestSource::GitLab(_) => {
                return Err(not_started(format!(
                    "merge request !{} is a GitLab request; /review reviews GitHub pull requests \
                     only",
                    target.number
                )));
            }
        };
        if target.remote.kind != RemoteKind::GitHub {
            return Err(not_started(format!(
                "{} is not on GitHub; /review reviews GitHub pull requests only",
                target.remote.path
            )));
        }

        // FR-013: the pull request, and every page of its changed files.
        let pull = read_pull_request(client, &target.remote, target.number).await?;

        // FR-018, FR-019: the model in effect, read from `vcs.review` as the
        // review starts.
        let config = processor.load_config_cached();
        let resolved_model =
            resolve_review_model(&config, target.main_model.as_deref(), &self.storage);
        let model_label = resolved_model
            .as_ref()
            .map_or_else(|_| "(no model)".to_string(), model_label);

        // FR-012, FR-017: the claim is one storage write, made before the
        // permit is taken so a second review of the same pull request sees the
        // running row and is refused instead of queued behind the first.
        let mut claim_guard = match self.storage.claim_pr_review(
            &target.remote.host,
            &target.remote.path,
            target.number,
            &pull.head_sha,
            &model_label,
            target.mode,
        ) {
            Ok(Some(claim)) => ClaimGuard::new(Arc::clone(&self.storage), claim),
            Ok(None) => return Err(not_started(claim_refusal(target.mode, target.number))),
            Err(e) => {
                return Err(not_started(format!(
                    "could not record the review of pull request #{}: {e}",
                    target.number
                )));
            }
        };

        // FR-026: the provider in effect must be registered and have a usable
        // key; the review is never run on another provider.
        let model = match resolved_model {
            Ok(model) => model,
            Err(reason) => return Err(claim_guard.fail(reason)),
        };
        if processor
            .provider_registry
            .get(&model.provider_id)
            .is_none()
        {
            return Err(claim_guard.fail(format!(
                "the reviewing provider '{}' is not registered; the review was not run on another \
                 provider",
                model.provider_id
            )));
        }
        if let Err(e) = processor.resolve_api_key(&model.provider_id).await {
            return Err(claim_guard.fail(format!(
                "the reviewing provider '{}' has no usable key: {e}",
                model.provider_id
            )));
        }

        // NFR-002: one review runs at a time in this process.
        let _permit = match self.permits.acquire().await {
            Ok(permit) => permit,
            Err(e) => return Err(claim_guard.fail(format!("the review queue is closed: {e}"))),
        };
        // FR-017: the abandonment window runs from the moment the review can
        // work, not from the moment it was claimed and queued behind another
        // review (NFR-002), so a review that waited its turn is never taken for
        // one whose process died.
        match self.storage.start_pr_review(&mut claim_guard.claim) {
            Ok(true) => {}
            Ok(false) => {
                return Err(
                    claim_guard.fail("the review is no longer recorded as running".to_string())
                );
            }
            Err(e) => {
                return Err(claim_guard.fail(format!("could not record the review's start: {e}")));
            }
        }

        let root = match self.worktree_root.clone().or_else(default_worktree_root) {
            Some(root) => root,
            None => {
                return Err(claim_guard
                    .fail("no data directory to create the review worktree in".to_string()));
            }
        };

        // FR-013: fetch the head and base commits, then check the head out.
        if let Err(reason) = fetch_review_commits(
            &target.project,
            &target.remote,
            target.number,
            &pull.head_sha,
            &pull.base_sha,
            &pull.base_ref,
        ) {
            return Err(claim_guard.fail(reason));
        }

        let mut worktree = WorktreeGuard::new(&target.project, Arc::clone(&self.active_worktrees));
        let worktree_path =
            match create_review_worktree(&target.project, target.number, &pull.head_sha, &root) {
                Ok(path) => path,
                Err(e) => return Err(claim_guard.fail(e.to_string())),
            };
        worktree.arm(worktree_path.clone());

        // FR-020: AGENTS.md is loaded by the agent from its working directory
        // (the head commit); the prompt names `.github/copilot-instructions.md`
        // when the head commit carries one.
        let has_copilot_instructions = worktree_path
            .join(".github")
            .join("copilot-instructions.md")
            .is_file();
        let changed_names: Vec<String> = pull
            .changed_files
            .iter()
            .map(|file| file.path.clone())
            .collect();
        let prompt = build_review_prompt(&ReviewPrompt {
            number: target.number,
            title: &pull.title,
            description: &pull.description,
            base_sha: &pull.base_sha,
            head_sha: &pull.head_sha,
            changed_files: &changed_names,
            has_copilot_instructions,
        });

        // FR-005, NFR-002: the built-in `general` agent, in the review
        // worktree, on the model in effect, bounded to 30 minutes. The
        // review-relevant allowlist keeps the request within smaller context
        // windows (the full ~157-tool surface is far larger than a 32k model).
        let response = self
            .agent_manager
            .spawn_sync_with_allowed_tools(
                &target.session_id,
                REVIEW_AGENT,
                &prompt,
                Some(&model_label),
                &worktree_path,
                Some(self.time_limit_secs),
                Some(REVIEW_ALLOWED_TOOLS),
                |_| {},
            )
            .await;

        // FR-034: the agent has finished, so the worktree is no longer needed;
        // discard it before parsing or posting, whatever comes next.
        worktree.remove_now();

        let answer_text = match response {
            // It may still parse, but it can lack findings.
            Ok(result) if result.entry.report_status == crate::task::ReportStatus::Truncated => {
                return Err(
                    claim_guard.fail("the answer of the reviewing agent was cut off".to_string())
                );
            }
            Ok(result) if result.entry.status == crate::task::TaskStatus::Completed => {
                result.response
            }
            Ok(result) => {
                return Err(claim_guard.fail(format!(
                    "the reviewing agent did not finish (status: {})",
                    result.entry.status
                )));
            }
            Err(e) => return Err(claim_guard.fail(format!("the reviewing agent failed: {e}"))),
        };
        if answer_text.trim().is_empty() {
            return Err(
                claim_guard.fail("the reviewing agent returned an empty answer".to_string())
            );
        }

        // FR-022: parse the answer; on a parse error ask the same model once to
        // restate it, then fail without posting.
        let answer = match parse_review_answer(&answer_text) {
            Ok(answer) => answer,
            Err(first_error) => {
                match self
                    .restate_answer(&model, &answer_text, &first_error)
                    .await
                {
                    Ok(answer) => answer,
                    Err(reason) => return Err(claim_guard.fail(reason)),
                }
            }
        };

        // T-006: compose the review; `post` posts it and finishes the claim.
        let review = compose_review(&answer, &pull.changed_files, &model_label, &pull.head_sha);
        let claim = claim_guard.into_claim();
        Ok(PreparedReview { claim, review })
    }

    /// Runs one review end to end: prepares it ([`PrReviewer::prepare`]), posts
    /// it ([`PrReviewer::post`]), records the outcome and announces it (FR-003,
    /// FR-012, FR-014, FR-024, FR-028).
    ///
    /// Every outcome, a refusal to start included, publishes one
    /// [`Event::AgentNotice`] in the session that started the review: the
    /// finding count and review URL when the review posted, the reason when it
    /// did not (FR-014, FR-025). A review that failed after it was claimed names
    /// `/review <number>` as the way to try again (FR-027).
    ///
    /// # Arguments
    ///
    /// * `target` - the pull request to review and the caller's context.
    ///
    /// # Returns
    ///
    /// The posted and recorded review.
    ///
    /// # Errors
    ///
    /// Returns the [`ReviewFailure`] the review ended with; the notice carrying
    /// its reason has already been published.
    pub async fn run(&self, target: &ReviewTarget) -> Result<PostedReview, ReviewFailure> {
        match self.prepare(target).await {
            Ok(prepared) => self.post(target, prepared).await,
            Err(failure) => {
                self.announce(target, &unposted_notice(target, &failure));
                Err(failure)
            }
        }
    }

    /// Posts the composed review, records it and announces the outcome in the
    /// session that started the review (FR-003, FR-012, FR-014, FR-024, FR-028).
    ///
    /// `vcs.review` is read again here, just before the review is posted: when
    /// the feature has been turned off while the review ran, the review is
    /// discarded, nothing is posted and the claim is recorded as failed
    /// (FR-028). Otherwise it is posted as one `COMMENT` review on the head
    /// commit the review read (FR-003). When GitHub answers 422 the review is
    /// posted once more with every finding in the body and no inline comments
    /// (FR-024). Any other error ends the review as failed and is not retried:
    /// after a lost connection the first post may have succeeded, so a retry
    /// could post the review twice.
    ///
    /// The claim is finished with [`Storage::finish_pr_review`] either way: as
    /// posted with the forge's review id and the finding counts, which is how
    /// Auto-fix recognises the review (FR-029), or as failed with the redacted
    /// reason (NFR-003). A failure to record a posted review is logged and does
    /// not turn the posted review into a failure.
    ///
    /// # Arguments
    ///
    /// * `target` - the pull request the review is of and the caller's context.
    /// * `prepared` - the composed review and its running claim.
    ///
    /// # Returns
    ///
    /// The posted and recorded review.
    ///
    /// # Errors
    ///
    /// Returns [`ReviewFailure::Failed`] when the review was discarded or could
    /// not be posted; the claim has been recorded as failed and the notice
    /// published before returning.
    pub async fn post(
        &self,
        target: &ReviewTarget,
        prepared: PreparedReview,
    ) -> Result<PostedReview, ReviewFailure> {
        let PreparedReview { claim, review } = prepared;
        let client = match &target.source {
            RequestSource::GitHub(client) => client,
            RequestSource::GitLab(_) => {
                return Err(self.fail_post(
                    target,
                    &claim,
                    "a GitLab merge request cannot be reviewed".to_string(),
                ));
            }
        };

        // FR-028: the feature may have been turned off while the review ran.
        if !self
            .agent_manager
            .processor()
            .load_config_cached()
            .vcs
            .review
            .enabled()
        {
            let reason =
                "`vcs.review.enabled` was turned off before the review was posted".to_string();
            self.record_failed(&claim, &reason);
            self.announce(
                target,
                &format!("{}: review discarded - {reason}", request_label(target)),
            );
            return Err(ReviewFailure::Failed { reason });
        }

        let path = format!(
            "/repos/{}/pulls/{}/reviews",
            target.remote.path, target.number
        );
        let response = match client.post(&path, &review.to_json()).await {
            Ok(response) => response,
            Err(e) if is_unprocessable(&e) => {
                // FR-024: GitHub refused an inline comment, so the review is
                // posted once more with every finding in the body and none
                // anchored.
                let fallback = body_only_review(&review);
                return match client.post(&path, &fallback.to_json()).await {
                    Ok(response) => self.finish_posted(target, &claim, &fallback, &response, true),
                    Err(second) => Err(self.fail_post(
                        target,
                        &claim,
                        format!("GitHub rejected the review and its body-only fallback: {second}"),
                    )),
                };
            }
            Err(e) => {
                return Err(self.fail_post(
                    target,
                    &claim,
                    format!("could not post the review: {e}"),
                ));
            }
        };
        self.finish_posted(target, &claim, &review, &response, false)
    }

    /// Records a posted review and announces it (FR-012, FR-014, FR-029).
    fn finish_posted(
        &self,
        target: &ReviewTarget,
        claim: &PrReview,
        review: &ComposedReview,
        response: &Value,
        body_only: bool,
    ) -> Result<PostedReview, ReviewFailure> {
        let Some(review_id) = response["id"].as_u64() else {
            return Err(self.fail_post(
                target,
                claim,
                "GitHub answered the review post without a review id".to_string(),
            ));
        };
        let url = review_url(response, target, review_id);
        let finish = PrReviewFinish::Posted {
            review_id,
            findings: u32::try_from(review.findings).unwrap_or(u32::MAX),
            body_findings: u32::try_from(review.body_findings).unwrap_or(u32::MAX),
            detail: redact_secrets(&url),
        };
        match self.storage.finish_pr_review(claim, finish) {
            Ok(true) => {}
            Ok(false) => tracing::warn!(
                review_id,
                "the review row was no longer running; the posted review was not recorded"
            ),
            Err(e) => tracing::warn!(
                review_id,
                error = %e,
                "could not record a posted pull request review"
            ),
        }
        let posted = PostedReview {
            review_id,
            url,
            findings: review.findings,
            body_findings: review.body_findings,
            body_only,
        };
        self.announce(target, &posted_notice(target, &posted));
        Ok(posted)
    }

    /// Records the claim as failed with `reason` and announces the failure
    /// (FR-012, FR-014, FR-027, NFR-003).
    fn fail_post(&self, target: &ReviewTarget, claim: &PrReview, reason: String) -> ReviewFailure {
        let reason = redact_secrets(&reason);
        self.record_failed(claim, &reason);
        self.announce(
            target,
            &unposted_notice(
                target,
                &ReviewFailure::Failed {
                    reason: reason.clone(),
                },
            ),
        );
        ReviewFailure::Failed { reason }
    }

    /// Finishes the running claim `claim` as failed with `reason` (FR-012,
    /// FR-027).
    ///
    /// A row that is no longer running - already finished or marked abandoned
    /// by another `/review` - is left as it is.
    fn record_failed(&self, claim: &PrReview, reason: &str) {
        let finish = PrReviewFinish::Failed {
            detail: redact_secrets(reason),
        };
        match self.storage.finish_pr_review(claim, finish) {
            Ok(true) => {}
            Ok(false) => {
                tracing::warn!(
                    "the review row was no longer running; its failure was not recorded"
                );
            }
            Err(e) => tracing::warn!(error = %e, "could not record a failed pull request review"),
        }
    }

    /// Publishes `message` as a notice in the session that started the review
    /// (FR-014).
    fn announce(&self, target: &ReviewTarget, message: &str) {
        self.agent_manager
            .processor()
            .event_bus
            .publish(Event::AgentNotice {
                session_id: target.session_id.clone(),
                message: message.to_string(),
            });
    }

    /// Asks the same model once to restate an answer that did not parse
    /// (FR-022).
    ///
    /// The request is one [`send_one_shot`](crate::one_shot::send_one_shot)
    /// call carrying the first answer, the parse error and the required JSON
    /// shape; the review itself is not run again.
    async fn restate_answer(
        &self,
        model: &ModelRef,
        first_answer: &str,
        parse_error: &str,
    ) -> Result<ReviewAnswer, String> {
        let processor = self.agent_manager.processor();
        let prompt = build_restate_prompt(first_answer, parse_error);
        let restated = crate::send_one_shot(
            Arc::clone(&processor.provider_registry),
            Some(Arc::clone(&self.storage)),
            model.clone(),
            Some(
                "You convert a pull-request review into the required JSON object. Reply with \
                 ONLY one JSON object and nothing else: no prose, no code fences, no \
                 explanation. Preserve every finding from the previous answer; if it reported \
                 none, use an empty findings array."
                    .to_string(),
            ),
            prompt,
            None,
        )
        .await
        .map_err(|e| format!("the reviewing model could not restate its answer: {e}"))?;
        parse_review_answer(&restated).map_err(|second_error| {
            format!(
                "the reviewing agent's answer did not parse ({parse_error}), and the restated \
                 answer did not parse either: {second_error}"
            )
        })
    }
}

/// A pull request read from GitHub, with the facts a review prompt needs.
struct PullRequest {
    title: String,
    description: String,
    base_sha: String,
    base_ref: String,
    head_sha: String,
    changed_files: Vec<ChangedFile>,
}

/// Builds a refusal that starts no review and records nothing (FR-025).
fn not_started(reason: impl Into<String>) -> ReviewFailure {
    ReviewFailure::NotStarted {
        reason: reason.into(),
    }
}

/// Why the claim `mode` for `number` was refused.
fn claim_refusal(mode: PrReviewClaimMode, number: u64) -> String {
    match mode {
        PrReviewClaimMode::OnDemand => {
            format!("a review of pull request #{number} is already running")
        }
        PrReviewClaimMode::Automatic => {
            format!("pull request #{number} already has a recorded review")
        }
    }
}

/// How notices name the request a review is of: `PR #7 (acme/app)` on GitHub,
/// `MR !7 (acme/app)` on GitLab.
fn request_label(target: &ReviewTarget) -> String {
    let noun = target.remote.kind.noun();
    format!(
        "{} {}{} ({})",
        noun.short, noun.sigil, target.number, target.remote.path
    )
}

/// The phrase between the request a review notice names and its outcome
/// (`posted`, `not started`, `failed`).
const REVIEW_NOTICE_MARKER: &str = ": review ";

/// Whether `message` is a review outcome notice, in the form `posted_notice`
/// and `unposted_notice` build it (FR-014).
pub fn is_review_notice(message: &str) -> bool {
    let Some((_, outcome)) = message.rsplit_once(REVIEW_NOTICE_MARKER) else {
        return false;
    };
    outcome.starts_with("posted - ")
        || outcome.starts_with("not started - ")
        || outcome.starts_with("failed - ")
}

/// The notice a posted review publishes in the session that started it: the
/// finding count and the review URL (FR-014).
fn posted_notice(target: &ReviewTarget, posted: &PostedReview) -> String {
    let findings = match posted.findings {
        0 => "no findings".to_string(),
        1 => "1 finding".to_string(),
        n => format!("{n} findings"),
    };
    let fallback = if posted.body_only {
        " (GitHub rejected the inline comments; every finding is in the review body)"
    } else {
        ""
    };
    format!(
        "{}{REVIEW_NOTICE_MARKER}posted - {findings}{fallback} - {}",
        request_label(target),
        posted.url
    )
}

/// The notice for a review that ended without a review to post: the reason for
/// failure, naming `/review <number>` as the way to try again once the review
/// was claimed (FR-014, FR-025, FR-027).
fn unposted_notice(target: &ReviewTarget, failure: &ReviewFailure) -> String {
    match failure {
        ReviewFailure::NotStarted { reason } => format!(
            "{}{REVIEW_NOTICE_MARKER}not started - {}",
            request_label(target),
            redact_secrets(reason)
        ),
        ReviewFailure::Failed { reason } => format!(
            "{}{REVIEW_NOTICE_MARKER}failed - {}. Run `/review {}` to try again.",
            request_label(target),
            redact_secrets(reason),
            target.number
        ),
    }
}

/// The web URL of a posted review: the `html_url` GitHub answered with, or the
/// pull request's review anchor built from the remote when it sent none.
fn review_url(response: &Value, target: &ReviewTarget, review_id: u64) -> String {
    if let Some(url) = response["html_url"].as_str().filter(|url| !url.is_empty()) {
        return url.to_string();
    }
    format!(
        "https://{}/{}/pull/{}#pullrequestreview-{review_id}",
        target.remote.host, target.remote.path, target.number
    )
}

/// The `provider/model` text the claim row and the review body record.
fn model_label(model: &ModelRef) -> String {
    format!("{}/{}", model.provider_id, model.model_id)
}

/// The model the review runs on: `vcs.review.model` when set (FR-018),
/// otherwise the main model (FR-019).
///
/// `main_model` is the caller's main model in `provider/model` form. When it is
/// `None` the stored `selected_model` setting is used, which is the main model
/// of an automatic review.
fn resolve_review_model(
    config: &codemason_config::Config,
    main_model: Option<&str>,
    storage: &Storage,
) -> Result<ModelRef, String> {
    if let Some(chosen) = &config.vcs.review.model {
        return Ok(ModelRef {
            provider_id: chosen.provider_id.clone(),
            model_id: chosen.model_id.clone(),
        });
    }
    if let Some(main) = main_model.map(str::trim).filter(|main| !main.is_empty()) {
        return ModelRef::parse_strict(main)
            .ok_or_else(|| format!("the main model '{main}' is not in <provider>/<model> form"));
    }
    let stored = match storage.get_setting(SELECTED_MODEL_SETTING) {
        Ok(setting) => setting.unwrap_or_default(),
        Err(e) => {
            tracing::debug!(error = %e, "could not read the selected model setting");
            String::new()
        }
    };
    ModelRef::parse_strict(&stored).ok_or_else(|| {
        "no model is selected for the review: choose one with `/review model <provider>/<model>`"
            .to_string()
    })
}

/// Reads pull request `number` of `remote` and every page of its changed files
/// (FR-013).
///
/// # Errors
///
/// Returns [`ReviewFailure::NotStarted`] with the reason when the pull request
/// cannot be read, is not open (or is merged), or a changed-files page is
/// malformed (FR-025).
async fn read_pull_request(
    client: &GitHubClient,
    remote: &ProjectRemote,
    number: u64,
) -> Result<PullRequest, ReviewFailure> {
    let path = format!("/repos/{}/pulls/{number}", remote.path);
    let body = client.get(&path).await.map_err(|e| {
        not_started(format!(
            "could not read pull request #{number} of {}: {e}",
            remote.path
        ))
    })?;
    let state = body["state"].as_str().unwrap_or("unknown");
    let merged = body["merged"].as_bool().unwrap_or(false);
    if merged {
        return Err(not_started(format!(
            "pull request #{number} of {} is already merged",
            remote.path
        )));
    }
    if state != "open" {
        return Err(not_started(format!(
            "pull request #{number} of {} is not open (state: {state})",
            remote.path
        )));
    }
    let head_sha = required_sha(&body, "head", number)?;
    let base_sha = required_sha(&body, "base", number)?;
    let title = body["title"].as_str().unwrap_or_default().to_string();
    let description = body["body"].as_str().unwrap_or_default().to_string();
    let base_ref = body["base"]["ref"].as_str().unwrap_or_default().to_string();
    let changed_files = read_changed_files(client, remote, number).await?;
    Ok(PullRequest {
        title,
        description,
        base_sha,
        base_ref,
        head_sha,
        changed_files,
    })
}

/// The `sha` of the pull request's `side` (`head` or `base`) commit.
fn required_sha(body: &Value, side: &str, number: u64) -> Result<String, ReviewFailure> {
    body[side]["sha"]
        .as_str()
        .filter(|sha| !sha.is_empty())
        .map(str::to_string)
        .ok_or_else(|| {
            not_started(format!(
                "pull request #{number} did not report its {side} commit"
            ))
        })
}

/// Reads every page of the pull request's changed files (FR-013).
///
/// GitHub lists at most 3000 files and a page holds at most [`FILES_PER_PAGE`];
/// reading stops at the first short page or at [`MAX_CHANGED_FILE_PAGES`]. A
/// file without a `filename` or a page that is not a list is an error rather
/// than a skipped file: a silently dropped file could be the one carrying a
/// finding.
async fn read_changed_files(
    client: &GitHubClient,
    remote: &ProjectRemote,
    number: u64,
) -> Result<Vec<ChangedFile>, ReviewFailure> {
    let mut files = Vec::new();
    for page in 1..=MAX_CHANGED_FILE_PAGES {
        let path = format!(
            "/repos/{}/pulls/{number}/files?per_page={FILES_PER_PAGE}&page={page}",
            remote.path
        );
        let body = client.get(&path).await.map_err(|e| {
            not_started(format!(
                "could not read the changed files of pull request #{number} of {}: {e}",
                remote.path
            ))
        })?;
        let items = body.as_array().ok_or_else(|| {
            not_started(format!(
                "changed-files page {page} of pull request #{number} is not a list"
            ))
        })?;
        for item in items {
            let filename = item["filename"]
                .as_str()
                .filter(|name| !name.is_empty())
                .ok_or_else(|| {
                    not_started(format!(
                        "changed-files page {page} of pull request #{number} has an entry with no \
                         filename"
                    ))
                })?;
            let patch = item["patch"].as_str().unwrap_or_default().to_string();
            files.push(ChangedFile {
                path: filename.to_string(),
                patch,
            });
        }
        if items.len() < FILES_PER_PAGE {
            break;
        }
    }
    Ok(files)
}

/// Fetches the pull request's head and base commits into the project's
/// repository (FR-013).
///
/// The head is fetched as `pull/{number}/head`, which also works for a
/// pull request from a fork; when the fetched ref no longer names the commit
/// the API reported, the commit itself is fetched. The base commit is usually
/// already in the project's repository; when it is not (a shallow clone), the
/// base branch is fetched, then the commit itself.
fn fetch_review_commits(
    project: &Project,
    remote: &ProjectRemote,
    number: u64,
    head_sha: &str,
    base_sha: &str,
    base_ref: &str,
) -> Result<(), String> {
    let head_ref = format!("pull/{number}/head");
    fetch_ref(project, remote, &head_ref).map_err(|e| {
        format!(
            "could not fetch pull request #{number} from remote '{}': {e}",
            remote.remote_name
        )
    })?;
    if !commit_present(project, head_sha) {
        if let Err(e) = fetch_ref(project, remote, head_sha) {
            return Err(format!(
                "head commit {} of pull request #{number} is not available to fetch: {e}",
                short_sha(head_sha)
            ));
        }
        if !commit_present(project, head_sha) {
            return Err(format!(
                "head commit {} of pull request #{number} is not available to fetch",
                short_sha(head_sha)
            ));
        }
    }
    if !commit_present(project, base_sha) {
        if !base_ref.is_empty() {
            if let Err(e) = fetch_ref(project, remote, base_ref) {
                tracing::debug!(
                    error = %e,
                    branch = %base_ref,
                    "could not fetch the base branch of a pull request"
                );
            }
        }
        if !commit_present(project, base_sha) {
            if let Err(e) = fetch_ref(project, remote, base_sha) {
                tracing::debug!(
                    error = %e,
                    "could not fetch the base commit of a pull request"
                );
            }
        }
        if !commit_present(project, base_sha) {
            return Err(format!(
                "base commit {} of pull request #{number} is not available to fetch",
                short_sha(base_sha)
            ));
        }
    }
    Ok(())
}

/// Whether `sha` names a commit in the project's repository.
fn commit_present(project: &Project, sha: &str) -> bool {
    reject_option_like(sha, "commit").is_ok()
        && run_git_output(
            &[
                "rev-parse",
                "--verify",
                "--quiet",
                &format!("{sha}^{{commit}}"),
            ],
            &project.worktree,
        )
        .is_ok_and(|output| output.success)
}

/// Fetches `refspec` from the project's remote into the project's repository.
fn fetch_ref(project: &Project, remote: &ProjectRemote, refspec: &str) -> Result<(), String> {
    reject_option_like(&remote.remote_name, "remote").map_err(|e| e.to_string())?;
    reject_option_like(refspec, "ref").map_err(|e| e.to_string())?;
    let output = run_git_output(
        &["fetch", "--quiet", &remote.remote_name, refspec],
        &project.worktree,
    )
    .map_err(|e| e.to_string())?;
    if output.success {
        return Ok(());
    }
    let stderr = String::from_utf8_lossy(&output.stderr).trim().to_string();
    if stderr.is_empty() {
        Err(format!("git fetch {refspec} failed"))
    } else {
        Err(stderr)
    }
}

/// The short commit id used in a reason.
fn short_sha(sha: &str) -> String {
    codemason_types::strutil::short_prefix(sha, 8)
}

/// Removes the review worktree when dropped, so every exit - errors included -
/// discards it (FR-034), and stops holding it the moment it is dropped.
struct WorktreeGuard {
    project: Project,
    path: Option<PathBuf>,
    held: Arc<Mutex<HashSet<PathBuf>>>,
}

impl WorktreeGuard {
    /// A guard with no worktree to remove yet.
    fn new(project: &Project, held: Arc<Mutex<HashSet<PathBuf>>>) -> Self {
        Self {
            project: project.clone(),
            path: None,
            held,
        }
    }

    /// Arms the guard with the worktree it must remove, recording it as held.
    fn arm(&mut self, path: PathBuf) {
        self.held
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .insert(path.clone());
        self.path = Some(path);
    }

    /// Removes the worktree now; a later drop does nothing.
    fn remove_now(&mut self) {
        if let Some(path) = self.path.take() {
            if let Err(e) = remove_review_worktree(&self.project, &path) {
                tracing::warn!(
                    error = %e,
                    path = %path.display(),
                    "could not remove the review worktree"
                );
            }
            // The review is done with it whether or not the removal worked: a
            // leftover is the Cleanup dialog's to show and clear.
            self.held
                .lock()
                .unwrap_or_else(std::sync::PoisonError::into_inner)
                .remove(&path);
        }
    }
}

impl Drop for WorktreeGuard {
    fn drop(&mut self) {
        self.remove_now();
    }
}

/// Finishes the claimed review row as failed when dropped, so no exit leaves a
/// `running` row behind (FR-027, FR-034).
struct ClaimGuard {
    storage: Arc<Storage>,
    claim: PrReview,
    active: bool,
}

impl ClaimGuard {
    /// A guard for the newly claimed review row.
    fn new(storage: Arc<Storage>, claim: PrReview) -> Self {
        Self {
            storage,
            claim,
            active: true,
        }
    }

    /// Records the claim as failed with the redacted `reason` and returns the
    /// failure for the caller to propagate.
    fn fail(&mut self, reason: String) -> ReviewFailure {
        self.active = false;
        let detail = redact_secrets(&reason);
        if let Err(e) = self
            .storage
            .finish_pr_review(&self.claim, PrReviewFinish::Failed { detail })
        {
            tracing::warn!(error = %e, "could not record the failed review");
        }
        ReviewFailure::Failed { reason }
    }

    /// Disarms the guard and hands the still-running claim to the caller.
    fn into_claim(mut self) -> PrReview {
        self.active = false;
        self.claim.clone()
    }
}

impl Drop for ClaimGuard {
    fn drop(&mut self) {
        if self.active {
            self.fail("the review ended without a result".to_string());
        }
    }
}

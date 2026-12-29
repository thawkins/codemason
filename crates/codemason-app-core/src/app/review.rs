//! `/review`: Copilot-style pull request review settings, status, usage and the
//! on-demand review (spec `prreview`, FR-007 to FR-011, FR-014, FR-016, FR-017,
//! FR-019, FR-025).
//!
//! `/review on` / `/review off` save `vcs.review.enabled`, `/review model`
//! saves or clears `vcs.review.model`, `/review status` reports whether reviews
//! are on, the model in effect and where it comes from, and the last recorded
//! review of the session's bound pull request, and `/review help` prints the
//! usage table. `/review [<number or URL>]` runs one review of that pull
//! request, or of the pull request the session is bound to, on a task of its
//! own so the window never waits for the forge or the reviewing agent.
//!
//! Every save goes through [`persist_review_enabled`] / [`persist_review_model`],
//! which edit only the user-global file (FR-002), and the processor's config
//! cache is invalidated afterwards so the change applies without a restart
//! (FR-007). With `vcs.review.enabled` false a review request starts nothing
//! and answers with the command that turns the feature on (FR-016); `on`,
//! `off`, `model`, `status` and `help` all work while it is off.

use std::sync::Arc;

use codemason_agent::agent::ModelRef;
use codemason_agent::pr_review::{PrReviewer, ReviewTarget};
use codemason_agent::project::RemoteKind;
use codemason_config::{
    Config, ReviewModelRef, VcsConfig, VcsReviewConfig, persist_review_enabled,
    persist_review_model, persist_review_settings,
};
use codemason_storage::{PrReview, PrReviewClaimMode, PrReviewState};

use super::autofix::{label_of, parse_request_ref};
use super::helpers::from_cmd;
use super::websearch_settings::config_file;
use super::{App, ProviderSetupStep};

/// The help text of `/review help`.
const REVIEW_HELP: &str = "## /review - Copilot-style pull request review\n\n\
| Subcommand | Description |\n\
|---|---|\n\
| `/review [<number or URL>]` | Review that pull request of the focused project, or the pull request bound to this session |\n\
| `/review on` / `/review off` | Turn reviews on or off (`vcs.review.enabled`) |\n\
| `/review model <provider>/<model>` | Run reviews on that model (`vcs.review.model`) |\n\
| `/review model default` | Use the main model again (removes `vcs.review.model`) |\n\
| `/review model` | Show the model reviews run on |\n\
| `/review status` | Show whether reviews are on, the model in effect and the last recorded review |\n\
| `/review help` | Show this help |\n\n\
Reviews are GitHub pull requests only. With no model chosen, a review runs on the \
main model. Settings are saved in the user-global configuration, never in a project file.";

/// The answer to a review request while `vcs.review.enabled` is false (FR-016).
const REVIEW_OFF_HINT: &str = "Pull request reviews are **off**. Turn them on with `/review on`.";

/// The `vcs.review` settings, and the Auto-fix default of new pull requests, the
/// `Agent > Setup > Reviews` dialog edits (spec `prreview` FR-001, FR-008,
/// FR-012).
///
/// A snapshot: the dialog edits its own copy, so nothing half-written reaches
/// the live config and Cancel simply drops it. `enabled` is the Auto-Review
/// switch (`vcs.review.enabled`, the same one `/review on` and `/review off`
/// write) and `model` is the chosen provider/model, absent when reviews run on
/// the main model (FR-019).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ReviewSettings {
    /// Whether Auto-Review is on (`vcs.review.enabled`).
    pub enabled: bool,
    /// Whether a newly created pull request starts with Auto-fix on
    /// (`vcs.autofix.default_on`). It is independent of `enabled`, and
    /// `/autofix on` works whatever it says.
    pub autofix_default: bool,
    /// The provider and model reviews run on, or `None` for the main model.
    pub model: Option<ReviewModelRef>,
    /// Every configured model a review can run on, each as `provider/model`,
    /// sorted and deduplicated.
    pub models: Vec<String>,
    /// The main model in `provider/model` form, when the session has one.
    pub main_model: Option<String>,
}

impl App {
    /// The review settings the `Agent > Setup > Reviews` dialog edits, read
    /// from the config file a save would rewrite.
    ///
    /// The file is re-read (rather than taken from a cache or the layered
    /// config) so the dialog shows what a save would replace, as
    /// [`Self::websearch_settings`] does.
    ///
    /// # Errors
    ///
    /// Returns a message naming the file and the cause when it exists but
    /// cannot be read or parsed.
    pub fn review_settings(&self) -> Result<ReviewSettings, String> {
        let vcs = match config_file() {
            Some(path) if path.exists() => {
                let config = Config::load_file(&path)
                    .map_err(|e| format!("cannot read {}: {e}", path.display()))?;
                config.vcs
            }
            _ => VcsConfig::default(),
        };
        Ok(ReviewSettings {
            enabled: vcs.review.enabled(),
            autofix_default: vcs.autofix.default_on(),
            model: vcs.review.model,
            models: self.review_model_choices(),
            main_model: self.active_model_ref_string(),
        })
    }

    /// Save the Reviews dialog's settings and apply them without a restart.
    ///
    /// `vcs.review.enabled`, `vcs.review.model` and `vcs.autofix.default_on`
    /// are written in one edit of the user-global config file (FR-002), then the config cache is
    /// invalidated so the change takes effect without a restart (FR-007).
    /// Turning Auto-Review on wakes the Auto-fix watcher, so a pull request
    /// already bound to a session is reviewed now rather than at the next scheduled poll
    /// (FR-012).
    ///
    /// # Errors
    ///
    /// Returns a message naming the cause when the config file cannot be
    /// written.
    pub fn save_review_settings(&mut self, settings: &ReviewSettings) -> Result<(), String> {
        persist_review_settings(
            settings.enabled,
            settings.model.as_ref(),
            settings.autofix_default,
        )
        .map_err(|e| format!("could not save the vcs settings: {e}"))?;
        self.session_processor.invalidate_config_cache();
        if settings.enabled {
            self.wake_autofix();
        }
        Ok(())
    }

    /// Start the provider setup flow to choose the model reviews run on
    /// (`Agent > Setup > Reviews`, FR-019).
    ///
    /// The flow reuses the provider and model picker steps `/model` opens, but
    /// records the chosen [`ReviewModelRef`] in
    /// [`Self::review_model_pick_result`] instead of changing the session's
    /// model. The Reviews dialog takes the result on its next frame
    /// ([`Self::take_review_model_pick_result`]).
    pub fn start_review_model_pick(&mut self) {
        self.review_model_pick = true;
        self.review_model_pick_result = None;
        self.provider_setup = Some(ProviderSetupStep::SelectProvider {
            selected: 0,
            force_key_entry: false,
        });
    }

    /// Take the provider/model a review-model pick just chose, if any.
    ///
    /// The Reviews dialog calls this after its picker closes and copies the
    /// result into its draft; a pick the reader cancelled leaves nothing.
    #[must_use]
    pub fn take_review_model_pick_result(&mut self) -> Option<ReviewModelRef> {
        self.review_model_pick_result.take()
    }

    /// Finish a provider-setup flow started by [`Self::start_review_model_pick`]
    /// with `provider_id`/`model_id`, closing the flow and leaving the choice
    /// for the Reviews dialog.
    ///
    /// Returns `false` (and changes nothing) when no review-model pick is
    /// active, so the caller takes its normal model-selection path.
    pub(crate) fn finish_review_model_pick(&mut self, provider_id: &str, model_id: &str) -> bool {
        if !self.review_model_pick {
            return false;
        }
        self.review_model_pick = false;
        self.review_model_pick_result = Some(ReviewModelRef {
            provider_id: provider_id.to_string(),
            model_id: model_id.to_string(),
        });
        self.provider_setup = None;
        true
    }

    /// Forget a review-model pick that was cancelled or closed without a
    /// choice, so the next provider setup flow is a normal model selection.
    pub(crate) fn clear_review_model_pick(&mut self) {
        self.review_model_pick = false;
        self.review_model_pick_result = None;
    }

    /// Close the last step of the provider setup, which says what was configured,
    /// and check whether that provider answers. Call it only while that step is open.
    pub fn close_provider_done(&mut self) {
        self.provider_setup = None;
        self.clear_review_model_pick();
        self.check_provider_health();
    }

    /// The configured models a review can run on, as `provider/model`,
    /// sorted and deduplicated.
    fn review_model_choices(&self) -> Vec<String> {
        let mut providers = self.provider_registry.list();
        providers.sort_by(|a, b| a.id.cmp(&b.id));
        let mut models: Vec<String> = providers
            .iter()
            .flat_map(|provider| {
                self.models_for_provider(&provider.id)
                    .into_iter()
                    .map(|model| format!("{}/{}", model.provider_id, model.id))
            })
            .collect();
        models.sort();
        models.dedup();
        models
    }
    /// Runs `/review [<subcommand>] [args]` (FR-007, FR-008, FR-009, FR-011,
    /// FR-016).
    ///
    /// The reply is appended to the transcript as a `From: /review ...` block
    /// and the status line becomes `review: <subcommand>`, as `/autofix` does.
    /// Nothing here is gated on `vcs.review.enabled`: `on`, `off`, `model`,
    /// `status` and `help` work while the feature is off, and only a review
    /// request is answered with the command that turns the feature on.
    pub(crate) fn handle_review_command(&mut self, args: &str) {
        let (sub, rest) = args
            .split_once(char::is_whitespace)
            .map_or((args, ""), |(sub, rest)| (sub, rest.trim()));
        let sub = sub.to_ascii_lowercase();
        let result = match sub.as_str() {
            "on" => no_review_argument(&sub, rest).and_then(|()| self.set_review_enabled(true)),
            "off" => no_review_argument(&sub, rest).and_then(|()| self.set_review_enabled(false)),
            "status" => no_review_argument(&sub, rest).and_then(|()| self.review_status()),
            "model" => self.review_model(rest),
            "help" | "--help" | "-h" => Ok(REVIEW_HELP.to_string()),
            _ => self.review_request(args),
        };
        let body = match result {
            Ok(text) => text,
            Err(message) => format!("[err] {message}"),
        };
        let (header, shown) = if sub.is_empty() {
            ("review".to_string(), "request")
        } else {
            (format!("review {sub}"), sub.as_str())
        };
        self.append_assistant_text(&from_cmd(&header, &body));
        self.status = crate::status_text::review(shown);
    }

    /// The ribbon's **Review it**: turn reviews on when they are off, then
    /// review the pull request the session is bound to.
    ///
    /// A press of the ribbon entry is a deliberate request to review, so with
    /// `vcs.review.enabled` false the switch is saved as on first (through
    /// [`Self::set_review_enabled`], reported in the transcript) and the review
    /// then runs as [`Self::review_request`] does. A typed `/review` request
    /// keeps the FR-016 answer that names `/review on` and starts nothing. If
    /// the setting cannot be saved, the error is reported and no review starts.
    pub(crate) fn review_it(&mut self) {
        if !self.review_config().enabled() {
            let body = match self.set_review_enabled(true) {
                Ok(text) => text,
                Err(message) => {
                    self.append_assistant_text(&from_cmd("review on", &format!("[err] {message}")));
                    self.status = "review: on".to_string();
                    return;
                }
            };
            self.append_assistant_text(&from_cmd("review on", &body));
        }
        self.handle_review_command("");
    }

    /// The `vcs.review` settings in effect.
    fn review_config(&self) -> VcsReviewConfig {
        self.session_processor
            .load_config_cached()
            .vcs
            .review
            .clone()
    }

    /// Saves `vcs.review.enabled` and applies it without a restart (FR-007).
    fn set_review_enabled(&mut self, enabled: bool) -> Result<String, String> {
        persist_review_enabled(enabled)
            .map_err(|e| format!("could not save vcs.review.enabled: {e}"))?;
        self.session_processor.invalidate_config_cache();
        let settings = self.review_config();
        let (model, source) = self.review_model_in_effect(&settings);
        Ok(format!(
            "PR review is **{}**. Reviews run on {model} ({source}).",
            if enabled { "on" } else { "off" }
        ))
    }

    /// `/review status`: whether reviews are on, the model in effect and where
    /// it comes from, and the last recorded review of the session's bound pull
    /// request (FR-011).
    fn review_status(&self) -> Result<String, String> {
        let settings = self.review_config();
        let (model, source) = self.review_model_in_effect(&settings);
        let lines = [
            format!(
                "**PR review:** {}",
                if settings.enabled() { "on" } else { "off" }
            ),
            format!("**Model in effect:** {model} ({source})"),
            self.last_review_line()?,
        ];
        Ok(lines.join("\n"))
    }

    /// The model a review runs on and where the choice comes from: the
    /// configured `vcs.review.model` (FR-018), else the main model (FR-019).
    fn review_model_in_effect(&self, settings: &VcsReviewConfig) -> (String, &'static str) {
        if let Some(chosen) = &settings.model {
            return (
                format!("{}/{}", chosen.provider_id, chosen.model_id),
                "set in vcs.review.model",
            );
        }
        match self.active_model_ref_string() {
            Some(main) => (main, "the main model"),
            None => ("(none)".to_string(), "no model is selected"),
        }
    }

    /// The status line naming the last recorded review of the session's bound
    /// pull request, or why there is none to name (FR-011).
    fn last_review_line(&self) -> Result<String, String> {
        let Some(id) = self.session.session_id.clone() else {
            return Ok("**Last review:** no session is open.".to_string());
        };
        let Some(request) = self.session_request_of(&id)? else {
            return Ok(
                "**Last review:** this session is not bound to a pull request (/autofix bind)"
                    .to_string(),
            );
        };
        let label = label_of(&request);
        let Some(review) = self
            .storage
            .last_pr_review(&request.host, &request.repo, request.number)
            .map_err(|e| format!("the last recorded review could not be read: {e}"))?
        else {
            return Ok(format!("**Last review of {label}:** none recorded"));
        };
        Ok(format!(
            "**Last review of {label}:** {}",
            describe_review(&review)
        ))
    }

    /// `/review model [<provider>/<model>|default]`: show, choose or clear the
    /// model reviews run on (FR-008, FR-009).
    fn review_model(&mut self, arg: &str) -> Result<String, String> {
        let arg = arg.trim();
        if arg.is_empty() {
            let settings = self.review_config();
            let (model, source) = self.review_model_in_effect(&settings);
            return Ok(format!("Reviews run on {model} ({source})."));
        }
        if arg.eq_ignore_ascii_case("default") {
            persist_review_model(None)
                .map_err(|e| format!("could not save vcs.review.model: {e}"))?;
            self.session_processor.invalidate_config_cache();
            let settings = self.review_config();
            let (model, source) = self.review_model_in_effect(&settings);
            return Ok(format!(
                "vcs.review.model removed; reviews now use the main model: {model} ({source})."
            ));
        }
        // FR-008: split at the first `/`, so a model id containing `/` works.
        let Some(parsed) = ModelRef::parse_strict(arg) else {
            return Err(format!(
                "`{arg}` is not in <provider>/<model> form; registered providers: {}",
                self.registered_provider_ids()
            ));
        };
        if self.provider_registry.get(&parsed.provider_id).is_none() {
            return Err(format!(
                "provider `{}` is not registered; registered providers: {}",
                parsed.provider_id,
                self.registered_provider_ids()
            ));
        }
        let chosen = ReviewModelRef {
            provider_id: parsed.provider_id,
            model_id: parsed.model_id,
        };
        persist_review_model(Some(&chosen))
            .map_err(|e| format!("could not save vcs.review.model: {e}"))?;
        self.session_processor.invalidate_config_cache();
        Ok(format!(
            "Reviews will run on {}/{} (saved in vcs.review.model).",
            chosen.provider_id, chosen.model_id
        ))
    }

    /// The registered provider ids, sorted, named by the error a bad
    /// `vcs.review.model` value returns (FR-008).
    fn registered_provider_ids(&self) -> String {
        let mut ids: Vec<String> = self
            .provider_registry
            .list()
            .into_iter()
            .map(|provider| provider.id)
            .collect();
        ids.sort();
        ids.join(", ")
    }

    /// The one review engine `/review` and the Auto-fix watcher share
    /// (FR-017, NFR-002), created on first use.
    ///
    /// It is built lazily because the agent manager reviews run through is
    /// wired into the processor after the app is constructed. Sharing the one
    /// engine is what limits this process to one review at a time.
    ///
    /// # Errors
    ///
    /// Returns a message when the agent manager is not running yet.
    pub(crate) fn review_engine(&self) -> Result<Arc<PrReviewer>, String> {
        if let Some(reviewer) = self.pr_reviewer.get() {
            return Ok(Arc::clone(reviewer));
        }
        let agent_manager = self
            .session_processor
            .agent_manager
            .get()
            .cloned()
            .ok_or_else(|| "the agent manager is not running".to_string())?;
        let mut reviewer = PrReviewer::new(Arc::clone(&self.storage), agent_manager);
        if let Some(root) = &self.worktree_root {
            reviewer = reviewer.with_worktree_root(root.clone());
        }
        // INTENTIONAL: a concurrent caller may win the race; the stored engine
        // is the one returned below.
        let _ = self.pr_reviewer.set(Arc::new(reviewer));
        self.pr_reviewer
            .get()
            .cloned()
            .ok_or_else(|| "the review engine could not be created".to_string())
    }

    /// `/review [<number or URL>]` - reviews that pull request, or the one the
    /// session is bound to, off the UI thread (FR-010, FR-014, FR-016, FR-017,
    /// FR-019, FR-025).
    ///
    /// While `vcs.review.enabled` is false nothing is started and the answer
    /// names the command that turns the feature on (FR-016). A request that
    /// cannot be reviewed at all is refused here with its reason: a project
    /// with no remote, a GitLab merge request, no credentials for the remote, or
    /// no binding when no number was given (FR-010, FR-025). Everything that
    /// needs the forge and the reviewing agent runs on a task of its own, and
    /// the reviewer publishes the outcome as an `AgentNotice` in this session
    /// (FR-014): the finding count and review URL when it posts, or the reason
    /// when it does not, a review of the same pull request already running
    /// included (FR-017). With no `vcs.review.model` the review runs on this
    /// session's model (FR-019).
    fn review_request(&mut self, args: &str) -> Result<String, String> {
        if !self.review_config().enabled() {
            return Ok(REVIEW_OFF_HINT.to_string());
        }
        let session_id = self
            .session
            .session_id
            .clone()
            .ok_or_else(|| "no session is open".to_string())?;
        let project = self.focused_project()?;
        let remote = project.remote.clone().ok_or_else(|| {
            format!(
                "project **{}** has no GitHub remote; /review reviews GitHub pull requests only",
                project.name
            )
        })?;
        // FR-010: a number or URL names the request; with none, the session's
        // binding does. `parse_request_ref` refuses a URL of another repository.
        let bound = if args.trim().is_empty() {
            Some(self.session_request_of(&session_id)?.ok_or_else(|| {
                "this session is not bound to a pull request; name one with `/review <number>`"
                    .to_string()
            })?)
        } else {
            None
        };
        let number = match &bound {
            Some(request) => request.number,
            None => parse_request_ref(args, &remote)?,
        };
        // FR-025: only a GitHub pull request can be reviewed.
        if remote.kind != RemoteKind::GitHub {
            return Err(format!(
                "merge request !{number} is a GitLab request; /review reviews GitHub pull requests \
                 only"
            ));
        }
        if let Some(request) = &bound
            && (request.forge != RemoteKind::GitHub.as_str()
                || request.host != remote.host
                || request.repo != remote.path)
        {
            return Err(format!(
                "this session is bound to {} of {}, which is not a pull request of {}; name one \
                 with `/review <number>`",
                label_of(request),
                request.repo,
                remote.path
            ));
        }
        let source = self
            .request_counts
            .source_for(&remote)
            .ok_or_else(|| format!("no {} credentials for {}", remote.kind, remote.host))?;
        let reviewer = self.review_engine()?;
        let runtime = tokio::runtime::Handle::try_current().map_err(|e| e.to_string())?;
        let noun = remote.kind.noun();
        let label = format!("{} {}{number} of {}", noun.short, noun.sigil, remote.path);
        let target = ReviewTarget {
            project,
            remote,
            source,
            number,
            session_id,
            main_model: self.active_model_ref_string(),
            mode: PrReviewClaimMode::OnDemand,
        };
        runtime.spawn(async move {
            // FR-014: the reviewer announces the outcome in `target.session_id`
            // itself, whether the review posted or ended without posting.
            let _ = reviewer.run(&target).await; // INTENTIONAL: outcome already announced
        });
        Ok(format!(
            "Reviewing {label} - the result will appear in this session."
        ))
    }
}

/// One recorded review as the `/review status` line describes it (FR-011).
///
/// A `running` row that is abandoned - its owner process is gone, or it is past
/// the abandonment window (FR-017) - is reported as abandoned rather than
/// running, so `/review status` never claims a review is running when no
/// process is behind it.
fn describe_review(review: &PrReview) -> String {
    let commit = short_commit(&review.head_sha);
    if codemason_storage::review_is_abandoned(review, chrono::Utc::now()) {
        return format!(
            "abandoned on {} (commit {commit}, started {})",
            review.model, review.started_at
        );
    }
    match review.state {
        PrReviewState::Running => format!(
            "running on {} (commit {commit}, started {})",
            review.model, review.started_at
        ),
        PrReviewState::Posted => {
            let body = if review.body_findings > 0 {
                format!(", {} in the body", review.body_findings)
            } else {
                String::new()
            };
            let finished = review
                .finished_at
                .as_deref()
                .map_or_else(String::new, |at| format!(", finished {at}"));
            format!(
                "posted: {} finding(s){body} on {} (commit {commit}, {}{finished})",
                review.findings, review.model, review.detail
            )
        }
        PrReviewState::Failed => format!(
            "failed: {} (on {}, commit {commit}, started {})",
            review.detail, review.model, review.started_at
        ),
    }
}

/// The short commit id the status line shows for a recorded review.
fn short_commit(sha: &str) -> String {
    sha.chars().take(7).collect()
}

/// Refuses a trailing argument for a `/review` subcommand that takes none.
///
/// `/review on now` used to silently ignore `now`; a subcommand that takes no
/// argument says so instead of acting on a guess, as `/autofix` does.
fn no_review_argument(sub: &str, rest: &str) -> Result<(), String> {
    if rest.is_empty() {
        return Ok(());
    }
    Err(format!(
        "`/review {sub}` takes no argument (got `{rest}`); /review help lists the subcommands"
    ))
}

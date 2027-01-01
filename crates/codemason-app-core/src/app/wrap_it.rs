//! The Agent ribbon's **Wrap it** command: the one click that asks the focused
//! session to commit, push, open its pull request and turn Auto-fix on.
//!
//! The command injects a fixed instruction ([`WRAP_IT_PROMPT`]) into the
//! session instead of doing the git work itself: the steps are the session's
//! own work, and the agent that made the change is the one that can say why in
//! the commit message. The instruction names the `autofix_add` tool, which is
//! what pushes the branch, opens the request and binds Auto-fix to it.
//!
//! The person can choose the branch the request merges into. A frontend reads
//! the choices with [`wrap_targets`] and hands the answer to
//! [`App::wrap_it_into`]; the instruction then names it ([`wrap_prompt`]).
//!
//! A shared branch is wrapped only when the person says so. `main`, `master`,
//! `devel` and whatever the project's remote calls its default branch are pushed
//! by hand, so the command refuses there, says which branch it is and that
//! pushing it is manual, and leaves the session untouched - unless the answer
//! came from a confirmation that named the branch. A frontend learns that the
//! branch is shared from [`wrap_targets`] ([`WrapTargets::protected`]), asks
//! before it runs the command, and answers with [`App::wrap_it_into_confirmed`],
//! which wraps it anyway.
//!
//! The branch and the remote's default branch are read by git from the checkout
//! itself ([`resolve_wrap_verdict`]), never from the project's stored remote
//! row: that row is cached, and can still say "no default branch" for a
//! checkout whose `refs/remotes/<remote>/HEAD` has existed for a while. A
//! checkout with a remote whose default branch cannot be established at all is
//! refused too, in both places, rather than allowed on the assumption that it
//! is not a shared branch. Reading it spawns git, so it runs on the blocking
//! pool and a later [`App::poll_wrap_it_result`] applies the verdict: a slow
//! checkout cannot freeze the window while the check runs.
//!
//! Dependencies: `codemason-tools-vcs` (the branch and the remote), the session
//! dispatch path (`App::dispatch_message`), the queued-input drain
//! (`App::dispatch_queued_input`) and the housekeeping poll (`App::housekeeping`).

use std::path::{Path, PathBuf};
use std::sync::Arc;

use codemason_agent::tool::autofix_add::base_choices;

use super::autofix::current_branch;
use super::session_ops::recover_poisoned;
use super::{App, MessageOrigin, QueuedInput};

/// The branch names a wrap-up never commits or pushes from: shared branches a
/// session's own work does not belong on.
pub const PROTECTED_BRANCHES: [&str; 3] = ["main", "master", "devel"];

/// The remote whose default branch the guard reads.
const REMOTE: &str = "origin";

/// The status line while the branch check runs.
const CHECKING: &str = "wrap it: checking the branch...";

/// The instruction the entry injects into the focused session.
pub const WRAP_IT_PROMPT: &str = "\
Wrap this session up.

1. Commit the changes this session made, with a message that says why the change
   was made, not only what changed. Read `git status` first, and leave anything
   you did not touch in this session out of the commit - another hand's edits and
   files it left untracked stay uncommitted - and say what you left out.
2. Push the branch.
3. Open the pull request (or merge request) that merges this branch into the
   branch it was derived from: the `autofix_add` tool does the push, the request
   and the Auto-fix binding in one step, with Auto-fix on or off as the settings
   ask.
4. Report the request's number, title and URL.";

/// The instruction for a request that merges into `target`.
///
/// # Arguments
///
/// * `target` - the branch the person chose, or `None` to leave it to
///   `autofix_add`, which takes the branch this one was derived from.
#[must_use]
pub fn wrap_prompt(target: Option<&str>) -> String {
    let Some(target) = target else {
        return WRAP_IT_PROMPT.to_string();
    };
    format!(
        "{WRAP_IT_PROMPT}\n\n\
         The target branch was chosen for this request: merge into `{target}`, also when this \
         branch was derived from another one. Pass `{target}` to `autofix_add` as `base`. If the \
         branch already has an open request, that one is reused with the target it has: do not \
         change it, but say so when its target is not `{target}`."
    )
}

/// What a **Wrap it** press can do in `dir`: the branch the checkout is on and
/// the branches its request can merge into, the one to preselect first being the
/// branch the checkout's own one was derived from.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct WrapTargets {
    /// The branch the checkout is on, `None` when it is on none (a detached
    /// HEAD) or when the press is refused for another reason
    /// ([`resolve_wrap_verdict`]).
    pub branch: Option<String>,
    /// The branches the request can merge into, the first one preselected. Empty
    /// when there is nothing to choose: no `origin`, or a checkout a press
    /// refuses.
    pub branches: Vec<String>,
    /// Whether [`Self::branch`] is shared ([`branch_is_protected`]): wrapping it
    /// pushes it, so the person has to say so first
    /// ([`App::wrap_it_into_confirmed`]).
    pub protected: bool,
}

/// The instruction for a wrap-up from the branch the remote calls its default.
///
/// No request can be opened from that branch: `autofix_add` refuses one there
/// (`refuse_default_branch`), because such a request would merge the shared
/// branch into another one and, with Auto-fix on, wake the session over the
/// whole repository's CI. The instruction therefore asks for the push alone and
/// says why, rather than promising a request the tool will not open.
#[must_use]
pub fn default_branch_prompt() -> String {
    "\
Wrap this session up.

1. Commit the changes this session made, with a message that says why the change
   was made, not only what changed. Read `git status` first, and leave anything
   you did not touch in this session out of the commit - another hand's edits and
   files it left untracked stay uncommitted - and say what you left out.
2. Push the branch. It is the branch the remote calls its default, so the push is
   the whole of the wrap-up.
3. Do not call `autofix_add`, and do not open a pull request another way: it
   refuses a request from the remote's default branch, because such a request
   would merge the shared branch into another one and, with Auto-fix on, wake this
   session over the whole repository's CI.
4. Report that the branch was pushed, and that a pull request needs a branch of
   its own - say what the change is, so the person can open one."
        .to_string()
}

/// The branches the request of a wrap-up from `dir` can merge into, and whether
/// the branch the checkout is on is a shared one.
///
/// Reads git, and the remote once when the checkout does not record its default
/// branch, so it is awaited off the UI thread.
///
/// # Arguments
///
/// * `dir` - the focused session's checkout.
///
/// # Returns
///
/// The branch, the branches to choose from and whether the branch is shared. A
/// shared branch is reported rather than withheld, so a frontend can ask before
/// it pushes it: see [`App::wrap_it_into_confirmed`].
pub async fn wrap_targets(dir: PathBuf) -> WrapTargets {
    let checkout = dir.clone();
    let verdict = tokio::task::spawn_blocking(move || resolve_wrap_verdict(&checkout)).await;
    let (branch, default_branch, protected) = match verdict {
        Ok(WrapVerdict::Wrap {
            branch,
            default_branch,
        }) => (branch, default_branch, false),
        Ok(WrapVerdict::Protected {
            branch,
            default_branch,
        }) => (branch, default_branch, true),
        Ok(WrapVerdict::Refuse { .. }) | Err(_) => return WrapTargets::default(),
    };
    // A checkout with no remote has no branch to merge into, so nothing is
    // listed: the instruction then takes the branch this one was derived from.
    let branches = match default_branch.as_deref() {
        Some(default) => base_choices(&dir, REMOTE, Some(default), &branch)
            .await
            .unwrap_or_else(|error| {
                tracing::warn!(%error, "wrap it: the target branches could not be read");
                Vec::new()
            }),
        None => Vec::new(),
    };
    WrapTargets {
        branch: Some(branch),
        branches,
        protected,
    }
}

/// What a **Wrap it** press decided for the focused session's checkout.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum WrapVerdict {
    /// The checkout is on a branch a session may push.
    Wrap {
        /// The branch the checkout is on.
        branch: String,
        /// The remote's default branch as this check resolved it, kept so the
        /// instruction can be re-checked when it leaves the input queue.
        default_branch: Option<String>,
    },
    /// Refused: the status line says why, and nothing is injected.
    Refuse {
        /// The status line to show.
        status: String,
    },
    /// The checkout is on a shared branch (the two fields are those of
    /// [`Self::Wrap`]): a press that was not confirmed there
    /// ([`App::wrap_it_into_confirmed`]) is refused instead.
    Protected {
        /// The branch the checkout is on.
        branch: String,
        /// The remote's default branch as this check resolved it.
        default_branch: Option<String>,
    },
}

/// One finished branch check, waiting for the UI thread to apply it.
#[derive(Debug, Clone)]
pub struct WrapCheck {
    /// The session that was focused when the entry was pressed. The verdict
    /// belongs to it, also when it is not selected any more.
    pub session_id: String,
    /// What the check decided.
    pub verdict: WrapVerdict,
    /// The branch the person chose to merge into, if they were asked.
    pub target: Option<String>,
    /// The shared branch the person was asked about and confirmed, `None` when
    /// they were not asked. The branch is part of the answer, so a confirmation
    /// given for one branch never wraps another: the checkout can move while the
    /// dialog is open, and the verdict is read afterwards.
    pub force: Option<String>,
}

/// Whether `branch` is a shared branch a session must not push to: one of
/// [`PROTECTED_BRANCHES`], or the name the project's remote calls its default
/// branch.
///
/// # Arguments
///
/// * `branch` - the branch the session's checkout is on.
/// * `default_branch` - the remote's default branch, when the project has a
///   remote and its default is known.
#[must_use]
pub fn branch_is_protected(branch: &str, default_branch: Option<&str>) -> bool {
    PROTECTED_BRANCHES.contains(&branch) || default_branch == Some(branch)
}

/// The branch `dir`'s `origin` remote calls its default, read from the checkout
/// and then, when it does not carry that ref, from the remote itself.
///
/// # Arguments
///
/// * `dir` - the checkout to read.
///
/// # Returns
///
/// `Ok(Some(branch))` when it is known, `Ok(None)` when the checkout has no
/// `origin` remote (so there is no shared branch to guard), and `Err(reason)`
/// when it has one and its default cannot be established - which the caller
/// refuses on rather than guessing.
///
/// # Errors
///
/// Returns the reason the answer could not be established.
pub fn default_branch_of(dir: &Path) -> Result<Option<String>, String> {
    // A checkout with no `origin` remote has no shared branch to guard. Reading
    // the branch at all means git runs here, so a failure is that of a checkout
    // that is a repository without `origin`.
    let Some(url) = git_trimmed(&["remote", "get-url", REMOTE], dir) else {
        return Ok(None);
    };
    // Fresh: this is the ref the project's stored remote row is derived from, and
    // the stored row can be older than the ref.
    let head_ref = format!("refs/remotes/{REMOTE}/HEAD");
    if let Some(head) = git_trimmed(&["symbolic-ref", "--short", &head_ref], dir)
        && let Some(branch) = head.strip_prefix(&format!("{REMOTE}/"))
        && !branch.is_empty()
    {
        return Ok(Some(branch.to_string()));
    }
    // The ref is missing (a checkout made by `git init` plus `remote add`, or a
    // clone that never recorded it), so ask the remote once.
    if let Some(answer) = git_trimmed(&["ls-remote", "--symref", REMOTE, "HEAD"], dir) {
        for line in answer.lines() {
            let mut parts = line.split_whitespace();
            if let (Some("ref:"), Some(target)) = (parts.next(), parts.next())
                && let Some(branch) = target.strip_prefix("refs/heads/")
                && !branch.is_empty()
            {
                return Ok(Some(branch.to_string()));
            }
        }
    }
    Err(format!(
        "`{url}` did not answer which branch is its default, so no branch is known to be shared"
    ))
}

/// Decide whether `dir` may be wrapped: the branch it is on, and whether that
/// branch is one a session may push.
///
/// A shared branch comes back as [`WrapVerdict::Protected`] rather than as a
/// refusal: only a press the person confirmed there
/// ([`App::wrap_it_into_confirmed`]) wraps it.
///
/// Spawns git (twice, and the remote once when the checkout does not carry
/// `refs/remotes/<remote>/HEAD`), so the caller runs it off the UI thread.
///
/// # Arguments
///
/// * `dir` - the focused session's checkout.
#[must_use]
pub fn resolve_wrap_verdict(dir: &Path) -> WrapVerdict {
    let Some(branch) = current_branch(dir) else {
        return WrapVerdict::Refuse {
            status: "[warn] wrap it: this session is not on a branch - check one out first"
                .to_string(),
        };
    };
    let default_branch = match default_branch_of(dir) {
        Ok(default) => default,
        Err(reason) => {
            return WrapVerdict::Refuse {
                status: format!(
                    "[warn] wrap it: {reason} - {}",
                    crate::status_text::record_default_branch(REMOTE)
                ),
            };
        }
    };
    if branch_is_protected(&branch, default_branch.as_deref()) {
        return WrapVerdict::Protected {
            branch,
            default_branch,
        };
    }
    WrapVerdict::Wrap {
        branch,
        default_branch,
    }
}

/// Trimmed stdout of one git command, or `None` when it failed or printed
/// nothing.
fn git_trimmed(args: &[&str], dir: &Path) -> Option<String> {
    let output = codemason_tools_vcs::git::run_git_output(args, dir)
        .map_err(|e| tracing::debug!(error = %e, "wrap it: git unavailable"))
        .ok()?; // INTENTIONAL: no answer is a `None` here; the reason was logged above.
    if !output.success {
        return None;
    }
    let text = String::from_utf8(output.stdout).ok()?; // INTENTIONAL: git's output is text; a non-UTF-8 answer is no answer.
    let text = text.trim();
    (!text.is_empty()).then(|| text.to_string())
}

impl App {
    /// Ask the focused session to commit, push, open its request and turn
    /// Auto-fix on, by injecting [`wrap_prompt`] into it.
    ///
    /// The branch check ([`resolve_wrap_verdict`]) spawns git, so it runs on the
    /// blocking pool and its verdict is applied by a later
    /// [`App::poll_wrap_it_result`] - the press returns at once and a slow
    /// checkout does not freeze the window while it is read.
    ///
    /// Refused on a protected branch, on a checkout that is on no branch, and on
    /// a checkout whose remote's default branch cannot be established
    /// ([`default_branch_of`]): the session stays untouched and the status line
    /// says which of those it is. A shared branch is wrapped only by
    /// [`App::wrap_it_into_confirmed`], which carries the branch the dialog
    /// named.
    ///
    /// A turn already running takes the instruction onto the input queue rather
    /// than overlapping it, as every other app-dispatched turn does; the
    /// instruction is checked again as it leaves that queue
    /// (`App::dispatch_queued_input`), because the turn it waited behind can
    /// switch the checkout to a shared branch first.
    pub fn wrap_it(&mut self) {
        self.start_wrap_check(None, None);
    }

    /// [`App::wrap_it`] with the branch the person chose to merge into.
    ///
    /// # Arguments
    ///
    /// * `target` - the chosen branch, or `None` when there was no choice.
    pub fn wrap_it_into(&mut self, target: Option<String>) {
        self.start_wrap_check(target, None);
        // As `run_ui_command` does for the commands that carry no value.
        self.arm_status_expiry();
    }

    /// [`App::wrap_it_into`] after the person was asked, and said yes, about
    /// wrapping a shared branch: a branch [`branch_is_protected`] reports is
    /// committed and pushed anyway.
    ///
    /// The frontend learns that the question applies from
    /// [`WrapTargets::protected`], and its answer is the only thing that lets a
    /// shared branch through - [`App::wrap_it`] and [`App::wrap_it_into`] keep
    /// refusing there.
    ///
    /// # Arguments
    ///
    /// * `branch` - the shared branch the dialog named, as the person saw it. The
    ///   wrap is refused unless the checkout is still on that branch when the
    ///   check lands, so a confirmation is never spent on another branch.
    /// * `target` - the chosen branch, or `None` when there was no choice.
    pub fn wrap_it_into_confirmed(&mut self, branch: String, target: Option<String>) {
        self.start_wrap_check(target, Some(branch));
        // As `run_ui_command` does for the commands that carry no value.
        self.arm_status_expiry();
    }

    /// Start the branch check of a press whose request merges into `target`.
    ///
    /// # Arguments
    ///
    /// * `target` - the chosen branch, or `None` when there was no choice.
    /// * `force` - the shared branch the person confirmed
    ///   ([`App::wrap_it_into_confirmed`]), or `None` when they were not asked.
    fn start_wrap_check(&mut self, target: Option<String>, force: Option<String>) {
        let Some(session_id) = self.session.session_id.clone() else {
            self.status = crate::status_text::NO_ACTIVE_SESSION.to_string();
            return;
        };
        if self.wrap_it_check_outstanding() {
            self.status = "wrap it: still checking the branch".to_string();
            return;
        }
        let slot = Arc::clone(&self.wrap_it_check);
        let dir = self.branch_directory();
        self.status = CHECKING.to_string();
        tokio::spawn(async move {
            let verdict = tokio::task::spawn_blocking(move || resolve_wrap_verdict(&dir))
                .await
                .unwrap_or_else(|error| WrapVerdict::Refuse {
                    status: format!("[warn] wrap it: the branch check did not finish - {error}"),
                });
            let mut guard = recover_poisoned(slot.lock(), "wrap_it_check");
            *guard = Some(WrapCheck {
                session_id,
                verdict,
                target,
                force,
            });
        });
    }

    /// Apply a finished branch check that [`App::wrap_it`] left on the blocking
    /// pool, injecting the instruction or reporting the refusal.
    ///
    /// A check belongs to the session that was focused when it was pressed. If
    /// the reader moved to another session before it landed, the turn starts
    /// (or queues) in the first one, in that session's own folder, and what
    /// would be on the status line goes into its transcript. When that session
    /// is closed nothing is started, and it says so when it is opened again.
    ///
    /// # Returns
    ///
    /// `true` when a finished check was taken off the slot, so a caller can tell
    /// "applied" from "still running".
    pub fn poll_wrap_it_result(&mut self) -> bool {
        let check = {
            let mut guard = recover_poisoned(self.wrap_it_check.lock(), "wrap_it_check");
            guard.take()
        };
        let Some(WrapCheck {
            session_id,
            verdict,
            target,
            force,
        }) = check
        else {
            return false;
        };
        let message = match verdict {
            WrapVerdict::Refuse { status } => Some(status),
            // A shared branch is wrapped only where the dialog named that very
            // branch: a press nobody was asked about, and one confirmed for another
            // branch because the checkout moved while the dialog was open, keep the
            // refusal they always had.
            WrapVerdict::Protected { branch, .. } if force.as_deref() != Some(branch.as_str()) => {
                Some(crate::status_text::wrap_it_protected(&branch))
            }
            WrapVerdict::Wrap {
                branch,
                default_branch,
            }
            | WrapVerdict::Protected {
                branch,
                default_branch,
            } => {
                // The instruction has to match what the tools will do: a request
                // cannot be opened from the remote's default branch, so a confirmed
                // wrap of that branch asks for the push alone.
                let text = if default_branch.as_deref() == Some(branch.as_str()) {
                    default_branch_prompt()
                } else {
                    wrap_prompt(target.as_deref())
                };
                self.with_open_session(&session_id, |app| {
                    // Kept for the re-check a queued instruction gets as it
                    // leaves the queue: it compares against the default branch
                    // this press resolved, without querying the remote again.
                    app.session.wrap_it_default_branch = default_branch;
                    app.start_wrap_turn(&branch, &text, force.as_deref())
                })
                .unwrap_or_else(|| {
                    Some("[warn] wrap it: not started, because the session was closed".to_string())
                })
            }
        };
        let selected = self.is_current_session(&session_id);
        if let Some(message) = message {
            if selected {
                self.with_open_session(&session_id, |app| app.status = message);
            } else {
                self.report_to_session(&session_id, &message);
            }
        }
        if !selected || self.has_session_window(&session_id) {
            self.end_check_status(&session_id, CHECKING);
        }
        true
    }

    /// Whether a branch check is still running, so a second press does not
    /// overwrite the first one's verdict, and so the window keeps waking for the
    /// pass that applies it.
    ///
    /// The worker holds a clone of the slot from the moment the press spawns
    /// until it has deposited, so `Arc::strong_count > 1` is exactly "a verdict
    /// will still arrive here". The slot itself is `None` throughout that
    /// window, which is why reading only the slot would report none.
    #[must_use]
    pub(crate) fn wrap_it_check_outstanding(&self) -> bool {
        Arc::strong_count(&self.wrap_it_check) > 1
            || recover_poisoned(self.wrap_it_check.lock(), "wrap_it_check").is_some()
    }

    /// Dispatch the instruction for a checkout that passed its check, or queue
    /// it behind the running turn.
    ///
    /// # Arguments
    ///
    /// * `branch` - the branch the check allowed, for the message.
    /// * `text` - the instruction to send ([`wrap_prompt`], or
    ///   [`default_branch_prompt`] when no request can be opened from `branch`).
    /// * `force` - the shared branch the person confirmed, when they were asked.
    ///
    /// # Returns
    ///
    /// What to tell the reader when no turn was started: that the instruction
    /// was queued, that the queue is full, or that a confirmed shared branch waits
    /// for a free boundary.
    fn start_wrap_turn(&mut self, branch: &str, text: &str, force: Option<&str>) -> Option<String> {
        // The same gate an Auto-fix wake-up uses: a dispatched turn sets
        // `cancel_flag` at once but `is_processing` only on `MessageStart`, so
        // both are read and a second command queues instead of overlapping.
        let busy = self.session.is_processing
            || self.session.cancel_flag.is_some()
            || self.session.compact_in_progress
            || self.session.auto_compact_in_progress
            || self.session.pending_send_after_compact.is_some();
        if busy {
            // A confirmed shared branch is never queued. The confirmation is for
            // the branch as the person saw it, and a queued entry is checked again
            // later against a checkout that can have moved; carrying the consent
            // with one entry and not another is what a queue of entries cannot say
            // without each entry holding its own. It waits for a free boundary and
            // asks again.
            if force.is_some() {
                return Some(format!(
                    "wrap it: a turn is running - wrap `{branch}` again when it ends"
                ));
            }
            if self.session.input_queue.len() >= self.input_queue_capacity {
                return Some(crate::status_text::turn_queue_full("wrap it"));
            }
            self.session.input_queue.push_back(QueuedInput {
                text: text.to_string(),
                image_paths: Vec::new(),
                origin: MessageOrigin::WrapIt,
            });
            return Some(format!(
                "wrap it: queued behind the running turn (`{branch}`)"
            ));
        }
        self.dispatch_message(text.to_string(), Vec::new(), MessageOrigin::WrapIt);
        None
    }
}

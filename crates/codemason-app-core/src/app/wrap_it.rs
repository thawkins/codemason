//! The Agent ribbon's **Wrap it** command: the one click that asks the focused
//! session to commit, push, open its pull request and turn Auto-fix on.
//!
//! The command injects a fixed instruction ([`WRAP_IT_PROMPT`]) into the
//! session instead of doing the git work itself: the steps are the session's
//! own work, and the agent that made the change is the one that can say why in
//! the commit message. The instruction names the `autofix_add` tool, which is
//! what pushes the branch, opens the request and binds Auto-fix to it.
//!
//! A shared branch is never wrapped. `main`, `master`, `devel` and whatever the
//! project's remote calls its default branch are pushed by hand, so the command
//! refuses there, says which branch it is and that pushing it is manual, and
//! leaves the session untouched.
//!
//! Dependencies: `codemason-tools-vcs` (the branch the checkout is on) and the
//! session dispatch path (`App::dispatch_message`).

use super::autofix::current_branch;
use super::{App, MessageOrigin, QueuedInput};

/// The branch names a wrap-up never commits or pushes from: shared branches a
/// session's own work does not belong on.
pub const PROTECTED_BRANCHES: [&str; 3] = ["main", "master", "devel"];

/// The instruction the entry injects into the focused session.
pub const WRAP_IT_PROMPT: &str = "\
Wrap this session up.

1. Commit every change in this session's checkout, with a message that says why
   the change was made, not only what changed.
2. Push the branch.
3. Open the pull request (or merge request) that merges this branch into the
   branch it was derived from, and turn Auto-fix on for it: the `autofix_add`
   tool does the push, the request and the Auto-fix binding in one step.
4. Report the request's number, title and URL.";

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

impl App {
    /// Ask the focused session to commit, push, open its request and turn
    /// Auto-fix on, by injecting [`WRAP_IT_PROMPT`] into it.
    ///
    /// Refused on a protected branch ([`branch_is_protected`]): the session
    /// stays untouched and the status line names the branch and says it can
    /// only be pushed by hand.
    ///
    /// A turn already running takes the instruction onto the input queue
    /// rather than overlapping it, as every other app-dispatched turn does.
    pub fn wrap_it(&mut self) {
        let Some(branch) = current_branch(&self.branch_directory()) else {
            self.status =
                "[warn] wrap it: this session is not on a branch - check one out first".to_string();
            return;
        };
        let default_branch = self
            .focused_project()
            .ok()
            .and_then(|project| project.remote)
            .and_then(|remote| remote.default_branch);
        if branch_is_protected(&branch, default_branch.as_deref()) {
            self.status = format!(
                "[warn] wrap it: `{branch}` is a protected branch - it can only be pushed by hand"
            );
            return;
        }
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
                    "[warn] wrap it: the queue is full - wait for the current turn to finish"
                        .to_string();
                return;
            }
            self.session.input_queue.push_back(QueuedInput {
                text: WRAP_IT_PROMPT.to_string(),
                image_paths: Vec::new(),
                origin: MessageOrigin::WrapIt,
            });
            self.status = format!("wrap it: queued behind the running turn (`{branch}`)");
            return;
        }
        self.dispatch_message(
            WRAP_IT_PROMPT.to_string(),
            Vec::new(),
            MessageOrigin::WrapIt,
        );
    }
}

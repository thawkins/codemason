//! The output view overlay's close and the destructive row-action
//! confirmation dialog.
//!
//! - [`App::close_output_view`] dismisses the output overlay;
//! - a destructive or state-changing row action (the Sessions pane's
//!   agent-row Pause / Run / Delete, a session delete) calls
//!   [`App::open_row_action`] to arm the yes/no confirmation dialog, and
//!   [`App::row_action_confirm_accept`] / [`App::row_action_confirm_cancel`]
//!   answer it (spec `agentui` T-009, FR-069).

use super::command_place::MainOutcome;
use super::state::{
    App, PendingRowAction, ROW_ACTION_CONFIRM_NO, ROW_ACTION_CONFIRM_YES, RowAction,
};

impl App {
    /// Close the output view overlay (spec `agentui` FR-075).
    ///
    /// The overlay and the selected agent identity it was opened from clear
    /// together - the same state the `Esc` and outside-click dismissal paths
    /// establish. Closing an already-closed overlay is a no-op.
    pub fn close_output_view(&mut self) {
        if self.output_view.is_none() {
            return;
        }
        self.output_view = None;
        self.session.selected_agent_session_id = None;
    }

    /// Open the yes/no confirmation dialog for a destructive row action
    /// (spec `agentui` T-009: FR-036, FR-037, FR-040).
    ///
    /// Only arms the dialog - no suspension, termination or shutdown runs until
    /// the user answers `Yes`. The selection resets to `No` every time it opens
    /// so a stray `Enter` cannot confirm the action by accident (FR-069).
    pub fn open_row_action(&mut self, action: RowAction) {
        self.note_main_outcome(MainOutcome::Shown);
        self.row_action_confirm = Some(PendingRowAction {
            action,
            selected: ROW_ACTION_CONFIRM_NO,
            // The worktree choice starts off: the delete then removes the session
            // only, which is what the row action did before the choice existed. A
            // stray Enter on a dialog whose cursor is already on No must not also
            // delete a checkout.
            also_worktree: false,
        });
    }

    /// The worktree the open row-action dialog offers to remove as well, when it
    /// has one to offer.
    ///
    /// # Returns
    ///
    /// The session's checkout for a delete whose session works in one; `None`
    /// for every other action and for a session that works in the project's own
    /// checkout.
    #[must_use]
    pub fn row_action_worktree(&self) -> Option<&super::state::DeleteWorktree> {
        match &self.row_action_confirm.as_ref()?.action {
            RowAction::DeleteSession { worktree, .. } => worktree.as_ref(),
            _ => None,
        }
    }

    /// Whether the open row-action dialog's worktree choice is ticked.
    #[must_use]
    pub fn row_action_confirm_worktree(&self) -> bool {
        self.row_action_confirm
            .as_ref()
            .is_some_and(|pending| pending.also_worktree)
    }

    /// Tick or untick the row-action dialog's worktree choice.
    ///
    /// A no-op when the dialog has no worktree to offer, so the key that toggles
    /// it cannot put a choice on screen that the dialog is not drawing.
    pub fn row_action_confirm_toggle_worktree(&mut self) {
        if self.row_action_worktree().is_none() {
            return;
        }
        if let Some(pending) = self.row_action_confirm.as_mut() {
            pending.also_worktree = !pending.also_worktree;
        }
    }

    /// Whether the destructive row-action confirmation dialog is open.
    #[must_use]
    pub fn row_action_confirm_open(&self) -> bool {
        self.row_action_confirm.is_some()
    }

    /// Flip the destructive row-action dialog selection between `Yes` and `No`
    /// (spec `agentui` T-009). The dialog has exactly two options, so any
    /// horizontal move (`Left` / `Right` / `Tab` / `BackTab`) simply toggles
    /// the current selection (NFR-005).
    pub fn row_action_confirm_toggle(&mut self) {
        let Some(pending) = self.row_action_confirm.as_mut() else {
            return;
        };
        pending.selected = if pending.selected == ROW_ACTION_CONFIRM_YES {
            ROW_ACTION_CONFIRM_NO
        } else {
            ROW_ACTION_CONFIRM_YES
        };
    }

    /// Whether the destructive row-action dialog currently has `Yes` selected.
    #[must_use]
    pub fn row_action_confirm_is_yes(&self) -> bool {
        self.row_action_confirm
            .as_ref()
            .is_some_and(|p| p.selected == ROW_ACTION_CONFIRM_YES)
    }

    /// Run the pending row action and close the dialog.
    ///
    /// Called by the `Yes` arm of the input dispatch. An agent-row toggle is
    /// re-checked against the live state first, so answering a dialog whose
    /// row moved on in the meantime mutates nothing (FR-069); the dispatches
    /// are spawned on the async runtime and never block the caller.
    pub fn row_action_confirm_accept(&mut self) {
        let Some(pending) = self.row_action_confirm.take() else {
            return;
        };
        // Read before the action is matched: a Delete answers it by deleting the
        // checkout as well as the session.
        let also_worktree = pending.also_worktree;
        let deletes = matches!(
            pending.action,
            RowAction::DeleteSession { .. }
                | RowAction::DeleteSessions { .. }
                | RowAction::DeleteProject { .. }
        );
        match pending.action {
            RowAction::DeleteSession { session_id, .. } => {
                let result = self.delete_session_by_id_with(&session_id, also_worktree);
                crate::sessions_sidebar_state::report(self, result);
            }
            RowAction::DeleteSessions { session_ids, .. } => {
                let result = self.delete_sessions_by_id(&session_ids);
                crate::sessions_sidebar_state::report(self, result);
            }
            RowAction::DeleteProject {
                project_id,
                name,
                contents,
                asks_sessions,
                round,
            } => {
                let shown = (&*contents, asks_sessions, round);
                let result = self.confirm_delete_project(&project_id, &name, shown);
                crate::sessions_sidebar_state::report(self, result);
            }
            RowAction::ResetSession { session_id, .. } => {
                let result = self.reset_session_by_id(&session_id);
                crate::sessions_sidebar_state::report(self, result);
            }
            RowAction::Agent { verb, target, .. } => {
                crate::agent_rows::perform(self, verb, &target);
                self.sidebar.dirty = true;
            }
            RowAction::RemoveAutofix {
                session_id,
                forge,
                host,
                repo,
                number,
                ..
            } => {
                self.remove_autofix_action(&session_id, (&forge, &host, &repo, number));
            }
        }
        if deletes {
            crate::clipboard::sweep_tool_images_in_background(&self.storage);
        }
    }

    /// Answer a Remove row action: stop watching the request and say so.
    ///
    /// The panel is re-read at once instead of at its next housekeeping tick,
    /// so the row being asked about is gone from the pane in the same frame
    /// the dialog closes. A binding that moved on in the meantime - already
    /// unbound, its session deleted, or replaced by a background bind - mutates
    /// nothing and reports that there was nothing to remove, so answering this
    /// dialog never unbinds a request the reader did not see.
    ///
    /// # Arguments
    ///
    /// * `session_id` - the bound session the request is watched for.
    /// * `expected` - the request the dialog named, as
    ///   `(forge, host, repo, number)`.
    fn remove_autofix_action(&mut self, session_id: &str, expected: (&str, &str, &str, u64)) {
        self.status = match self.remove_autofix_binding(session_id, Some(expected)) {
            Ok(Some(label)) => crate::status_text::autofix_removed(&label),
            Ok(None) => crate::status_text::AUTOFIX_BINDING_CHANGED.to_string(),
            Err(e) => crate::status_text::autofix(e),
        };
        self.refresh_autofix_panel();
    }

    /// Dismiss the destructive row-action dialog: the `No` option or `Esc`.
    /// Leaves the row untouched (FR-069) and only resets the dialog state.
    pub fn row_action_confirm_cancel(&mut self) {
        self.row_action_confirm = None;
    }
}

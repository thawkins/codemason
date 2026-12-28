//! What the windows of the sessions ask the main one for, and which of them has the
//! keyboard.
//!
//! Dependencies: `egui`, `codemason-app-core` for the requests, and
//! [`crate::panel_windows`] for the windows.

use codemason_app_core::app::MainOutcome;
use egui::ViewportId;

use super::Shell;
use super::actions::{pane_to_show, pane_to_tear_off};
use crate::dialogs;
use crate::dock::PaneId;

/// How the windows have called for the main one since it was drawn last.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub(super) enum MainCall {
    /// Not at all.
    #[default]
    None,
    /// It has asked for attention.
    Attention,
    /// It was brought to the front.
    Raised,
}

impl Shell {
    /// Do what the queues of the sessions have asked the main window for. That is
    /// later than the person wrote it, and they can be typing anywhere by now: the
    /// main window changes, but it only asks for attention and takes no keyboard.
    pub(super) fn run_queued_main_requests(&mut self, ctx: &egui::Context) {
        let was_blocked = dialogs::blocks_panel_windows(ctx, &self.app);
        self.runs_queued = true;
        let has_run = self.run_main_requests(ctx);
        self.runs_queued = false;
        if !has_run {
            return;
        }
        // Now, as perhaps no window is drawn that would do it.
        self.windows.follow_raised(ctx);
        if !was_blocked && dialogs::blocks_panel_windows(ctx, &self.app) {
            // Called for already, so the dialog does not raise it either.
            self.blocked_windows = true;
        }
    }

    /// Do in the main window what the windows of the sessions have asked it for.
    /// Call it when no session is entered. It needs no frame of the main window,
    /// which the desktop does not draw while it is minimized.
    ///
    /// # Returns
    ///
    /// Whether there was anything to do.
    pub(super) fn run_main_requests(&mut self, ctx: &egui::Context) -> bool {
        let Some(runtime) = self.runtime() else {
            return false;
        };
        self.settle_dialog_home(ctx);
        if self.dialog_home.is_some() {
            // The main window waits for that dialog, and so does what is asked of it.
            return false;
        }
        let selected = self.app.session.session_id.clone();
        let requests = self.app.take_main_requests();
        if requests.is_empty() {
            return false;
        }
        let had_dialog = dialogs::is_in_front(ctx, &self.app);
        // The rest of the word would be typed in the next session. This one still
        // is the selected one.
        self.prompt.stop_composing_in_main(ctx, &mut self.app);
        for request in requests {
            let outcome = runtime.block_on(self.app.run_main_request(request));
            // What it leaves to the shell names no session, so it is followed
            // before the next request selects another one.
            let is_in_window = self.follow_main_request(ctx);
            if outcome == MainOutcome::Shown && !is_in_window {
                self.raise_main_from_window(ctx);
            }
        }
        // What was typed or clicked until the next frame is for the session that was
        // selected before, and not for a question that nobody has seen.
        self.drops_input |= self.app.session.session_id != selected
            || (!had_dialog && dialogs::is_in_front(ctx, &self.app));
        ctx.request_repaint_of(ViewportId::ROOT);
        true
    }

    /// Bring to the front what a request for the main window has left to the shell.
    ///
    /// # Returns
    ///
    /// Whether that is in a window of its own, so that the main one is not needed.
    fn follow_main_request(&mut self, ctx: &egui::Context) -> bool {
        let mut is_in_window = self.raise_wanted_panels(ctx);
        self.follow_transcript_request(ctx);
        is_in_window |= self.follow_workflow_window_requests(ctx);
        self.follow_workflow_request(ctx);
        while let Some(action) = self.app.take_frontend_action() {
            self.run_action(ctx, &action);
            // The workflow of the tab gets a window. The tab itself has none.
            is_in_window |= pane_to_tear_off(&action) == Some(PaneId::Workflow);
            let pane = pane_to_show(&action).or_else(|| pane_to_tear_off(&action));
            is_in_window |= pane.is_some_and(|pane| self.windows.has_pane(pane));
        }
        is_in_window
    }

    /// Tell the App which session's window has the keyboard. Call it in every pass
    /// of every window.
    pub(super) fn note_focused_window(&mut self, ctx: &egui::Context) {
        let id = self.windows.focused_session(ctx);
        self.app.note_focused_window(id.as_deref());
    }
}

//! What the windows of the sessions ask the main one for, and which of them has the
//! keyboard.
//!
//! Dependencies: `egui`, `codemason-app-core` for the requests, and
//! [`crate::panel_windows`] for the windows.

use codemason_app_core::app::MainOutcome;
use egui::ViewportId;

use super::Shell;
use super::actions::pane_to_tear_off;
use crate::dock::PaneId;

impl Shell {
    /// Do in the main window what the windows of the sessions have asked it for.
    /// Call it when no session is entered. It needs no frame of the main window,
    /// which the desktop does not draw while it is minimized.
    pub(super) fn run_main_requests(&mut self, ctx: &egui::Context) {
        let Some(runtime) = self.runtime() else {
            return;
        };
        let selected = self.app.session.session_id.clone();
        let requests = self.app.take_main_requests();
        if requests.is_empty() {
            return;
        }
        for request in requests {
            let outcome = runtime.block_on(self.app.run_main_request(request));
            // What it leaves to the shell names no session, so it is followed
            // before the next request selects another one.
            let is_in_window = self.follow_main_request(ctx);
            if outcome == MainOutcome::Shown && !is_in_window {
                self.raise_main_from_window(ctx);
            }
        }
        if self.app.session.session_id != selected {
            // It was typed for the session that was selected before.
            self.waiting_for_tab.clear();
            self.prompt.drop_deferred();
        }
        ctx.request_repaint_of(ViewportId::ROOT);
    }

    /// Bring to the front what a request for the main window has left to the shell.
    ///
    /// # Returns
    ///
    /// Whether that is in a window of its own, so that the main one is not needed.
    fn follow_main_request(&mut self, ctx: &egui::Context) -> bool {
        let mut is_in_window = self.raise_wanted_panels(ctx);
        self.follow_transcript_request(ctx);
        let has_workflow = self.windows.has_pane(PaneId::Workflow);
        is_in_window |= has_workflow && self.app.is_workflow_tab_wanted();
        self.follow_workflow_request(ctx);
        while let Some(action) = self.app.take_frontend_action() {
            self.run_action(ctx, &action);
            let pane = match action.as_str() {
                "view.workflow" => Some(PaneId::Workflow),
                action => pane_to_tear_off(action),
            };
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

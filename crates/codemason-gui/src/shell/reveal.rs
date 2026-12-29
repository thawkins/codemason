//! Going to a session or a workflow run in the window that shows it.
//!
//! The session map asks for a session ([`App::request_reveal`]), and it can be drawn
//! in the dock or in a window of its own, also while the desktop does not draw the
//! main window. A session with a window is shown there and nowhere else, so that
//! window comes to the front and the main one stays as it is. Any other one is
//! selected in the main window.
//!
//! A workflow run is asked for as well ([`App::request_run_reveal`]). The window of a
//! workflow that has it open comes to the front, else the main one with the run in the
//! Workflow tab. Nothing is answered, approved or acknowledged. A loop goes on when the
//! map asked for that ([`App::request_loop_resume`]), once its session is shown.
//!
//! Dependencies: `egui`, `codemason-app-core` for the sessions, [`crate::dialogs`]
//! and [`crate::panel_windows`].
//!
//! [`App::request_reveal`]: codemason_app_core::app::App::request_reveal
//! [`App::request_run_reveal`]: codemason_app_core::app::App::request_run_reveal
//! [`App::request_loop_resume`]: codemason_app_core::app::App::request_loop_resume

use std::time::Instant;

use codemason_app_core::sessions_sidebar_state;
use egui::ViewportId;

use super::Shell;
use crate::dialogs;
use crate::panel_windows::WindowKey;

impl Shell {
    /// Go to the session or the workflow run that the map has asked for, if there is
    /// one. Call it after the map is drawn, when no session or workflow is entered.
    pub(super) fn follow_reveal_request(&mut self, ctx: &egui::Context) {
        if let Some(id) = self.app.take_reveal_request() {
            self.reveal_session(ctx, &id);
        }
        if let Some(id) = self.app.take_loop_resume_request()
            && self.reveal_session(ctx, &id)
        {
            self.app.resume_shown_loop(&id);
            // The card goes at once, also while the map is paused.
            self.app.read_session_map(Instant::now());
            ctx.request_repaint();
        }
        if let Some(run) = self.app.take_run_reveal_request() {
            self.reveal_run(ctx, &run);
        }
    }

    /// Bring the window to the front that shows the session `id`. One without a window
    /// of its own is selected in the main window, with its transcript in front. While a
    /// dialog waits for an answer, only the window that shows it comes to the front.
    ///
    /// The status line says so when the session does not exist any more, and the map
    /// reads the sessions again.
    ///
    /// Returns whether the session is shown.
    pub(super) fn reveal_session(&mut self, ctx: &egui::Context, id: &str) -> bool {
        self.settle_dialog_home(ctx);
        if dialogs::blocks_panel_windows(ctx, &self.app) {
            self.raise_dialog_home(ctx);
            return false;
        }
        let window = WindowKey::Session(id.to_string());
        if self.is_there(&window) {
            self.windows.raise(ctx, &window);
            return true;
        }
        self.reveal_in_main(ctx, id)
    }

    /// Bring the workflow window to the front that has the run `run` open, and show the
    /// run there. Without one, the main window comes with the run in the Workflow tab.
    /// While a dialog waits for an answer, only the window that shows it comes.
    ///
    /// The tab works for the selected session: its folder, and where a run asks. So the
    /// session of the run is selected first, but not one with a window of its own, which
    /// is shown nowhere else. If that session is gone, the run is shown all the same.
    fn reveal_run(&mut self, ctx: &egui::Context, run: &str) {
        self.settle_dialog_home(ctx);
        if dialogs::blocks_panel_windows(ctx, &self.app) {
            self.raise_dialog_home(ctx);
            return;
        }
        if self.app.call_window_with_run(run) {
            self.follow_workflow_window_requests(ctx);
            return;
        }
        let before = self.app.session.session_id.clone();
        if let Some(id) = self.app.session_of_waiting_run(run)
            && !self.is_there(&WindowKey::Session(id.clone()))
        {
            self.select_in_main(ctx, &id);
        }
        self.app.go_to_workflow_run(run);
        // The map can be in a window of its own.
        ctx.request_repaint_of(ViewportId::ROOT);
        self.follow_workflow_request(ctx);
        self.show_main(ctx, before);
    }

    /// Select the session `id` in the main window and bring that to the front.
    ///
    /// Returns whether it is selected.
    fn reveal_in_main(&mut self, ctx: &egui::Context, id: &str) -> bool {
        let before = self.app.session.session_id.clone();
        let is_selected = self.select_in_main(ctx, id);
        if is_selected {
            self.show_main(ctx, before);
        }
        is_selected
    }

    /// Select the session `id` in the main window, with its transcript in front. If that
    /// fails, the status line says why.
    ///
    /// Returns whether it is selected.
    fn select_in_main(&mut self, ctx: &egui::Context, id: &str) -> bool {
        // The rest of the word would be typed in the next session.
        self.prompt.stop_composing_in_main(ctx, &mut self.app);
        ctx.request_repaint_of(ViewportId::ROOT);
        if let Err(err) = self.app.switch_to_session(id) {
            self.app.status = codemason_app_core::status_text::session_refused(err);
            // The map shows a session that is gone.
            self.app.sidebar.dirty = true;
            self.app.read_session_map(Instant::now());
            ctx.request_repaint();
            return false;
        }
        // A person who has the keyboard in the session list would stay there.
        sessions_sidebar_state::unfocus(&mut self.app);
        self.follow_transcript_request(ctx);
        true
    }

    /// Bring the main window to the front, in which the session `before` was selected.
    fn show_main(&mut self, ctx: &egui::Context, before: Option<String>) {
        self.windows.raise_main(ctx);
        if ctx.viewport_id() != ViewportId::ROOT {
            // What was typed there until its next frame is for the session before.
            self.drops_input |= self.app.session.session_id != before;
        }
    }
}

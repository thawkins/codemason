//! Going to a session in the window that shows it.
//!
//! The session map asks for a session ([`App::request_reveal`]), and it can be drawn
//! in the dock or in a window of its own, also while the desktop does not draw the
//! main window. A session with a window is shown there and nowhere else, so that
//! window comes to the front and the main one stays as it is. Any other one is
//! selected in the main window. Nothing is answered, resumed or acknowledged.
//!
//! Dependencies: `egui`, `codemason-app-core` for the sessions, [`crate::dialogs`]
//! and [`crate::panel_windows`].
//!
//! [`App::request_reveal`]: codemason_app_core::app::App::request_reveal

use std::time::Instant;

use codemason_app_core::sessions_sidebar_state;
use egui::ViewportId;

use super::Shell;
use super::main_requests::MainCall;
use crate::dialogs;
use crate::panel_windows::WindowKey;

impl Shell {
    /// Go to the session that the map has asked for, if there is one. Call it after
    /// the map is drawn, when no session is entered.
    pub(super) fn follow_reveal_request(&mut self, ctx: &egui::Context) {
        if let Some(id) = self.app.take_reveal_request() {
            self.reveal_session(ctx, &id);
        }
    }

    /// Bring the window to the front that shows the session `id`. One without a window
    /// of its own is selected in the main window, with its transcript in front. While a
    /// dialog waits for an answer, only the window that shows it comes to the front.
    ///
    /// The status line says so when the session does not exist any more, and the map
    /// reads the sessions again.
    pub(super) fn reveal_session(&mut self, ctx: &egui::Context, id: &str) {
        self.settle_dialog_home(ctx);
        if dialogs::blocks_panel_windows(ctx, &self.app) {
            self.raise_dialog_home(ctx);
            return;
        }
        let window = WindowKey::Session(id.to_string());
        if self.is_there(&window) {
            self.windows.raise(ctx, &window);
        } else {
            self.reveal_in_main(ctx, id);
        }
    }

    /// Select the session `id` in the main window and bring that to the front.
    fn reveal_in_main(&mut self, ctx: &egui::Context, id: &str) {
        let selected = self.app.session.session_id.clone();
        // The rest of the word would be typed in the next session.
        self.prompt.stop_composing_in_main(ctx, &mut self.app);
        ctx.request_repaint_of(ViewportId::ROOT);
        if let Err(err) = self.app.switch_to_session(id) {
            self.app.status = format!("[warn] session: {err}");
            // The map shows a session that is gone.
            self.app.sidebar.dirty = true;
            self.app.read_session_map(Instant::now());
            ctx.request_repaint();
            return;
        }
        // A person who has the keyboard in the session list would stay there.
        sessions_sidebar_state::unfocus(&mut self.app);
        self.follow_transcript_request(ctx);
        self.windows.raise_main(ctx);
        if ctx.viewport_id() != ViewportId::ROOT {
            // Once, also when it is not drawn for a while.
            self.main_call_state = MainCall::Raised;
            // What was typed there until its next frame is for the session before.
            self.drops_input |= self.app.session.session_id != selected;
        }
    }
}

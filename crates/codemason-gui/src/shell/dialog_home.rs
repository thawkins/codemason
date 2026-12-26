//! Which window shows the dialog that exists once in the App.
//!
//! A dialog opens in the window where the person asked for it, its home, and what
//! is chosen there is for the session of that window. Every other window waits: it
//! is dimmed, takes no key, and says where the answer is wanted. A dialog that
//! comes up by itself is in the main window. The questions of a session are none of
//! this: each is asked in the window of its session, and stops only that.
//!
//! Dependencies: `egui`, `codemason-app-core` for who opened a dialog,
//! [`crate::dialogs`] and [`crate::panel_windows`].

use egui::ViewportId;

use super::Shell;
use super::main_requests::MainCall;
use crate::dialogs::{self, Front};
use crate::panel_windows::{WAITING, WindowKey};

impl Shell {
    /// Whether the window of `key`, or the main one for `None`, can only be looked
    /// at, because a dialog is open in another one. Call it when no session is
    /// entered.
    pub(super) fn waits_for_dialog(&self, ctx: &egui::Context, key: Option<&WindowKey>) -> bool {
        self.dialog_home.as_ref() != key && dialogs::blocks_other_windows(ctx, &self.app)
    }

    /// Forget the home of a dialog that is closed, and move an open one to the main
    /// window when its home is gone.
    pub(super) fn settle_dialog_home(&mut self, ctx: &egui::Context) {
        let Some(home) = &self.dialog_home else {
            return;
        };
        if !dialogs::blocks_other_windows(ctx, &self.app) {
            self.dialog_home = None;
        } else if !self.is_there(home) {
            self.leave_dialog_home(ctx, false);
        }
    }

    /// Whether the window of `key` is open and stays so.
    fn is_there(&self, key: &WindowKey) -> bool {
        let is_closed = self.closed_windows.iter().any(|it| it.key == *key);
        let has_session = match key {
            WindowKey::Session(id) => self.app.has_session_window(id),
            WindowKey::Panel(_) => true,
        };
        has_session && !is_closed && self.windows.contains(key)
    }

    /// Let the main window show the open dialog. It comes to the front if a person
    /// has closed the window that showed it (`by_person`), else it only asks for
    /// attention.
    fn leave_dialog_home(&mut self, ctx: &egui::Context, by_person: bool) {
        self.dialog_home = None;
        // Nobody has seen it there.
        self.drops_input = true;
        self.blocked_windows = true;
        if by_person {
            self.main_call_state = MainCall::Raised;
            self.windows.raise_main(ctx);
        } else {
            self.windows.call_for_main(ctx);
        }
        ctx.request_repaint_of(ViewportId::ROOT);
    }

    /// The window of `key` closes: a dialog that it shows moves to the main one.
    pub(super) fn close_dialog_home(
        &mut self,
        ctx: &egui::Context,
        key: &WindowKey,
        by_person: bool,
    ) {
        if self.dialog_home.as_ref() == Some(key) && dialogs::blocks_other_windows(ctx, &self.app) {
            self.leave_dialog_home(ctx, by_person);
        }
    }

    /// A key or a click in the window of `key` has opened a dialog, so it is there.
    pub(super) fn open_dialog_home(&mut self, key: &WindowKey) {
        self.dialog_home = Some(key.clone());
    }

    /// Show the dialog that a session has opened between two frames, such as with a
    /// queued command, in the window of that session. The person can be typing
    /// anywhere, so that window only asks for attention.
    pub(super) fn follow_dialog_opener(&mut self, ctx: &egui::Context) {
        let Some(id) = self.app.take_dialog_opener() else {
            return;
        };
        let key = WindowKey::Session(id);
        let is_open = dialogs::app_dialog(&self.app).is_some();
        // One that was open before is over it, and has its place already.
        let is_first = self.dialog_home.is_none() && !dialogs::overlay_open(ctx);
        if !is_open || !is_first || !self.is_there(&key) {
            return;
        }
        self.windows.call_for(ctx, &key);
        // Now, as perhaps no window is drawn that would do it.
        self.windows.follow_raised(ctx);
        self.dialog_home = Some(key);
        // It is called for already, so nothing else comes to the front.
        self.blocked_windows = true;
    }

    /// Bring the window to the front that shows the dialog.
    pub(super) fn raise_dialog_home(&mut self, ctx: &egui::Context) {
        match self.dialog_home.clone() {
            Some(home) => self.windows.raise(ctx, &home),
            None => self.windows.raise_main(ctx),
        }
    }

    /// What the windows say that wait for the open dialog.
    pub(super) fn waiting_text(&mut self) -> String {
        match self.dialog_home.clone() {
            Some(home) => format!("Waiting for an answer in \"{}\"", self.title_of(&home)),
            None => WAITING.to_string(),
        }
    }

    /// What is in front of the main window, or `None` while it waits for another one.
    pub(super) fn front_of_main(&self, ctx: &egui::Context) -> Option<Front> {
        if self.waits_for_dialog(ctx, None) {
            return None;
        }
        Front::of(ctx, &self.app)
    }

    /// Tell the App whether an overlay is open, which it does not know: queued
    /// commands wait for that.
    pub(super) fn note_overlays(&mut self, ctx: &egui::Context) {
        let is_open = dialogs::overlay_open(ctx);
        self.app.note_frontend_dialog(is_open);
        if std::mem::replace(&mut self.had_overlay, is_open) && !is_open {
            ctx.request_repaint_of(ViewportId::ROOT);
        }
    }
}

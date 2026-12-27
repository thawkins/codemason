//! Which window shows the dialog that exists once in the App.
//!
//! A dialog opens in the window where the person asked for it, its home, and what
//! is chosen there is for the session of that window. Every other window waits: it
//! is dimmed, takes no key, and says where the answer is wanted. A dialog that
//! comes up by itself is in the main window. When the home closes, the dialog moves
//! there, but one that is bound to its session closes unless the main window shows
//! that same session: it would act on another one. The questions of a session are none
//! of this: each is asked in the window of its session, and stops only that.
//!
//! Dependencies: `egui`, `codemason-app-core` for who opened a dialog,
//! [`crate::dialogs`] and [`crate::panel_windows`].

use codemason_app_core::app::DialogOpener;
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

    /// Bring the home in line with what is open: close the dialogs that are bound to a
    /// session which is not shown there any more, forget the home of a dialog that is
    /// closed, and move an open one to the main window when its home is gone. Call it
    /// when no session is entered.
    pub(super) fn settle_dialog_home(&mut self, ctx: &egui::Context) {
        self.follow_dialog_opener(ctx);
        let is_gone = self
            .dialog_home
            .as_ref()
            .is_some_and(|it| !self.is_there(it));
        let home = self.dialog_home.clone().filter(|_| !is_gone);
        self.close_dialogs_of_others(ctx, home.as_ref());
        if self.dialog_home.is_none() {
            return;
        }
        if !dialogs::blocks_other_windows(ctx, &self.app) {
            self.dialog_home = None;
        } else if is_gone {
            self.leave_dialog_home(ctx, false);
        }
    }

    /// Close the dialogs that are bound to another session than the one that the window
    /// of `home` shows, or the main one for `None`.
    fn close_dialogs_of_others(&mut self, ctx: &egui::Context, home: Option<&WindowKey>) {
        let shown = match home {
            Some(WindowKey::Session(id)) => Some(id.clone()),
            Some(WindowKey::Panel(_) | WindowKey::Workflow(_)) | None => {
                self.app.session.session_id.clone()
            }
        };
        let is_open = dialogs::has_app_overlay(ctx);
        self.app.note_frontend_dialog(is_open, shown.as_deref());
        if self.app.close_dialogs_of_other_sessions(shown.as_deref()) {
            dialogs::close_bound_overlays(ctx);
        }
    }

    /// Whether the window of `key` is open and stays so.
    pub(super) fn is_there(&self, key: &WindowKey) -> bool {
        let is_closed = self.closed_windows.iter().any(|it| it.key == *key);
        let has_content = match key {
            WindowKey::Session(id) => self.app.has_session_window(id),
            WindowKey::Workflow(id) => self.app.workflow_windows().contains(id),
            WindowKey::Panel(_) => true,
        };
        has_content && !is_closed && self.windows.contains(key)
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

    /// The window of `key` closes: a dialog that it shows moves to the main one, or
    /// closes if it is bound to a session that is not shown there.
    pub(super) fn close_dialog_home(
        &mut self,
        ctx: &egui::Context,
        key: &WindowKey,
        by_person: bool,
    ) {
        if self.dialog_home.as_ref() != Some(key) {
            return;
        }
        self.close_dialogs_of_others(ctx, None);
        if dialogs::blocks_other_windows(ctx, &self.app) {
            self.leave_dialog_home(ctx, by_person);
        } else {
            self.dialog_home = None;
        }
    }

    /// A key or a click in the window of `key` has opened a dialog, so it is there.
    pub(super) fn open_dialog_home(&mut self, ctx: &egui::Context, key: &WindowKey) {
        self.dialog_home = Some(key.clone());
        // It notes for which session the dialog is.
        self.settle_dialog_home(ctx);
    }

    /// Show the dialog that a session has opened between two frames, such as with a
    /// queued command, in the window of that session. The person can be typing
    /// anywhere, so that window only asks for attention.
    fn follow_dialog_opener(&mut self, ctx: &egui::Context) {
        let Some(opener) = self.app.take_dialog_opener() else {
            return;
        };
        // One that was open before is over it, and has its place already.
        let is_first = self.dialog_home.is_none() && !dialogs::has_app_overlay(ctx);
        if !self.app.has_app_dialog() || !is_first {
            return;
        }
        let home = match opener {
            DialogOpener::Main => None,
            // It can be closed by now, and the dialog is in the main window then.
            DialogOpener::Window(id) => {
                Some(WindowKey::Session(id)).filter(|key| self.is_there(key))
            }
        };
        match home {
            None => self.windows.call_for_main(ctx),
            Some(key) => {
                self.windows.call_for(ctx, &key);
                self.dialog_home = Some(key);
            }
        }
        // Now, as perhaps no window is drawn that would do it.
        self.windows.follow_raised(ctx);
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
    pub(super) fn waiting_text(&mut self, ctx: &egui::Context) -> String {
        match self.dialog_home.clone() {
            Some(home) => format!("Waiting for an answer in \"{}\"", self.title_of(ctx, &home)),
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
        self.settle_dialog_home(ctx);
        let is_open = dialogs::has_app_overlay(ctx);
        if std::mem::replace(&mut self.had_overlay, is_open) && !is_open {
            ctx.request_repaint_of(ViewportId::ROOT);
        }
    }
}

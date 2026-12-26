//! Which session a dialog was opened in, and what waits while one is open.
//!
//! Most dialogs exist once in the [`App`], so all windows share them. One that a
//! window's session has opened belongs in that window: its choice is for that
//! session. The frontend sees what a key or a click has opened, but not what a
//! queued command or a late result opens between two frames, so the swap of the
//! session (`session_windows.rs`) notes that here.
//!
//! The questions of a session ([`SessionView::permission_queue`] and others) are no
//! such dialogs: each belongs to its session wherever that is shown.
//!
//! [`SessionView::permission_queue`]: super::session_view::SessionView::permission_queue

use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex, PoisonError};

use super::App;
use super::session_windows::Screen;

/// The files that windows have asked the research viewer for, each with the session
/// that asked. The event that brings a file does not name one.
#[derive(Debug, Clone, Default)]
pub(super) struct ResearchAskers(Arc<Mutex<Vec<(PathBuf, String)>>>);

impl ResearchAskers {
    /// Note that the session `id` has asked for the file at `path`. Call it before
    /// the file is announced.
    pub(super) fn note(&self, path: &Path, id: &str) {
        let mut askers = self.0.lock().unwrap_or_else(PoisonError::into_inner);
        askers.push((path.to_path_buf(), id.to_string()));
    }

    /// Take the session that has asked for the file at `path` first.
    fn take(&self, path: &Path) -> Option<String> {
        let mut askers = self.0.lock().unwrap_or_else(PoisonError::into_inner);
        let index = askers.iter().position(|(asked, _)| asked == path)?;
        Some(askers.remove(index).1)
    }
}

/// Where a dialog was opened.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum DialogOpener {
    /// In the main window, for the selected session.
    Main,
    /// In the window of the session with this full id.
    Window(String),
}

impl App {
    /// Whether the current session is the selected one, on the main window's side,
    /// and is shown in a window of its own. Its questions are asked and answered
    /// there.
    ///
    /// # Returns
    ///
    /// `false` also while that window's session is entered.
    #[must_use]
    pub fn is_shown_in_own_window(&self) -> bool {
        self.session_windows.screen == Screen::Main
            && self
                .session
                .session_id
                .as_deref()
                .is_some_and(|id| self.has_session_window(id))
    }

    /// Take where a dialog was opened since the last call, by something else than a key
    /// or a click there.
    ///
    /// # Returns
    ///
    /// The dialog can be closed again by now.
    pub fn take_dialog_opener(&mut self) -> Option<DialogOpener> {
        self.session_windows.dialog_opener.take()
    }

    /// Note that a session's window leaves its session, or that a queued command has
    /// run. When a dialog is open that was not before, that has opened it.
    pub(super) fn note_dialog_opener(&mut self, had_dialog: bool) {
        if had_dialog || !self.has_app_dialog() {
            return;
        }
        let opener = match &self.session_windows.screen {
            Screen::Main => DialogOpener::Main,
            Screen::Window(id) => DialogOpener::Window(id.clone()),
            Screen::Hidden => return,
        };
        self.session_windows.dialog_opener = Some(opener);
    }

    /// Whether the next queued command waits until the open dialog is closed. It
    /// could open one itself, and that would take the place of the other one, in the
    /// window of another session.
    pub(super) fn queue_waits_for_dialog(&mut self) -> bool {
        let waits = !self.session_windows.is_empty()
            && self.next_queued_is_command()
            && self.is_dialog_open();
        self.session_windows.queue_waits_for_dialog |= waits;
        waits
    }

    /// Whether a queue can go on now that waited for a dialog to close.
    pub(super) fn has_queue_after_dialog(&self) -> bool {
        self.session_windows.queue_waits_for_dialog && !self.is_dialog_open()
    }

    /// Every queue is looked at now: those that still wait say so again.
    pub(super) fn forget_queue_waits(&mut self) {
        self.session_windows.queue_waits_for_dialog = false;
    }

    /// Whether a dialog of the App or of the frontend is open.
    fn is_dialog_open(&self) -> bool {
        self.session_windows.has_frontend_dialog || self.has_app_dialog()
    }

    /// Show a research file in the viewer: in the window of the session that asked
    /// for it, if it has one, else in the main window.
    pub(super) fn show_research_file(&mut self, name: &str, path: &Path, markdown: &str) {
        let asker = self.session_windows.research_askers.take(path);
        let asker = asker.filter(|id| self.has_session_window(id));
        let show = |app: &mut Self| app.on_open_research_view(name, path, markdown);
        match asker {
            Some(id) => {
                self.with_open_session(&id, show);
            }
            None => show(self),
        }
    }
}

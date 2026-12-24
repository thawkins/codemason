//! Which side panels a frontend shows in windows of their own, so that they
//! stay as fresh as a panel whose `show_*` flag is set.
//!
//! A torn-off panel has no flag: the flags are exclusive and drive the dock
//! and the keys of the main window. The frontend says which panels have a
//! window through [`App::note_panels_in_windows`].

use crate::app::App;

/// The side panels that a frontend shows in windows of their own.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct PanelsInWindows {
    /// The Context panel has a window.
    pub context: bool,
    /// The Auto-fix panel has a window.
    pub autofix: bool,
    /// The Log panel has a window.
    pub log: bool,
}

impl App {
    /// Record which panels have a window of their own. Call it in every frame.
    /// A panel that has just got a window is refreshed.
    ///
    /// # Arguments
    ///
    /// * `now` - the panels that have a window in this frame.
    pub fn note_panels_in_windows(&mut self, now: PanelsInWindows) {
        let before = std::mem::replace(&mut self.panels_in_windows, now);
        if now.context && !before.context {
            self.schedule_context_snapshot_refresh();
        }
        if now.autofix && !before.autofix {
            self.autofix_panel_read_at = None;
            self.refresh_autofix_panel();
        }
        // A shown Log panel already feeds the spool: its history is there.
        if now.log && !before.log && !self.show_log {
            self.spool_log_window_history();
        }
    }

    /// Whether the Context panel is on screen: its flag is set or it has a window.
    pub(crate) fn context_panel_open(&self) -> bool {
        self.show_context_panel || self.panels_in_windows.context
    }

    /// Whether the Auto-fix panel is on screen: its flag is set or it has a window.
    pub(crate) fn autofix_panel_open(&self) -> bool {
        self.show_autofix_panel || self.panels_in_windows.autofix
    }

    /// Whether the Log panel is on screen: its flag is set or it has a window.
    pub(crate) fn log_panel_open(&self) -> bool {
        self.show_log || self.panels_in_windows.log
    }
}

//! The menu of a fixed tab, opened by a right click on it, whose entry shows the
//! tab's pane, or the selected session, in a window of its own.
//!
//! Dependencies: `egui`, [`crate::dock_tabs`] for the menu and where the tabs are,
//! and [`crate::panel_windows`] for where a window opens.

use super::Shell;
use crate::dialogs;
use crate::dock::PaneId;
use crate::dock_tabs;
use crate::keys::take_keyboard_input;
use crate::palette::Palette;
use crate::panel_windows::TearOff;

impl Shell {
    /// Do what a tab has asked for: show its pane in a window of its own, or for the
    /// transcript the selected session, and for the workflow what is open in the tab. A
    /// pane or session that has a window is raised. The session
    /// gets none while a dialog or a question is in front, which can have come up since
    /// it was asked for.
    pub(super) fn open_own_window(&mut self, ctx: &egui::Context, tear: TearOff) {
        if tear.pane == PaneId::Messages {
            if !dialogs::replaces_tab_menu(ctx, &self.app) {
                self.tear_off_transcript(ctx, tear.pointer);
            }
        } else if tear.pane == PaneId::Workflow {
            self.tear_off_workflow(ctx, tear.pointer);
        } else {
            self.tear_off(ctx, tear);
        }
    }

    /// Open the menu of a fixed tab where it was right-clicked, and draw it. It
    /// closes when a dialog opens or its tab goes away.
    pub(super) fn show_tab_menu(&mut self, ctx: &egui::Context, palette: &Palette) {
        if let Some(at) = dock_tabs::take_strip_right_click(ctx) {
            // egui has not seen the press, which would close an open menu.
            egui::Popup::close_all(ctx);
            let is_at = |pane: &PaneId| {
                self.layout.contains(pane)
                    && dock_tabs::tab_rect(ctx, *pane).is_some_and(|tab| tab.contains(at))
            };
            let mut fixed = PaneId::ALL.into_iter().filter(|pane| pane.is_fixed_tab());
            let tab = fixed.find(is_at);
            dock_tabs::set_menu(ctx, tab.map(|pane| (pane, at)));
        }
        let Some((pane, at)) = dock_tabs::open_menu(ctx) else {
            return;
        };
        let is_drawn = self.layout.contains(&pane) && dock_tabs::tab_rect(ctx, pane).is_some();
        if !is_drawn || dialogs::replaces_tab_menu(ctx, &self.app) {
            dock_tabs::set_menu(ctx, None);
        } else if dock_tabs::menu_ui(ctx, at, palette) {
            let pointer = None;
            self.open_own_window(ctx, TearOff { pane, pointer });
        }
    }

    /// Take what is typed while the menu of a fixed tab is open, before anything
    /// else reads it. `Enter` chooses the entry. `Esc` closes the menu, and does
    /// not stop the running turn. The other keys do nothing.
    pub(super) fn take_tab_menu_keys(&mut self, ctx: &egui::Context) {
        let Some((pane, _)) = dock_tabs::open_menu(ctx) else {
            return;
        };
        if dialogs::replaces_tab_menu(ctx, &self.app) {
            return;
        }
        if ctx.input(|i| i.key_pressed(egui::Key::Escape)) {
            dock_tabs::escape_menu(ctx);
        } else if ctx.input(|i| i.key_pressed(egui::Key::Enter)) {
            dock_tabs::set_menu(ctx, None);
            let pointer = None;
            self.open_own_window(ctx, TearOff { pane, pointer });
        }
        self.prompt.stop_composing(ctx, &mut self.app);
        ctx.input_mut(|input| drop(take_keyboard_input(input)));
    }
}

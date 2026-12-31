//! The panels in windows of their own: how a tab leaves the dock and comes back,
//! and how its window is drawn. What all windows have in common is in
//! `super::windows`.
//!
//! What a panel shows is drawn by [`panel_body`] wherever it is.
//!
//! Dependencies: `egui`, `codemason-app-core` for the App, [`crate::panel_windows`]
//! for the list of the windows, and the panels of [`crate::panels`].

use codemason_app_core::app::App;
use codemason_app_core::input_event::{Key, KeyInput, Modifiers};
use codemason_app_core::sessions_sidebar_state;
use craft_window::policy::Frame;
use egui::Event;

use super::Shell;
use super::input::KeysFrom;
use super::windows::{is_typed, waiting_note};
use crate::dialogs;
use crate::dock::{self, PaneId};
use crate::keys::{Focus, take_keyboard_input};
use crate::material::sheet;
use crate::metrics::space;
use crate::palette::{Palette, rgb};
use crate::panel_windows::{TearOff, forget_old_focus, viewport_id};
use crate::panels::workflow_tab::workflow_tab_ui;
use crate::panels::{autofix, context, diff, log, memory, prompt, session_map, sessions, tasks};
use crate::platform::clipboard;
use crate::ribbon::window_strip_ui;
use crate::title_bar;

impl Shell {
    /// Show a pane in a window of its own, or raise the window it has. Its tab
    /// leaves the dock.
    ///
    /// Nothing happens for a pane that cannot have one
    /// ([`PaneId::can_tear_off`]), nor for the diff while none is open.
    ///
    /// # Arguments
    ///
    /// * `ctx` - the context of the main window.
    /// * `tear` - the pane, and where the window opens.
    pub fn tear_off(&mut self, ctx: &egui::Context, tear: TearOff) {
        let pane = tear.pane;
        if !pane.can_tear_off() {
            return;
        }
        if pane == PaneId::Diff && !self.app.diff_pane.shown {
            self.app.status = codemason_app_core::status_text::NO_DIFF_OPEN.to_string();
            return;
        }
        self.windows.open(ctx, &pane.into(), tear.pointer);
        // The flag is for the docked tab: another one is in front there now.
        dock::set_flag(&mut self.app, pane, false);
        if self.came_back == Some(pane) {
            self.came_back = None;
        }
        ctx.request_repaint();
    }

    /// Close the window of a pane and put its tab back where it was, in front.
    /// Nothing happens for a pane without a window.
    ///
    /// # Arguments
    ///
    /// * `ctx` - the context of the main window.
    /// * `pane` - the pane.
    pub fn bring_back(&mut self, ctx: &egui::Context, pane: PaneId) {
        if !self.windows.has_pane(pane) {
            return;
        }
        self.windows.remove(&pane.into());
        if dialogs::session_menu::home(ctx) == viewport_id(pane) {
            // Nothing would draw it, and it would keep the keys.
            self.app.sidebar.menu = None;
        }
        if pane.is_left_tab() || pane == PaneId::Sessions {
            // As after a click on its tab.
            sessions_sidebar_state::unfocus(&mut self.app);
            self.came_back = Some(pane);
        }
        self.sync_panes(ctx);
        self.bring_to_front(ctx, pane);
        ctx.request_repaint();
    }

    /// Bring the window of `pane` to the front, if it has one. While a dialog
    /// waits, that is the window which shows it, mostly the main one.
    pub(super) fn raise_panel(&mut self, ctx: &egui::Context, pane: PaneId) {
        if !self.windows.has_pane(pane) {
            return;
        }
        let is_blocked = dialogs::blocks_panel_windows(ctx, &self.app);
        if self.runs_queued {
            if is_blocked {
                self.raise_main_from_window(ctx);
            } else {
                self.windows.call_for(ctx, &pane.into());
            }
        } else if is_blocked {
            self.raise_dialog_home(ctx);
        } else {
            self.windows.raise(ctx, &pane.into());
        }
    }

    /// Raise the windows of the panels that a shortcut or a command has turned
    /// on. The flags are for the docked tabs, so the tab that was in front there
    /// gets its flag back, which the shortcut has turned off.
    ///
    /// # Returns
    ///
    /// Whether there was one.
    pub(super) fn raise_wanted_panels(&mut self, ctx: &egui::Context) -> bool {
        let mut is_raised = self.raise_wanted_list(ctx);
        for pane in PaneId::LEFT_TABS {
            if self.windows.has_pane(pane) && dock::pane_is_flag_set(&self.app, pane) {
                self.raise_panel(ctx, pane);
                dock::set_flag(&mut self.app, pane, false);
                is_raised = true;
            }
        }
        let front = self.left_tab_shown;
        if let Some(front) = front.filter(|pane| is_raised && !self.windows.has_pane(*pane)) {
            dock::set_flag(&mut self.app, front, true);
        }
        is_raised
    }

    /// Raise the window of the session list when the list has been given the keyboard
    /// (`Alt+S`). The same key hides a list that has it. One in a window stays, and with
    /// it the left column of the main window.
    ///
    /// # Returns
    ///
    /// Whether it was raised.
    fn raise_wanted_list(&mut self, ctx: &egui::Context) -> bool {
        let mut is_wanted = false;
        if self.windows.has_pane(PaneId::Sessions) {
            if !self.app.sidebar.visible {
                sessions_sidebar_state::toggle(&mut self.app);
                is_wanted = true;
            }
            is_wanted |= self.app.sidebar.focused && !self.list_had_keys;
        }
        self.list_had_keys = self.app.sidebar.focused;
        if is_wanted {
            self.raise_panel(ctx, PaneId::Sessions);
        }
        is_wanted
    }

    /// Whether a key that is pressed in the window of the session list is for the list
    /// or its menu.
    pub(super) fn list_has_keys(&self) -> bool {
        match dialogs::active(&self.app) {
            None => self.app.sidebar.focused,
            Some(dialog) => dialog == dialogs::ActiveDialog::SessionMenu,
        }
    }

    /// For each pane, whether the App shows it in the main window, and whether it
    /// gets the keys there.
    pub(super) fn shown_in_main(&self) -> [(bool, bool); PaneId::ALL.len()] {
        PaneId::ALL.map(|pane| {
            if self.windows.has_pane(pane) {
                return (false, false);
            }
            let is_shown = dock::pane_is_flag_set(&self.app, pane)
                || (pane == PaneId::Sessions && self.app.sidebar.visible)
                || (pane == PaneId::Diff && self.app.diff_pane.shown);
            (is_shown, dock::pane_takes_keys(&self.app, pane))
        })
    }

    /// Raise the main window if a panel is shown there now, or gets the keys, that
    /// was not in `before` ([`Self::shown_in_main`]).
    pub(super) fn raise_main_for_new_panels(
        &mut self,
        ctx: &egui::Context,
        before: [(bool, bool); PaneId::ALL.len()],
    ) {
        let mut panes = before.into_iter().zip(self.shown_in_main());
        if panes.any(|(before, after)| (after.0 && !before.0) || (after.1 && !before.1)) {
            self.windows.raise_main(ctx);
        }
    }

    /// Take the keyboard from the session list when something is typed in a window,
    /// as a press outside the list does. It would get the keys otherwise.
    pub(super) fn leave_session_list(&mut self, ctx: &egui::Context) {
        if ctx.input(|i| i.events.iter().any(is_typed))
            && self.app.sidebar.focused
            && !dialogs::is_in_front(ctx, &self.app)
        {
            sessions_sidebar_state::unfocus(&mut self.app);
            // A shortcut that gives it back at once is noticed.
            self.list_had_keys = false;
        }
    }

    /// Close the menu of a session that is open in another window when this one is used,
    /// which it does not cover.
    pub(super) fn close_menu_elsewhere(&mut self, ctx: &egui::Context) {
        let is_used = ctx.input(|i| i.pointer.any_pressed() || i.events.iter().any(is_typed));
        if is_used && dialogs::session_menu::home(ctx) != ctx.viewport_id() {
            self.app.sidebar.menu = None;
        }
    }

    /// Route the keys of the window of `pane`, whose pass is running: to the pane,
    /// or as shortcuts to the App. None of them types into the prompt, or answers
    /// what is in front of the main window.
    fn route_window_keys(&mut self, ctx: &egui::Context, pane: PaneId) {
        if !dialogs::blocks_panel_windows(ctx, &self.app) {
            if pane == PaneId::Diff {
                diff::take_pane_keys(ctx, &mut self.app);
            } else if pane == PaneId::Memory && !dialogs::is_in_front(ctx, &self.app) {
                self.take_memory_keys(ctx);
            }
        }
        self.route_shortcuts(ctx);
    }

    /// Route the keys of the window of the session list to the list, as while it has the
    /// keyboard in the main window. Typing there gives it the keyboard. In a window that
    /// has only the menu of a session (`has_list` is false), they go to the menu.
    fn route_list_keys(&mut self, ctx: &egui::Context, has_list: bool) {
        if dialogs::blocks_panel_windows(ctx, &self.app) {
            ctx.input_mut(|input| drop(take_keyboard_input(input)));
            return;
        }
        let has_menu = dialogs::active(&self.app) == Some(dialogs::ActiveDialog::SessionMenu);
        if !has_menu && dialogs::is_in_front(ctx, &self.app) {
            return;
        }
        if !ctx.input(|i| i.events.iter().any(is_typed)) {
            return;
        }
        if has_list {
            self.app.sidebar.focused = true;
            // It is here already.
            self.list_had_keys = true;
        }
        let focus = Focus::Modal {
            field_focused: false,
            field_selection: false,
            widget_keys: false,
        };
        let actions = self.send_keys(ctx, focus, KeysFrom::SessionList, false);
        self.window_actions.extend(actions);
    }

    /// Route what is left of the keys of a window without a prompt as shortcuts to the
    /// App. While a dialog waits elsewhere they are dropped.
    pub(super) fn route_shortcuts(&mut self, ctx: &egui::Context) {
        if dialogs::blocks_panel_windows(ctx, &self.app) {
            ctx.input_mut(|input| drop(take_keyboard_input(input)));
            return;
        }
        clipboard::request_paste_for_shift_chord(ctx);
        if dialogs::is_in_front(ctx, &self.app) {
            return;
        }
        let has_selection =
            crate::label_selection::has_selection(ctx) || prompt::focused_has_selection(ctx);
        let actions = self.send_keys(
            ctx,
            Focus::Widget { has_selection },
            KeysFrom::PanelWindow,
            false,
        );
        self.window_actions.extend(actions);
    }

    /// Take the keys that act on the memories out of the input of their window.
    /// The App knows them as keys of the prompt while its memory panel is shown.
    fn take_memory_keys(&mut self, ctx: &egui::Context) {
        let Some(sources) = self.sources.as_ref() else {
            return;
        };
        // A menu of the prompt would take them.
        let has_menu = self.app.slash_menu.is_some() || self.app.file_menu.is_some();
        if has_menu || ctx.memory(|m| m.focused().is_some()) {
            return;
        }
        // With a draft, Enter sends it and Delete changes it.
        let has_draft = !self.app.session.input.is_empty();
        let mut keys = Vec::new();
        ctx.input_mut(|input| {
            input.events.retain(|event| {
                let key = memory_key(event)
                    .filter(|key| !has_draft || matches!(key, Key::Up | Key::Down));
                keys.extend(key);
                key.is_none()
            });
        });
        for key in keys {
            if dialogs::is_in_front(ctx, &self.app) {
                break;
            }
            let mods = Modifiers::NONE;
            self.app.show_memory = true;
            sources
                .runtime
                .block_on(self.app.handle_key(KeyInput { key, mods }));
            self.app.show_memory = false;
        }
    }

    /// Draw one window.
    pub(super) fn panel_window_ui(
        &mut self,
        ui: &mut egui::Ui,
        pane: PaneId,
        title: &str,
        palette: &Palette,
    ) {
        forget_old_focus(ui.ctx());
        let has_list = pane == PaneId::Sessions;
        self.close_menu_elsewhere(ui.ctx());
        if !has_list {
            self.leave_session_list(ui.ctx());
        }
        let before = self.shown_in_main();
        if has_list || dialogs::session_menu::is_open_here(ui.ctx(), &self.app) {
            self.route_list_keys(ui.ctx(), has_list);
        } else {
            self.route_window_keys(ui.ctx(), pane);
        }
        // One of the keys may have opened a dialog.
        let is_blocked = dialogs::blocks_panel_windows(ui.ctx(), &self.app);
        self.framed_window_ui(ui, title, palette, is_blocked, |shell, ui| {
            if pane == PaneId::Sessions {
                sheet::drawer_style(ui.style_mut(), palette);
                shell.sessions.show(ui, &mut shell.app, palette);
            } else {
                panel_body(ui, &mut shell.app, pane, palette);
            }
            // The menu of a session opens over its row or its card, and not in the main
            // window.
            if dialogs::session_menu::is_open_here(ui.ctx(), &shell.app) {
                dialogs::session_menu::show(ui.ctx(), &mut shell.app);
            }
        });
        // A key or a press here may have led to a panel in the main window.
        self.raise_main_for_new_panels(ui.ctx(), before);
    }

    /// Draw the frame of a window that has no prompt, and what it shows with `body`.
    /// While it `is_blocked` by a dialog elsewhere it can only be looked at, and says
    /// so.
    pub(super) fn framed_window_ui(
        &mut self,
        ui: &mut egui::Ui,
        title: &str,
        palette: &Palette,
        is_blocked: bool,
        body: impl FnOnce(&mut Self, &mut egui::Ui),
    ) {
        if is_blocked {
            ui.input_mut(|input| drop(take_keyboard_input(input)));
        }
        if title_bar::app_drawn(&self.frame) {
            egui::Panel::top("title_strip").show(ui, |ui| {
                window_strip_ui(ui, palette, title, &self.frame);
            });
        }
        let surface = rgb(palette.m3.surface_container_low);
        egui::CentralPanel::default()
            .frame(egui::Frame::NONE.fill(surface))
            .show(ui, |ui| {
                // What a field clears its border with, behind its label.
                ui.visuals_mut().panel_fill = surface;
                let area = ui.max_rect();
                if is_blocked {
                    ui.disable();
                }
                body(self, ui);
                if is_blocked {
                    let text = self.waiting_text(ui.ctx());
                    if waiting_note(ui.ctx(), area, palette, &text) {
                        self.raise_dialog_home(ui.ctx());
                    }
                }
            });
        // The system resizes a window with an inset title bar itself.
        if matches!(self.frame, Frame::Integrated(_)) {
            title_bar::resize_edges(ui.ctx());
        }
    }
}

/// The key of the memory panel that an event presses.
fn memory_key(event: &Event) -> Option<Key> {
    let Event::Key {
        key,
        pressed: true,
        modifiers,
        ..
    } = event
    else {
        return None;
    };
    if !modifiers.is_none() {
        return None;
    }
    match key {
        egui::Key::ArrowUp => Some(Key::Up),
        egui::Key::ArrowDown => Some(Key::Down),
        egui::Key::Enter => Some(Key::Enter),
        egui::Key::Delete => Some(Key::Delete),
        // Every other key is not the panel's.
        _ => None,
    }
}

/// Draw what a pane shows, in the dock or in its window. The panes that are only
/// in the dock ([`PaneId::can_tear_off`]) are drawn there. The session list needs the
/// state of its view, so the shell draws it. The workflow is drawn in its
/// windows by `super::workflow_windows`.
pub(super) fn panel_body(ui: &mut egui::Ui, app: &mut App, pane: PaneId, palette: &Palette) {
    match pane {
        PaneId::Workflow => workflow_tab_ui(ui, app, palette),
        PaneId::Diff => diff::diff_pane_ui(ui, app, palette),
        PaneId::Context => context::context_ui(ui, app, palette),
        PaneId::Autofix => autofix::autofix_ui(ui, app, palette),
        PaneId::Log => log::log_ui(ui, app, palette),
        PaneId::Tasks => tasks::tasks_ui(ui, app, palette),
        PaneId::Memory => memory::memory_ui(ui, app, palette),
        PaneId::SessionMap => {
            // The map draws up to the edges of its ui, and those are lines here.
            let margin = egui::Margin::symmetric(space::SM as i8, 0);
            let frame = egui::Frame::NONE.inner_margin(margin);
            frame.show(ui, |ui| session_map::session_map_ui(ui, app, palette));
        }
        PaneId::Messages | PaneId::Prompt | PaneId::Sessions | PaneId::Queue => {
            tracing::debug!(?pane, "the pane is not drawn here");
        }
    }
}

/// The title of a pane's tab, and of its window: its name with what it holds
/// (`Context (42%)`, `Auto-fix (2)`, `Tasks (4)`, `Memory (12)`,
/// `Session map (3 waiting)`) or with what
/// waits for a person, as the tab can be covered by another one.
///
/// # Arguments
///
/// * `app` - the App with what the pane shows.
/// * `pane` - the pane.
/// * `is_transcript_covered` - whether a question in the transcript is out of
///   sight.
pub(super) fn tab_title(app: &mut App, pane: PaneId, is_transcript_covered: bool) -> String {
    let notice = match pane {
        PaneId::Sessions => return sessions::tab_title(app),
        PaneId::Context => return context::tab_title(app),
        PaneId::Autofix => return autofix::tab_title(app),
        PaneId::Tasks => return tasks::tab_title(app),
        PaneId::Memory => return memory::tab_title(app),
        PaneId::SessionMap => return session_map::tab_title(app),
        PaneId::Messages => {
            let asks =
                !app.session.questions.is_empty() || app.session.plan_approval_pending.is_some();
            (is_transcript_covered && asks).then_some("answer needed")
        }
        PaneId::Workflow => app.workflow_tab_notice(),
        PaneId::Prompt | PaneId::Queue | PaneId::Log | PaneId::Diff => None,
    };
    match notice {
        Some(notice) => format!("{} ({notice})", pane.label()),
        None => pane.label().to_string(),
    }
}

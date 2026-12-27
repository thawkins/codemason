//! The panels in windows of their own: how a tab leaves the dock and comes back,
//! and how its window is drawn. What all windows have in common is here too, for
//! those of the sessions (`super::session_windows`).
//!
//! Each window draws by itself, with the same App (`super::shared`), also while the
//! main one is not drawn. What it cannot do alone waits for the main window
//! ([`Shell::follow_panel_windows`]), and calls for it if that is not drawn
//! ([`Shell::go_on_without_main`]).
//! What a panel shows is drawn by [`panel_body`] wherever it is.
//!
//! Dependencies: `egui`, `codemason-app-core` for the App, [`crate::panel_windows`]
//! for the list of the windows, and the panels of [`crate::panels`].

use std::time::Duration;

use codemason_app_core::app::App;
use codemason_app_core::input_event::{Key, KeyInput, Modifiers};
use codemason_app_core::sessions_sidebar_state;
use craft_window::policy::Frame;
use egui::{Align2, Event, Sense, ViewportBuilder, ViewportCommand, ViewportId};

use super::Shell;
use super::actions::pane_to_show;
use super::input::KeysFrom;
use super::main_requests::MainCall;
use crate::dialogs;
use crate::dock::{self, PaneId};
use crate::dock_tabs;
use crate::keys::{Focus, take_keyboard_input};
use crate::metrics::{space, text_size};
use crate::palette::{Palette, rgb};
use crate::panel_windows::{TearOff, WindowKey, forget_old_focus};
use crate::panels::workflow_tab::{keyboard, workflow_tab_ui};
use crate::panels::{
    autofix, context, diff, log, memory, prompt, session_map, sessions, tasks, workflow_editor,
};
use crate::platform::clipboard;
use crate::ribbon::window_strip_ui;
use crate::title_bar;

/// A window that a person has closed, until the main window is drawn.
#[derive(Debug, Clone)]
pub(super) struct ClosedWindow {
    pub(super) key: WindowKey,
    /// Whether it was minimized meanwhile.
    is_minimized: bool,
}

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
            self.app.status = "No diff is open".to_string();
            return;
        }
        if pane == PaneId::Workflow && !self.windows.has_pane(pane) {
            // Each window has a keyboard of its own.
            self.in_main_window(ctx, keyboard::give_up);
            workflow_editor::drop_waiting_input(ctx);
            self.workflow_call = Some(keyboard::take);
        }
        self.windows.open(ctx, &pane.into(), tear.pointer);
        // The flag is for the docked tab: another one is in front there now.
        dock::set_flag(&mut self.app, pane, false);
        if self.came_back == Some(pane) {
            self.came_back = None;
        }
        ctx.request_repaint();
    }

    /// Do what a tab has asked for: show its pane in a window of its own, or for the
    /// transcript the selected session. One that has a window is raised. The session
    /// gets none while a dialog or a question is in front, which can have come up since
    /// it was asked for.
    pub(super) fn open_own_window(&mut self, ctx: &egui::Context, tear: TearOff) {
        if tear.pane == PaneId::Messages {
            if !dialogs::replaces_tab_menu(ctx, &self.app) {
                self.tear_off_transcript(ctx, tear.pointer);
            }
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
        if pane == PaneId::Workflow {
            self.workflow_call = None;
            // It was typed in the window that is closed now.
            workflow_editor::drop_waiting_input(ctx);
        }
        if pane.is_left_tab() {
            // As after a click on its tab.
            sessions_sidebar_state::unfocus(&mut self.app);
            self.came_back = Some(pane);
        }
        self.sync_panes(ctx);
        self.bring_to_front(ctx, pane);
        ctx.request_repaint();
    }

    /// Close all windows, the last one first: its place can be described by a
    /// tab that left before it.
    pub(super) fn bring_all_back(&mut self, ctx: &egui::Context) {
        for key in self.windows.keys().into_iter().rev() {
            match key {
                WindowKey::Panel(pane) => self.bring_back(ctx, pane),
                WindowKey::Session(id) => self.bring_session_back(ctx, &id),
            }
        }
    }

    /// Do `call`, a function of [`keyboard`], for the window that shows the
    /// workflow: now, or when its own window is drawn next.
    pub(super) fn in_workflow_window(
        &mut self,
        ctx: &egui::Context,
        call: fn(&egui::Context, &mut App),
    ) {
        if self.windows.has_pane(PaneId::Workflow) {
            self.workflow_call = Some(call);
        } else {
            self.in_main_window(ctx, call);
        }
    }

    /// Do `call`, a function of [`keyboard`], for the main window: now, or in its
    /// next frame when another window is being drawn or none is.
    pub(super) fn in_main_window(
        &mut self,
        ctx: &egui::Context,
        call: fn(&egui::Context, &mut App),
    ) {
        if ctx.viewport_id() == ViewportId::ROOT && !self.awaits_frame {
            call(ctx, &mut self.app);
        } else {
            self.main_call = Some(call);
        }
    }

    /// Bring the main window to the front when a person is working in another
    /// one, because what they asked for is there. While the desktop does not draw
    /// it, that happens once. For a queue it only asks for attention, wherever the
    /// person is working.
    pub(super) fn raise_main_from_window(&mut self, ctx: &egui::Context) {
        if self.runs_queued {
            if self.main_call_state == MainCall::None {
                self.main_call_state = MainCall::Attention;
                self.windows.call_for_main(ctx);
            }
            return;
        }
        let is_raised = self.awaits_frame && self.main_call_state == MainCall::Raised;
        if self.windows.has_focus(ctx) && !is_raised {
            self.main_call_state = MainCall::Raised;
            self.windows.raise_main(ctx);
        }
    }

    /// Bring the window of `pane` to the front, if it has one. While a dialog
    /// waits, that is the window which shows it, mostly the main one: a question
    /// about the workflow is asked together with showing it.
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
        let mut is_raised = false;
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

    /// The windows that are to be open, for the main window's frame.
    pub(super) fn panel_windows(
        &mut self,
        ctx: &egui::Context,
    ) -> Vec<(WindowKey, ViewportBuilder)> {
        self.drop_gone_session_windows(ctx);
        let mut windows = Vec::new();
        let removed = std::mem::take(&mut self.removed_windows);
        for key in self.windows.keys() {
            // It was moved in this frame, and the dock has drawn it already.
            if matches!(&key, WindowKey::Panel(pane) if self.layout.contains(pane)) {
                continue;
            }
            if removed.contains(&key) {
                // It was closed and opened again. Without a frame between them it
                // would still be the window that was minimized.
                ctx.request_repaint();
                continue;
            }
            let title = self.title_of(&key);
            if let Some(builder) = self.windows.builder(&key, &title, &self.frame) {
                self.windows.retitle(ctx, &key, &title);
                self.windows.note_open(&key, &title);
                windows.push((key, builder));
            }
        }
        windows
    }

    /// The title of the window of `key`.
    pub(super) fn title_of(&mut self, key: &WindowKey) -> String {
        match key {
            WindowKey::Panel(pane) => tab_title(&mut self.app, *pane, false),
            WindowKey::Session(id) => self.app.session_window_title(id),
        }
    }

    /// Give the windows of the sessions and of the session map their titles. The task
    /// bar shows them also while no window is drawn, when nothing but [`Self::logic`]
    /// runs.
    pub(super) fn retitle_session_windows(&mut self, ctx: &egui::Context) {
        let sessions = self.app.session_windows().into_iter();
        let map = WindowKey::Panel(PaneId::SessionMap);
        for key in sessions.map(WindowKey::Session).chain([map]) {
            let title = self.title_of(&key);
            self.windows.retitle(ctx, &key, &title);
        }
    }

    /// Let the windows show what has changed.
    pub(super) fn wake_panel_windows(&self, ctx: &egui::Context) {
        for window in self.windows.open_ids() {
            // Without a delay egui draws it twice.
            ctx.request_repaint_after_for(Duration::from_nanos(1), window);
        }
    }

    /// Do what was asked for in the windows since the last frame of the main one.
    pub(super) fn follow_panel_windows(&mut self, ctx: &egui::Context) {
        for closed in std::mem::take(&mut self.closed_windows).into_iter().rev() {
            self.removed_windows.push(closed.key.clone());
            match closed.key {
                WindowKey::Panel(PaneId::Diff) if !self.app.diff_pane.shown => {
                    self.windows.remove(&PaneId::Diff.into());
                }
                WindowKey::Panel(pane) => self.bring_back(ctx, pane),
                WindowKey::Session(id) => self.bring_session_back(ctx, &id),
            }
        }
        if let Some(call) = self.main_call.take() {
            call(ctx, &mut self.app);
        }
        for action in std::mem::take(&mut self.window_actions) {
            self.run_action(ctx, &action);
        }
    }

    /// Do what can be done in the window of `key` while the main one is not drawn,
    /// and call for that once if something needs it.
    fn go_on_without_main(&mut self, ctx: &egui::Context, key: &WindowKey, title: &str) {
        self.windows.retitle(ctx, key, title);
        let mut closed = self.closed_windows.iter_mut();
        if let Some(closed) = closed.find(|it| it.key == *key && !it.is_minimized) {
            // Only a frame of the main window closes it. Wayland cannot hide a
            // window, but it can minimize one.
            closed.is_minimized = true;
            ctx.send_viewport_cmd(ViewportCommand::Minimized(true));
        }
        for action in std::mem::take(&mut self.window_actions) {
            let is_done = self.sources.as_ref().is_some_and(|sources| {
                let run = self.app.run_action(&action);
                sources.runtime.block_on(run)
            });
            if is_done {
                ctx.request_repaint_of(ViewportId::ROOT);
            } else if let Some(pane) =
                pane_to_show(&action).filter(|pane| self.windows.has_pane(*pane))
            {
                self.go_to_tab(ctx, pane);
            } else {
                self.window_actions.push(action);
            }
        }
        if self.windows.has_pane(PaneId::Workflow) {
            self.follow_workflow_request(ctx);
        }
        let is_wanted = !self.window_actions.is_empty()
            || self.windows.has_waiting()
            || self.app.is_transcript_wanted()
            || self.app.is_workflow_tab_wanted();
        if is_wanted {
            self.raise_main_from_window(ctx);
        }
    }

    /// Bring the main window to the front when a dialog there has just stopped the
    /// others: whatever has opened it, it is answered there. One in another window
    /// was opened by what a person did there, or has called for them already.
    pub(super) fn follow_dialogs(&mut self, ctx: &egui::Context) {
        self.settle_dialog_home(ctx);
        let blocks_windows = dialogs::blocks_panel_windows(ctx, &self.app);
        if blocks_windows && !self.blocked_windows && self.dialog_home.is_none() {
            // Also when it was called before and is not drawn yet: this waits for
            // an answer.
            if self.windows.has_focus(ctx) {
                self.main_call_state = MainCall::Raised;
                self.windows.raise_main(ctx);
            }
            self.windows.raise_main_instead(ctx);
        }
        self.blocked_windows = blocks_windows;
    }

    /// Run a frame of the window of `key`.
    pub(super) fn draw_window(&mut self, ui: &mut egui::Ui, key: &WindowKey) {
        let runtime = self.runtime();
        let _context = runtime.as_ref().map(tokio::runtime::Handle::enter);
        let ctx = ui.ctx().clone();
        let tokens = crate::theme::active_tokens(&self.app, &ctx);
        let palette = Palette::from_tokens(&tokens);
        if !self.windows.contains(key) {
            // The main window has removed it, and closes it when its frame ends.
            return;
        }
        if self.awaits_frame {
            // Otherwise the main window does it, for all of them.
            self.theme.sync(&ctx, &tokens);
        }
        self.note_focused_window(&ctx);
        let is_first = ctx.cumulative_pass_nr() == 0;
        let mut title = self.title_of(key);
        match key {
            WindowKey::Panel(pane) => {
                self.panel_window_ui(ui, *pane, &title, &palette);
                self.run_dialog_keys(&ctx);
                self.follow_reveal_request(&ctx);
                // What the pane has just read can change its title, and the main
                // window, which gives it otherwise, may not be drawn for a while.
                let now = self.title_of(key);
                if now != title {
                    title = now;
                    self.windows.retitle(&ctx, key, &title);
                    ctx.request_repaint();
                }
            }
            WindowKey::Session(id) => self.session_window_ui(ui, id, &title, &palette),
        }
        let is_asked = ctx.input(|i| i.viewport().close_requested());
        let is_gone = match key {
            WindowKey::Panel(pane) => *pane == PaneId::Diff && !self.app.diff_pane.shown,
            WindowKey::Session(id) => !self.app.session_windows().contains(id),
        };
        let was_closed = self.closed_windows.iter().any(|it| it.key == *key);
        let is_closed = is_asked || (is_gone && !was_closed);
        if is_closed {
            self.closed_windows.retain(|it| it.key != *key);
            self.closed_windows.push(ClosedWindow {
                key: key.clone(),
                is_minimized: false,
            });
            self.close_dialog_home(&ctx, key, is_asked);
        }
        let has_actions = !self.window_actions.is_empty();
        if self.awaits_frame {
            self.go_on_without_main(&ctx, key, &title);
        }
        self.raise_wanted_panels(&ctx);
        self.follow_dialogs(&ctx);
        self.note_overlays(&ctx);
        clipboard::forward_copies(&ctx);
        self.windows.follow_raised(&ctx);
        // The main window and the others show the same App, and the work that was
        // started here is finished in `Shell::logic`. An action that already waits
        // for the main window must not wake it again and again.
        let is_new_action = has_actions && !self.awaits_frame;
        if is_first || is_closed || is_new_action || ctx.input(has_acted) {
            ctx.request_repaint_of(ViewportId::ROOT);
        } else if self.app.has_pending_work() {
            let due = self.app.housekeeping_due_at();
            let wait = due.saturating_duration_since(std::time::Instant::now());
            super::wake_after(&ctx, ViewportId::ROOT, wait);
        }
    }

    /// Take the keyboard from the session list when something is typed in a window,
    /// as a press outside the list does. It would get the keys otherwise.
    fn leave_session_list(&mut self, ctx: &egui::Context) {
        if ctx.input(|i| i.events.iter().any(is_typed))
            && self.app.sidebar.focused
            && !dialogs::is_in_front(ctx, &self.app)
        {
            sessions_sidebar_state::unfocus(&mut self.app);
        }
    }

    /// Route the keys of the window of `pane`, whose pass is running: to the pane,
    /// or as shortcuts to the App. None of them types into the prompt, or answers
    /// what is in front of the main window.
    fn route_window_keys(&mut self, ctx: &egui::Context, pane: PaneId) {
        let is_in_front = dialogs::is_in_front(ctx, &self.app);
        let is_blocked = dialogs::blocks_panel_windows(ctx, &self.app);
        if pane == PaneId::Workflow {
            // Also behind a dialog: it drops what it kept for a later frame.
            workflow_editor::take_pane_keys(ctx, &self.app);
        } else if pane == PaneId::Diff && !is_blocked {
            diff::take_pane_keys(ctx, &mut self.app);
        }
        if is_blocked {
            ctx.input_mut(|input| drop(take_keyboard_input(input)));
            return;
        }
        clipboard::request_paste_for_shift_chord(ctx);
        if is_in_front {
            return;
        }
        if pane == PaneId::Memory {
            self.take_memory_keys(ctx);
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
    fn panel_window_ui(&mut self, ui: &mut egui::Ui, pane: PaneId, title: &str, palette: &Palette) {
        forget_old_focus(ui.ctx());
        if pane == PaneId::Workflow {
            // Before anything reads the keys, as in the main window.
            crate::panels::workflow_canvas::take_escape(ui.ctx());
            crate::panels::workflow::follow_pointer(ui.ctx());
            if let Some(call) = self.workflow_call.take() {
                call(ui.ctx(), &mut self.app);
            }
        }
        self.leave_session_list(ui.ctx());
        let before = self.shown_in_main();
        self.route_window_keys(ui.ctx(), pane);
        // One of the keys may have opened a dialog.
        let is_blocked = dialogs::blocks_panel_windows(ui.ctx(), &self.app);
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
                panel_body(ui, &mut self.app, pane, palette);
                if is_blocked {
                    let text = self.waiting_text();
                    if waiting_note(ui.ctx(), area, palette, &text) {
                        self.raise_dialog_home(ui.ctx());
                    }
                }
            });
        // A key or a press here may have led to a panel in the main window.
        self.raise_main_for_new_panels(ui.ctx(), before);
        // The system resizes a window with an inset title bar itself.
        if matches!(self.frame, Frame::Integrated(_)) {
            title_bar::resize_edges(ui.ctx());
        }
    }
}

/// Whether a person has done something in this frame. Moving the pointer counts
/// while a button is held. The button alone does not: a desktop that moves the window
/// takes the release, and egui thinks that it is still held.
fn has_acted(input: &egui::InputState) -> bool {
    let is_drag = input.pointer.any_down();
    // The raw events, as the keys were taken from the others.
    input.raw.events.iter().any(|event| match event {
        Event::PointerMoved(_) | Event::MouseMoved(_) => is_drag,
        _ => true,
    })
}

/// Whether an event is something that a person typed or pasted.
pub(super) const fn is_typed(event: &Event) -> bool {
    keyboard::is_input(event) && !matches!(event, Event::PointerButton { .. })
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

/// Say over `area` where an answer is waited for: `text`
/// ([`Shell::waiting_text`]).
///
/// # Returns
///
/// Whether it was clicked.
pub(super) fn waiting_note(
    ctx: &egui::Context,
    area: egui::Rect,
    palette: &Palette,
    text: &str,
) -> bool {
    egui::Area::new(egui::Id::unique("codemason_panel_window_waiting"))
        .order(egui::Order::Foreground)
        .fixed_pos(area.min)
        .show(ctx, |ui| {
            // It takes every press that is meant for the pane.
            let cover = ui.allocate_rect(area, Sense::click());
            let surface = rgb(palette.m3.surface_container_low);
            ui.painter()
                .rect_filled(area, 0.0, surface.gamma_multiply(0.6));
            let text = egui::RichText::new(text)
                .size(text_size::BODY)
                .color(rgb(palette.m3.on_surface));
            let label = egui::Label::new(text).selectable(false);
            let note = Align2::CENTER_CENTER
                .align_size_within_rect(egui::vec2(area.width(), text_size::BODY * 2.0), area);
            ui.put(note, label);
            cover.clicked()
        })
        .inner
}

/// Draw what a pane shows, in the dock or in its window. The panes that are only
/// in the dock ([`PaneId::can_tear_off`]) are drawn there.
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
            tracing::debug!(?pane, "the pane is only drawn in the dock");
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

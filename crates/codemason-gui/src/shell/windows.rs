//! What all windows of their own have in common, those of the panels
//! (`super::panel_windows`), of the sessions (`super::session_windows`) and of the
//! workflows (`super::workflow_windows`): the list of them for the main window, their
//! titles, a frame of one, and what is done for them.
//!
//! Each window draws by itself, with the same App (`super::shared`), also while the
//! main one is not drawn. What it cannot do alone waits for the main window
//! ([`Shell::follow_panel_windows`]), and calls for it if that is not drawn
//! ([`Shell::go_on_without_main`]).
//!
//! Dependencies: `egui`, `codemason-app-core` for the App, [`crate::panel_windows`]
//! for the list of the windows.

use std::time::Duration;

use codemason_app_core::app::App;
use egui::{Align2, Event, Sense, ViewportBuilder, ViewportCommand, ViewportId};

use super::Shell;
use super::actions::pane_to_show;
use super::main_requests::MainCall;
use super::panel_windows::tab_title;
use crate::dialogs;
use crate::dock::PaneId;
use crate::metrics::text_size;
use crate::palette::{Palette, rgb};
use crate::panel_windows::{WindowKey, viewport_id};
use crate::panels::workflow_tab::keyboard;
use crate::platform::clipboard;

/// What the title of a window ends with while it asks something, as in app-core.
const ANSWER_NEEDED: &str = " (answer needed)";

/// A window that a person has closed, until the main window is drawn.
#[derive(Debug, Clone)]
pub(super) struct ClosedWindow {
    pub(super) key: WindowKey,
    /// Whether it was minimized meanwhile.
    is_minimized: bool,
}

impl Shell {
    /// Close all windows, the last one first: its place can be described by a
    /// tab that left before it. Of the workflows only one has room in the main window
    /// ([`Self::bring_workflow_back`]).
    pub(super) fn bring_all_back(&mut self, ctx: &egui::Context) {
        for key in self.windows.keys().into_iter().rev() {
            match key {
                WindowKey::Panel(pane) => self.bring_back(ctx, pane),
                WindowKey::Session(id) => self.bring_session_back(ctx, &id),
                WindowKey::Workflow(_) => {}
            }
        }
        self.bring_workflow_back(ctx);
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

    /// The windows that are to be open, for the main window's frame.
    pub(super) fn panel_windows(
        &mut self,
        ctx: &egui::Context,
    ) -> Vec<(WindowKey, ViewportBuilder)> {
        self.drop_gone_session_windows(ctx);
        self.drop_gone_workflow_windows(ctx);
        self.open_new_workflow_windows(ctx);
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
            let title = self.title_of(ctx, &key);
            if let Some(builder) = self.windows.builder(&key, &title, &self.frame) {
                self.windows.retitle(ctx, &key, &title);
                self.windows.note_open(&key, &title);
                windows.push((key, builder));
            }
        }
        windows
    }

    /// The title of the window of `key`.
    pub(super) fn title_of(&mut self, ctx: &egui::Context, key: &WindowKey) -> String {
        match key {
            WindowKey::Panel(pane) => tab_title(&mut self.app, *pane, false),
            WindowKey::Session(id) => self.app.session_window_title(id),
            WindowKey::Workflow(id) => {
                let mut title = self.app.workflow_window_title(*id);
                // The App does not know this question.
                if dialogs::workflow_cancel::is_open_in(ctx, viewport_id(key))
                    && !title.ends_with(ANSWER_NEEDED)
                {
                    title.push_str(ANSWER_NEEDED);
                }
                title
            }
        }
    }

    /// Give the windows of the sessions, the workflows and the session map their titles.
    /// The task bar shows them also while no window is drawn, when nothing but
    /// [`Self::logic`] runs.
    pub(super) fn retitle_windows(&mut self, ctx: &egui::Context) {
        let sessions = self.app.session_windows().into_iter();
        let workflows = self.app.workflow_windows().into_iter();
        let sessions = sessions.map(WindowKey::Session);
        let workflows = workflows.map(WindowKey::Workflow);
        let map = WindowKey::Panel(PaneId::SessionMap);
        for key in sessions.chain(workflows).chain([map]) {
            let title = self.title_of(ctx, &key);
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
                WindowKey::Workflow(id) => self.follow_closed_workflow(ctx, id),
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
        self.follow_workflow_window_requests(ctx);
        let is_wanted = !self.window_actions.is_empty()
            || self.windows.has_waiting()
            || !self.new_workflow_windows().is_empty()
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
        self.settle_workflows(&ctx);
        let is_first = ctx.cumulative_pass_nr() == 0;
        let mut title = self.title_of(&ctx, key);
        match key {
            WindowKey::Panel(pane) => {
                self.panel_window_ui(ui, *pane, &title, &palette);
                self.run_dialog_keys(&ctx);
                self.follow_reveal_request(&ctx);
                // What the pane has just read can change its title, and the main
                // window, which gives it otherwise, may not be drawn for a while.
                let now = self.title_of(&ctx, key);
                if now != title {
                    title = now;
                    self.windows.retitle(&ctx, key, &title);
                    ctx.request_repaint();
                }
            }
            WindowKey::Session(id) => self.session_window_ui(ui, id, &title, &palette),
            WindowKey::Workflow(id) => {
                self.workflow_window_ui(ui, *id, &title, &palette);
                self.run_dialog_keys(&ctx);
            }
        }
        let is_asked = ctx.input(|i| i.viewport().close_requested())
            && match key {
                WindowKey::Panel(_) | WindowKey::Session(_) => true,
                WindowKey::Workflow(id) => self.close_workflow(&ctx, *id),
            };
        let is_gone = match key {
            WindowKey::Panel(pane) => *pane == PaneId::Diff && !self.app.diff_pane.shown,
            WindowKey::Session(id) => !self.app.session_windows().contains(id),
            WindowKey::Workflow(id) => !self.app.workflow_windows().contains(id),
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

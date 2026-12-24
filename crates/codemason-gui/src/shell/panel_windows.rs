//! The panels in windows of their own: how a tab leaves the dock and comes back,
//! and how its window is drawn.
//!
//! The windows are immediate viewports: they are drawn in the main window's pass,
//! with the same App. What a panel shows is drawn by [`panel_body`] wherever it is.
//!
//! Dependencies: `egui`, `codemason-app-core` for the App, [`crate::panel_windows`]
//! for the list of the windows, and the panels of [`crate::panels`].

use codemason_app_core::app::App;
use codemason_app_core::sessions_sidebar_state;
use craft_window::policy::Frame;

use super::Shell;
use crate::dock::{self, PaneId};
use crate::palette::{Palette, rgb};
use crate::panel_windows::{TearOff, viewport_id};
use crate::panels::workflow_tab::{keyboard, workflow_tab_ui};
use crate::panels::{autofix, context, diff, log, memory, sessions, tasks};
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
            self.app.status = "No diff is open".to_string();
            return;
        }
        if pane == PaneId::Workflow && !self.windows.contains(pane) {
            // Each window has a keyboard of its own.
            keyboard::give_up(ctx, &mut self.app);
            self.workflow_call = Some(keyboard::take);
        }
        self.windows.open(ctx, tear);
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
        if !self.windows.contains(pane) {
            return;
        }
        self.windows.remove(pane);
        if pane == PaneId::Workflow {
            self.workflow_call = None;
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
        for pane in self.windows.panes().into_iter().rev() {
            self.bring_back(ctx, pane);
        }
    }

    /// Do `call`, a function of [`keyboard`], for the window that shows the
    /// workflow: now, or when its own window is drawn next.
    pub(super) fn in_workflow_window(
        &mut self,
        ctx: &egui::Context,
        call: fn(&egui::Context, &mut App),
    ) {
        if self.windows.contains(PaneId::Workflow) {
            self.workflow_call = Some(call);
        } else {
            call(ctx, &mut self.app);
        }
    }

    /// Draw the windows, and bring the tabs back whose windows are being closed.
    pub(super) fn show_panel_windows(&mut self, ctx: &egui::Context, palette: &Palette) {
        let mut closed = Vec::new();
        for pane in self.windows.panes() {
            // It was moved in this frame, and the dock has drawn it already.
            if self.layout.contains(&pane) {
                continue;
            }
            let title = tab_title(&mut self.app, pane, false);
            let Some(builder) = self.windows.builder(pane, &title, &self.frame) else {
                continue;
            };
            let is_closed = ctx.show_viewport_immediate(viewport_id(pane), builder, |ui, _| {
                self.panel_window_ui(ui, pane, &title, palette);
                ui.input(|i| i.viewport().close_requested())
            });
            if is_closed {
                closed.push(pane);
            }
        }
        for pane in closed.into_iter().rev() {
            self.bring_back(ctx, pane);
        }
    }

    /// Draw one window.
    fn panel_window_ui(&mut self, ui: &mut egui::Ui, pane: PaneId, title: &str, palette: &Palette) {
        if pane == PaneId::Workflow {
            // Before anything reads the keys, as in the main window.
            crate::panels::workflow_canvas::take_escape(ui.ctx());
            crate::panels::workflow::follow_pointer(ui.ctx());
            if let Some(call) = self.workflow_call.take() {
                call(ui.ctx(), &mut self.app);
            }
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
                panel_body(ui, &mut self.app, pane, palette);
            });
        // The system resizes a window with an inset title bar itself.
        if matches!(self.frame, Frame::Integrated(_)) {
            title_bar::resize_edges(ui.ctx());
        }
    }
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
        PaneId::Messages | PaneId::Prompt | PaneId::Sessions | PaneId::Queue => {}
    }
}

/// The title of a pane's tab, and of its window: its name with what it holds
/// (`Context (42%)`, `Auto-fix (2)`, `Tasks (4)`, `Memory (12)`) or with what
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

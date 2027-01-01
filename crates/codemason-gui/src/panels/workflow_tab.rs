//! The Workflow tab ([`crate::dock::PaneId::Workflow`]), beside the transcript:
//! the workflow editor ([`super::workflow_editor`]) or a run
//! ([`super::workflow`]).
//!
//! Both sides begin with the same `header`: what is open, the switch between
//! the sides, and the button that closes the open file. It does not scroll away,
//! so the way to the other side is always in sight. Each side keeps its state
//! while the other one is shown.
//!
//! Who has the keyboard is decided in `keyboard`, for both sides.
//!
//! Dependencies: `egui`, `codemason-app-core` for what is shown, and
//! [`crate::material`].

#[doc(hidden)]
pub mod keyboard;

use codemason_app_core::app::App;
use codemason_app_core::workflow_pane::WorkflowSide;
use egui::{Id, Vec2, ViewportId};

use crate::material::button::{ButtonKind, button};
use crate::material::segmented::{HEIGHT, segment_id, segmented_buttons};
use crate::material::strip::{Weight, line};
use crate::metrics::{space, text_size};
use crate::palette::{Palette, rgb};
use crate::workflow_slot::workflow_slot;

/// The segment that shows the editor.
pub const EDIT: &str = "Edit";

/// The segment that shows a run.
pub const RUN: &str = "Run";

/// The button that closes the open file.
pub const CLOSE: &str = "Close";

/// Said in the middle of a side that has nothing to show.
pub const NO_ACTIVE_WORKFLOW: &str = "No active workflow";

/// The least room for what is open, in points, beside the switch and
/// [`CLOSE`]. With less it gets a line of its own.
const MIN_TITLE: f32 = 100.0;

/// The width of the switch and of [`CLOSE`] beside it, in points.
const CONTROLS_WIDTH: f32 = 250.0;

/// Draw the side of the Workflow tab that is chosen, filling `ui`.
///
/// # Arguments
///
/// * `ui` - the tab's ui.
/// * `app` - the App whose workflow is shown.
/// * `palette` - the colours.
pub fn workflow_tab_ui(ui: &mut egui::Ui, app: &mut App, palette: &Palette) {
    // What is drawn has its ids from here, so that they stay the same when the workflow
    // moves to a window or back.
    let id = workflow_slot(ui.ctx(), Id::unique("codemason_workflow_tab"));
    let own = egui::UiBuilder::new().scope_id(id);
    ui.scope_builder(own, |ui| {
        let ctx = ui.ctx().clone();
        with_asked_session(&ctx, app, |app| {
            // It scrolls when the tab is too short for it: its answers are at its end. Each
            // request starts at its top.
            let front = app.session.permission_queue.front();
            let request = front.map(|it| it.id.clone());
            egui::ScrollArea::vertical()
                .id_salt(("workflow_permission", request))
                .max_height(ui.available_height())
                .auto_shrink([false, true])
                .show(ui, |ui| {
                    egui::Frame::new()
                        .inner_margin(egui::Margin::same(space::SM as i8))
                        .show(ui, |ui| super::permission_card::front_ui(ui, app, palette));
                });
        });
        // A side fills the ui it gets, so it gets what the card has left. The explicit
        // id keeps those of its controls when the card comes and goes.
        let rest = egui::UiBuilder::new()
            .scope_id(id.with("side"))
            .max_rect(ui.available_rect_before_wrap());
        ui.scope_builder(rest, |ui| match app.workflow_side {
            WorkflowSide::Edit => super::workflow_editor::workflow_editor_ui(ui, app, palette),
            WorkflowSide::Run => super::workflow::workflow_ui(ui, app, palette),
        });
    });
}

/// Do `act` with the session whose permission request is asked over the workflow as the
/// current one.
///
/// It is the request of the run that is shown. In a window of its own that run stays when
/// another session is selected, so its session need not be the selected one. In the main
/// window the tab covers the transcript too, whose card nobody would see: there it is any
/// request that the main window has to answer.
///
/// # Returns
///
/// What `act` returned, or `None`, with nothing done, when nothing is asked here.
fn with_asked_session<R>(
    ctx: &egui::Context,
    app: &mut App,
    act: impl FnOnce(&mut App) -> R,
) -> Option<R> {
    let is_main = ctx.viewport_id() == ViewportId::ROOT;
    if is_main && crate::dialogs::asks_permission(app) {
        return Some(act(app));
    }
    if app.workflow_side != WorkflowSide::Run {
        return None;
    }
    let run = app.workflow_pane.run.as_ref()?;
    let run = run.report.run.run_session_id.clone();
    if is_main {
        let front = app.session.permission_queue.front()?;
        return (front.metadata["workflow_run_session"] == run.as_str()).then(|| act(app));
    }
    app.with_session_asked_by_run(&run, act)
}

/// Answer the permission request over the workflow of a window with the keys that its
/// card names. They are those of the window, so they go to the session of the run. Call
/// it in the frame of the window, before its keys become shortcuts.
///
/// # Arguments
///
/// * `ctx` - the context of the window.
/// * `app` - the App, whose current workflow is that of the window.
pub(crate) fn take_permission_keys(ctx: &egui::Context, app: &mut App) {
    if !ctx.text_edit_focused() {
        with_asked_session(ctx, app, |app| {
            super::permission_card::take_keys(ctx, app);
        });
    }
}

/// Forget what the workflow that was noted last ([`crate::workflow_slot`]) has left in
/// egui's memory, with what is kept for its own `window`. It is closed for good.
///
/// How far its texts were scrolled and the carets in its fields stay, as they do for
/// each file that is closed: egui does not tell under which ids it keeps them.
pub(crate) fn forget(ctx: &egui::Context, window: ViewportId) {
    super::workflow_editor::forget(ctx);
    crate::dialogs::workflow_editor::forget(ctx, window);
    crate::dialogs::workflow_cancel::forget(ctx, window);
    super::workflow::forget(ctx);
    super::workflow::forget_window(ctx, window);
    super::workflow_canvas::forget_window(ctx, window);
    super::keyboard_owner::forget_window(ctx, window);
    keyboard::forget_window(ctx, window);
}

/// What was pressed in the [`header`], to be done once the side is drawn.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
#[must_use]
pub(super) enum Pressed {
    /// The segment of this side.
    Side(WorkflowSide),
    /// [`CLOSE`].
    Close,
}

impl Pressed {
    /// Do it.
    pub(super) fn perform(self, ctx: &egui::Context, app: &mut App) {
        match self {
            Self::Side(side) => app.workflow_side = side,
            Self::Close => app.close_workflow_editor(),
        }
        ctx.request_repaint();
    }
}

/// What [`header`] drew.
#[derive(Debug)]
pub(super) struct Header {
    /// What was pressed in it.
    pub(super) pressed: Option<Pressed>,
    /// The id of the chosen segment.
    pub(super) segment: Id,
}

/// Draw the top of a side: `title`, the switch and [`CLOSE`].
pub(super) fn header(ui: &mut egui::Ui, app: &App, palette: &Palette, title: &str) -> Header {
    let ink = rgb(palette.m3.on_surface);
    let margin = egui::Margin {
        // For the focus ring of the controls.
        bottom: space::XS as i8,
        ..egui::Margin::same(space::SM as i8)
    };
    let name = |ui: &mut egui::Ui| {
        line(ui, palette, title, text_size::LARGE, ink, Weight::Strong);
    };
    // The controls keep their ids, and so the focus, when the side changes.
    let controls = |ui: &mut egui::Ui| {
        ui.push_id("workflow_tab_header", |ui| {
            header_controls(ui, app, palette)
        })
        .inner
    };
    egui::Frame::new()
        .inner_margin(margin)
        .show(ui, |ui| {
            ui.spacing_mut().item_spacing = Vec2::splat(space::SM);
            let is_narrow = ui.available_width() < CONTROLS_WIDTH + MIN_TITLE;
            if is_narrow && !title.is_empty() {
                name(ui);
            }
            let size = Vec2::new(ui.available_width(), HEIGHT);
            let row = egui::Layout::right_to_left(egui::Align::Center);
            ui.allocate_ui_with_layout(size, row, |ui| {
                let header = controls(ui);
                if !is_narrow && !title.is_empty() {
                    let row = egui::Layout::left_to_right(egui::Align::Center);
                    ui.with_layout(row, name);
                }
                header
            })
            .inner
        })
        .inner
}

/// The switch and [`CLOSE`], from the right.
fn header_controls(ui: &mut egui::Ui, app: &App, palette: &Palette) -> Header {
    let mut pressed = None;
    let is_open = app.workflow_editor.document.is_some();
    let can_close = is_open && !app.workflow_editor_blocked();
    let close = |ui: &mut egui::Ui| button(ui, palette, ButtonKind::Text, None, CLOSE);
    match app.workflow_side {
        WorkflowSide::Edit => {
            let close = ui.add_enabled(can_close, close);
            keyboard::takes_keyboard(ui, &close);
            if close.clicked() {
                pressed = Some(Pressed::Close);
            }
        }
        // Its place stays free, so that the switch does not jump.
        WorkflowSide::Run => {
            ui.add_visible(false, close);
        }
    }
    let sides = [WorkflowSide::Edit, WorkflowSide::Run];
    let mut at = match app.workflow_side {
        WorkflowSide::Edit => 0,
        WorkflowSide::Run => 1,
    };
    if segmented_buttons(ui, palette, &[EDIT, RUN], &mut at).changed() {
        pressed = Some(Pressed::Side(sides[at]));
    }
    for index in 0..sides.len() {
        if let Some(segment) = ui.ctx().read_response(segment_id(ui, index)) {
            keyboard::takes_keyboard(ui, &segment);
        }
    }
    let segment = segment_id(ui, at);
    Header { pressed, segment }
}

/// Say [`NO_ACTIVE_WORKFLOW`] in the middle of the tab, or below what `ui`
/// already holds when that reaches further.
///
/// `ui` begins at `top`, and `middle` is the height of the middle of the tab.
/// Both are given as if nothing was scrolled.
pub(super) fn no_active_workflow(ui: &mut egui::Ui, palette: &Palette, top: f32, middle: f32) {
    let used = ui.cursor().top() - ui.max_rect().top();
    let text = egui::RichText::new(NO_ACTIVE_WORKFLOW)
        .size(text_size::LARGE)
        .color(rgb(palette.m3.on_surface_variant));
    let height = ui.fonts_mut(|f| f.row_height(&egui::FontId::proportional(text_size::LARGE)));
    ui.add_space((middle - height / 2.0 - top - used).max(0.0));
    ui.vertical_centered(|ui| ui.label(text));
}

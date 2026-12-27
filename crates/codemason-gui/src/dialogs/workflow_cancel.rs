//! The question the Workflow pane asks before it cancels a run.
//!
//! The question is about one run, the one it was opened for. It closes without
//! an answer as soon as the pane shows another run, or that run can no longer
//! be cancelled, so a late Enter never cancels something else.
//!
//! Each window that shows a workflow asks for itself. The question of the main window
//! stops the others as every dialog there; that of a workflow's own window stops only
//! that one.
//!
//! Whether it is open is GUI state (egui memory), not App state: no other
//! frontend draws it.
//!
//! Dependencies: `egui`, `codemason-app-core` for the shown run, and
//! [`Confirmation`].

use codemason_agent::workflow::render::short_run_id;
use codemason_app_core::app::App;
use codemason_app_core::workflow_pane::WorkflowPaneAction;
use egui::{Id, ViewportId};

use crate::dialogs::command_confirm::Confirmation;
use crate::material::one_line;
use crate::palette::Palette;
use crate::window_slot::slot_of;

/// Title of the dialog, also its accessible name.
pub const CANCEL_RUN_TITLE: &str = "Cancel this workflow run?";

/// The button that cancels the run.
pub const CONFIRM_CANCEL_RUN: &str = "Yes, cancel the run";

/// The button that closes the dialog and leaves the run alone.
pub const KEEP_RUN: &str = "Keep the run";

/// The hint under the actions, naming the keys.
const HINT: &str = "Enter cancels the run  Esc keeps it";

/// The dialog with this body.
const fn dialog(body: &str) -> Confirmation<'_> {
    Confirmation::new(
        "codemason_workflow_cancel",
        "codemason_workflow_cancel_modal",
        CANCEL_RUN_TITLE,
        body,
        CONFIRM_CANCEL_RUN,
        KEEP_RUN,
        HINT,
    )
    .in_each_window()
}

/// The egui memory slot of the id of the run the question of `window` is about.
fn run_slot(window: ViewportId) -> Id {
    slot_of(window, Id::unique("codemason_workflow_cancel_run"))
}

/// Ask whether to cancel a run.
///
/// # Arguments
///
/// * `ctx` - the window's context.
/// * `run_id` - the run, as the pane shows it.
pub fn open(ctx: &egui::Context, run_id: &str) {
    let slot = run_slot(ctx.viewport_id());
    ctx.data_mut(|d| d.insert_temp(slot, run_id.to_string()));
    dialog("").open(ctx);
    // The title of a window says that it asks.
    ctx.request_repaint();
}

/// Whether the question is open in the window being drawn.
///
/// # Arguments
///
/// * `ctx` - the window's context.
#[must_use]
pub fn is_open(ctx: &egui::Context) -> bool {
    dialog("").is_open(ctx)
}

/// [`is_open`] for `window`, whichever is being drawn.
///
/// # Arguments
///
/// * `ctx` - the context that all windows share.
/// * `window` - the window.
#[must_use]
pub(crate) fn is_open_in(ctx: &egui::Context, window: ViewportId) -> bool {
    dialog("").is_open_in(ctx, window)
}

/// Whether the question is open in the window being drawn and was not on its screen in
/// the last frame.
///
/// # Arguments
///
/// * `ctx` - the frame's context, before [`show`].
pub(crate) fn is_unseen(ctx: &egui::Context) -> bool {
    dialog("").is_unseen(ctx)
}

/// Note that something else is in front of the question in the window being drawn, so
/// that nobody sees it now.
///
/// # Arguments
///
/// * `ctx` - the frame's context.
pub(crate) fn hide(ctx: &egui::Context) {
    dialog("").hide(ctx);
}

/// Close the question of `window` without an answer, as that is closed or shows another
/// workflow.
///
/// # Arguments
///
/// * `ctx` - the context that all windows share.
/// * `window` - the window.
pub(crate) fn forget(ctx: &egui::Context, window: ViewportId) {
    dialog("").close_in(ctx, window);
    ctx.data_mut(|d| d.remove::<String>(run_slot(window)));
}

/// Draw the question while it is open, and cancel the run when the person
/// confirms. When it closes, the pane gets the keyboard back.
///
/// # Arguments
///
/// * `ctx` - the frame's context.
/// * `app` - the App whose pane shows the run.
/// * `palette` - the colours.
pub fn show(ctx: &egui::Context, app: &mut App, palette: &Palette) {
    if !is_open(ctx) {
        return;
    }
    let slot = run_slot(ctx.viewport_id());
    let asked = ctx.data(|d| d.get_temp::<String>(slot));
    let pane = &app.workflow_pane;
    let run = pane.run.as_ref().filter(|view| {
        pane.shown
            && asked.as_ref() == Some(&view.report.run.id)
            && view.allows(&WorkflowPaneAction::Cancel)
    });
    let Some(run) = run.map(|view| &view.report.run) else {
        dialog("").close(ctx);
        // The title of the window says that it asks, and only the App's pass renews it.
        ctx.request_repaint_of(ViewportId::ROOT);
        return;
    };
    let body = format!(
        "Run {} of \"{}\" stops, and so do its running steps. A cancelled run cannot be resumed.",
        short_run_id(&run.id),
        one_line(&run.name),
    );
    if dialog(&body).show(ctx, palette) {
        app.request_workflow_action(WorkflowPaneAction::Cancel);
        ctx.request_repaint();
    }
}

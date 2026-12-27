//! The ids of what the panels of the workflow keep in egui's memory, one for each
//! workflow.
//!
//! egui keeps its temporary memory, how far something is scrolled and the states of
//! text fields by id, for all windows together. Several workflows can be open, and
//! one can move from the main tab to a window and back. What a person has set up in
//! it must stay with it then: its zoom, what is scrolled, what is typed. So these ids
//! belong to the workflow and not to the window that shows it, as those of
//! [`crate::window_slot`] do.
//!
//! The panels do not know for which workflow they are drawn, as the App only has a
//! current one. The shell notes it ([`note`]) whenever that changes.
//!
//! Dependencies: `egui`, `codemason-app-core` for the number of a workflow.

// reason: crate-internal by design; `pub` here trips the CI dead-code gate
// (-D unreachable_pub) because the module is not public, so keep pub(crate)
// and silence the opposing lint.
#![allow(clippy::redundant_pub_crate)]

use codemason_app_core::app::WorkflowId;
use egui::Id;

/// The egui memory slot of the workflow that is current.
fn current_slot() -> Id {
    Id::unique("codemason_workflow_current")
}

/// Note that `workflow` is the current one from now on: that of the window being
/// drawn, or of the main tab.
///
/// # Arguments
///
/// * `ctx` - the context that all windows share.
/// * `workflow` - the workflow.
pub(crate) fn note(ctx: &egui::Context, workflow: WorkflowId) {
    ctx.data_mut(|d| d.insert_temp(current_slot(), workflow));
}

/// `id` for the first workflow, and an id of its own for every other one.
///
/// # Arguments
///
/// * `ctx` - the context that all windows share.
/// * `id` - the id, the same for all workflows.
///
/// # Returns
///
/// The id for the workflow that was noted last. It is the same in every window.
pub(crate) fn workflow_slot(ctx: &egui::Context, id: Id) -> Id {
    let workflow: WorkflowId = ctx.data(|d| d.get_temp(current_slot())).unwrap_or_default();
    if workflow == WorkflowId::default() {
        id
    } else {
        id.with(workflow)
    }
}

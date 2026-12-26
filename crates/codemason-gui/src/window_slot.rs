//! The ids of what the prompt and the transcript keep in egui's memory, one for
//! each window.
//!
//! egui keeps its temporary memory and the states of text fields by id, for all
//! windows together. The prompt and the transcript are drawn in several windows,
//! so what they keep under an id of its own would be one thing for all of them.
//! [`window_slot`] gives such an id a value for each window.
//!
//! An id that is made from the `Ui` needs no slot: each window's root `Ui` has
//! an id of its own.
//!
//! Dependencies: `egui`.

use egui::{Id, ViewportId};

/// `id` in the main window, and an id of its own in every other one.
///
/// # Arguments
///
/// * `ctx` - the context, in the pass of the window. Between frames it is the
///   main window's.
/// * `id` - the id, the same in all windows.
///
/// # Returns
///
/// The id for the window being drawn.
// reason: crate-internal by design; `pub` here trips the CI dead-code gate
// (-D unreachable_pub) because the module is not public, so keep pub(crate)
// and silence the opposing lint.
#[allow(clippy::redundant_pub_crate)]
pub(crate) fn window_slot(ctx: &egui::Context, id: Id) -> Id {
    slot_of(ctx.viewport_id(), id)
}

/// [`window_slot`] for the window `window`, whichever is being drawn.
// reason: as for `window_slot`
#[allow(clippy::redundant_pub_crate)]
pub(crate) fn slot_of(window: ViewportId, id: Id) -> Id {
    match window {
        ViewportId::ROOT => id,
        window => id.with(window),
    }
}

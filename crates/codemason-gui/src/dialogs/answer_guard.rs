//! Keeps one press from answering two questions. Answering one can bring up
//! another in the same place, and the person has not read that yet when the
//! press, or the second click of a double click, arrives.
//!
//! Each question remembers in egui's memory since when it is on the screen, for
//! each window apart: the frames are counted per window, and a window that shows
//! no question must not make that of another one look new.
//!
//! Dependencies: `egui`.

use egui::{Id, ViewportId};

use crate::window_slot::{slot_of, window_slot};

/// How a question was drawn last.
#[derive(Debug, Clone, Copy, Default)]
struct Shown {
    /// Which one it was.
    question: u64,
    /// The frame in which it came up.
    since: u64,
}

/// What a question takes as its answer in this frame.
#[derive(Debug, Clone, Copy)]
pub(super) struct Guard {
    /// Whether it has just come up, so that its first focus is due.
    pub(super) is_new: bool,
    /// Whether a key can answer it.
    pub(super) takes_keys: bool,
    /// Whether a click can answer it. The second or third click of a multiple
    /// click cannot: the first one was for what was there before.
    pub(super) takes_clicks: bool,
}

/// Note that a question is drawn now, and say what can answer it.
///
/// # Arguments
///
/// * `ctx` - the frame's context.
/// * `slot` - the memory slot of the dialog.
/// * `question` - differs for each question that the dialog asks.
pub(super) fn draw(ctx: &egui::Context, slot: Id, question: u64) -> Guard {
    let slot = window_slot(ctx, slot);
    let frame = ctx.cumulative_frame_nr();
    let last = ctx.data(|d| d.get_temp::<Shown>(slot));
    let last = last.filter(|it| it.question == question);
    let since = last.map_or(frame, |it| it.since);
    ctx.data_mut(|d| d.insert_temp(slot, Shown { question, since }));
    let takes_keys = since != frame;
    if !takes_keys {
        // It can be answered from the next frame on.
        ctx.request_repaint();
    }
    Guard {
        is_new: last.is_none(),
        takes_keys,
        takes_clicks: takes_keys && !is_multiple_click(ctx),
    }
}

/// Whether the click of this frame is the second or third of a multiple click.
/// It cannot answer what the first one brought under the pointer.
///
/// # Arguments
///
/// * `ctx` - the frame's context.
// reason: crate-internal by design; `pub` here trips the CI dead-code gate
// (-D unreachable_pub) because the module is not public, so keep pub(crate)
// and silence the opposing lint.
#[allow(clippy::redundant_pub_crate)]
pub(crate) fn is_multiple_click(ctx: &egui::Context) -> bool {
    ctx.input(|i| {
        let button = egui::PointerButton::Primary;
        i.pointer.button_double_clicked(button) || i.pointer.button_triple_clicked(button)
    })
}

/// Which question the dialog of `slot` had on the screen of this window in the
/// frame before.
pub(super) fn shown(ctx: &egui::Context, slot: Id) -> Option<u64> {
    let slot = window_slot(ctx, slot);
    ctx.data(|d| d.get_temp::<Shown>(slot))
        .map(|it| it.question)
}

/// Which question the dialog of `slot` had on the screen of the main window in
/// its frame before, whichever window is being drawn.
pub(super) fn shown_in_main(ctx: &egui::Context, slot: Id) -> Option<u64> {
    // The id for the main window is `slot` itself.
    ctx.data(|d| d.get_temp::<Shown>(slot))
        .map(|it| it.question)
}

/// Forget the dialog of `slot`, which is not drawn now.
pub(super) fn forget(ctx: &egui::Context, slot: Id) {
    forget_in(ctx, ctx.viewport_id(), slot);
}

/// [`forget`] for the window `window`, whichever is being drawn.
pub(super) fn forget_in(ctx: &egui::Context, window: ViewportId, slot: Id) {
    let slot = slot_of(window, slot);
    ctx.data_mut(|d| d.remove_temp::<Shown>(slot));
}

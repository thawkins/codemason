//! The panel controls that act from the keyboard, recorded so the window-wide
//! key handling leaves their keys alone.
//!
//! A control drawn with [`egui::Sense::click`] is Tab-reachable, and egui
//! presses it on `Enter` and `Space` while it has the focus. Those two are
//! window-wide bindings as well: `Enter` sends the prompt's draft and `Space`
//! types a space into it. Without a record of which control holds the keyboard,
//! a reader pressing `Enter` on a request card would open the request *and*
//! send a draft.
//!
//! A panel therefore calls [`register`] for each control it draws that acts from
//! the keyboard, and the prompt's input handling asks [`holds_keyboard`] before
//! this frame's keys are routed. While one of them holds the focus the frame is
//! routed as a widget focus, which keeps `Tab`, `Shift+Tab`, `Enter` and `Space`
//! in egui's own input for the control the reader can see focused.
//!
//! [`crate::panels::plan_widget`] and [`crate::panels::question_widget`] keep the
//! equivalent record for the controls they own, because they also have to name
//! the plan or question a press belongs to. This module is the shared record for
//! the rest of the panels.
//!
//! What is typed from such a control still goes to the prompt. A pane that is
//! worked in for longer, as the workflow editor, calls `register_all_keys`
//! instead: then nothing that is typed or pasted reaches the prompt.

use egui::{Id, IdSet, ViewportId};

use crate::panel_windows::frame_nr;

/// The temporary-memory id of the record of `window`.
///
/// All windows share that memory, but each has a focus of its own, and is drawn
/// after the others in the same frame.
///
/// # Returns
///
/// The id [`holds_keyboard`] reads and [`register`] writes.
fn record_id(window: ViewportId) -> Id {
    Id::unique(("codemason_panel_keyboard_controls", window))
}

/// Forget the controls of `window`, which is closed for good.
pub(super) fn forget_window(ctx: &egui::Context, window: ViewportId) {
    ctx.data_mut(|d| d.remove::<Controls>(record_id(window)));
}

/// The controls the panels had on the frame that last drew them.
///
/// Recorded per frame and read by [`holds_keyboard`] before the next frame's
/// keys are routed, so a press belongs to the control the reader saw focused
/// rather than to whatever egui has already moved on to.
#[derive(Debug, Clone, Default)]
struct Controls {
    /// The frame ([`frame_nr`]) the record was written in, so a new frame
    /// starts a new record and a control that stopped being drawn leaves no
    /// stop behind.
    frame: u64,
    /// The egui ids of every control the draws registered.
    ids: IdSet,
    /// Those of them that keep what is typed and pasted as well.
    all_keys: IdSet,
}

/// Record that `id` is a panel control that acts from the keyboard.
///
/// Call it on every frame the control is drawn, because the record is per
/// frame: a control that scrolled out of view, or whose pane closed, must stop
/// owning the keyboard.
///
/// # Arguments
///
/// * `ctx` - the frame's context, whose temporary memory holds the record.
/// * `id` - the egui id of the control, as drawn.
pub fn register(ctx: &egui::Context, id: Id) {
    record(ctx, id, false);
}

/// [`register`] a control from which nothing may reach the prompt: neither what
/// is typed nor what is pasted.
///
/// # Arguments
///
/// * `ctx` - the frame's context, whose temporary memory holds the record.
/// * `id` - the egui id of the control, as drawn.
pub(crate) fn register_all_keys(ctx: &egui::Context, id: Id) {
    record(ctx, id, true);
}

/// Put `id` in the record of this frame.
fn record(ctx: &egui::Context, id: Id, all_keys: bool) {
    let frame = frame_nr(ctx);
    let slot = record_id(ctx.viewport_id());
    ctx.data_mut(|d| {
        let mut record = d
            .get_temp::<Controls>(slot)
            .filter(|record| record.frame == frame)
            .unwrap_or(Controls {
                frame,
                ..Controls::default()
            });
        record.ids.insert(id);
        if all_keys {
            record.all_keys.insert(id);
        }
        d.insert_temp(slot, record);
    });
}

/// Whether a control recorded by [`register`] holds the keyboard focus.
///
/// # Arguments
///
/// * `ctx` - the frame's context, whose temporary memory holds the record the
///   last draws wrote.
///
/// # Returns
///
/// `true` while one of the panels' own controls had the focus.
#[must_use]
pub fn holds_keyboard(ctx: &egui::Context) -> bool {
    let Some(focused) = ctx.memory(|m| m.focused()) else {
        return false;
    };
    let slot = record_id(ctx.viewport_id());
    ctx.data(|d| d.get_temp::<Controls>(slot))
        .is_some_and(|record| record.ids.contains(&focused))
}

/// Whether a control recorded by [`register_all_keys`] holds the keyboard focus.
///
/// # Arguments
///
/// * `ctx` - the frame's context, whose temporary memory holds the record the
///   last draws wrote.
///
/// # Returns
///
/// `true` while such a control has the focus.
#[must_use]
pub(crate) fn holds_all_keys(ctx: &egui::Context) -> bool {
    let Some(focused) = ctx.memory(|m| m.focused()) else {
        return false;
    };
    let slot = record_id(ctx.viewport_id());
    ctx.data(|d| d.get_temp::<Controls>(slot))
        .is_some_and(|record| record.all_keys.contains(&focused))
}

/// Whether the focused widget can be dragged but not pressed, as the dividers
/// between the panes.
///
/// craft-ui draws the dividers, so no panel can [`register`] them. They are Tab
/// stops that the arrow keys move. `Enter` does nothing on them, and must not
/// send the prompt's draft instead.
///
/// # Arguments
///
/// * `ctx` - the frame's context.
///
/// # Returns
///
/// `true` while such a widget has the focus.
#[must_use]
pub(crate) fn drag_only_focused(ctx: &egui::Context) -> bool {
    ctx.memory(|m| m.focused())
        .and_then(|id| ctx.read_response(id))
        .is_some_and(|widget| widget.sense.senses_drag() && !widget.sense.senses_click())
}

/// Whether [`register`] was called for `id` in the frame being drawn.
///
/// # Arguments
///
/// * `ctx` - the frame's context, whose temporary memory holds the record.
/// * `id` - the egui id of the control.
///
/// # Returns
///
/// `true` when the control was drawn in this frame and can hold the focus.
pub(crate) fn registered_now(ctx: &egui::Context, id: Id) -> bool {
    let frame = frame_nr(ctx);
    let slot = record_id(ctx.viewport_id());
    ctx.data(|d| d.get_temp::<Controls>(slot))
        .is_some_and(|record| record.frame == frame && record.ids.contains(&id))
}

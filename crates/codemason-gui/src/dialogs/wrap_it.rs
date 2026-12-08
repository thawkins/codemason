//! The **Wrap it** confirmation: the Agent tab's entry asks before it runs.
//!
//! The ribbon ([`crate::ribbon`]) opens this dialog instead of running
//! [`codemason_app_core::app::UiCommand::WrapIt`] straight away, because a Wrap
//! it press commits the session's work, pushes its branch and opens a pull
//! request: a click that lands by mistake must not start any of it. Confirm (or
//! Enter) closes the dialog and runs the command ([`show`] returns `true`);
//! Cancel, Esc or a click outside closes it and runs nothing. Enter counts only
//! while this dialog is the one in front, and a keyboard-focused Cancel answers
//! Cancel - see [`show`].
//!
//! While it is open the shell sends no keys to the App (`is_open` is part of
//! `dialogs::overlay_open`), so Enter and Esc answer this dialog rather than
//! sending the prompt or stopping a turn.
//!
//! Whether it is open is GUI state (egui memory), not App state: no other
//! frontend draws it.
//!
//! Dependencies: `egui`, and this crate's Material components and palette.

use egui::Id;

use crate::dialogs::material_modal_response;
use crate::material::button::{ButtonKind, button};
use crate::material::dialog::{dialog_actions, dialog_body};
use crate::metrics::space;
use crate::palette::Palette;

/// Title of the dialog, also its accessible name.
pub const WRAP_IT_TITLE: &str = "Wrap this session up?";

/// What the command is about to do, in the dialog's own words.
pub const WRAP_IT_BODY: &str = "This asks the focused session to commit the changes it made, push \
     the branch, open the pull request and turn Auto-fix on. Only work this session did should end \
     up in the commit.";

/// The button that runs the command. It is not "Wrap it": that is the ribbon
/// entry's own label, and the two must stay distinguishable on screen and in
/// the accessibility tree.
pub const CONFIRM_WRAP_IT: &str = "Yes, wrap it";

/// The button that closes the dialog without running anything.
pub const CANCEL_WRAP_IT: &str = "Cancel";

/// The hint under the actions, naming the keys.
pub const WRAP_IT_HINT: &str = "Enter wraps it up  Esc cancels";

/// Width of the dialog, in points.
const WIDTH: f32 = 480.0;

/// The egui memory slot of the open flag; present while the dialog is open.
fn state_id() -> Id {
    Id::unique("codemason_wrap_it")
}

/// The egui memory slot set by [`open`] until [`show`] has drawn one frame: the
/// click (or Enter) that opened the dialog must not also answer it.
fn fresh_id() -> Id {
    Id::unique("codemason_wrap_it_fresh")
}

/// Open the **Wrap it** confirmation.
///
/// # Arguments
///
/// * `ctx` - the window's context.
pub fn open(ctx: &egui::Context) {
    ctx.data_mut(|d| d.insert_temp(state_id(), true));
    ctx.data_mut(|d| d.insert_temp(fresh_id(), true));
}

/// Whether the confirmation is open.
///
/// # Arguments
///
/// * `ctx` - the window's context.
#[must_use]
pub fn is_open(ctx: &egui::Context) -> bool {
    ctx.data(|d| d.get_temp::<bool>(state_id()))
        .unwrap_or(false)
}

/// Draw the confirmation while it is open.
///
/// # Arguments
///
/// * `ctx` - the frame's context.
/// * `palette` - the colours.
///
/// # Returns
///
/// `true` when the person confirmed this frame (the dialog is then closed and
/// the caller runs the command), else `false`.
pub fn show(ctx: &egui::Context, palette: &Palette) -> bool {
    if !is_open(ctx) {
        return false;
    }
    // The first frame only draws: the press that opened the dialog is not an
    // answer to it.
    let fresh = ctx
        .data_mut(|d| d.remove_temp::<bool>(fresh_id()))
        .is_some();
    let mut confirm = false;
    let mut cancel = false;
    let modal = material_modal_response(
        ctx,
        palette,
        "codemason_wrap_it_modal",
        WRAP_IT_TITLE,
        WIDTH,
        |ui| {
            dialog_body(ui, palette, WRAP_IT_BODY);
            ui.add_space(space::LG);
            dialog_actions(ui, |ui| {
                confirm = button(ui, palette, ButtonKind::Filled, None, CONFIRM_WRAP_IT).clicked();
                cancel = button(ui, palette, ButtonKind::Text, None, CANCEL_WRAP_IT).clicked();
            });
            ui.add_space(space::LG);
            crate::dialogs::material_hint(ui, palette, WRAP_IT_HINT);
        },
    );
    // Enter answers the question only while this dialog is the one in front. A
    // running session can raise its permission dialog over this one - the shell
    // draws `dialogs::show` after this - and that dialog owns the keyboard
    // until it is answered, so Enter meant for it must not start a commit and a
    // push here. The two facts come from `ModalResponse`, which egui's own
    // Escape check reads under the same conditions, so Enter and Escape agree
    // on whose dialog it is ([`egui::ModalResponse::should_close`]).
    let entered = !fresh
        && modal.is_top_modal
        && !modal.any_popup_open
        && ctx.input(|i| i.key_pressed(egui::Key::Enter));
    // Esc or a click outside cancels too.
    let cancelled = cancel || modal.should_close();
    let confirmed = confirm || entered;
    if cancelled || confirmed {
        ctx.data_mut(|d| d.remove::<bool>(state_id()));
        // Cancel wins when both arrive: egui answers a keyboard-focused button
        // on Enter without consuming the key, so Enter on a focused Cancel
        // clicks Cancel *and* sets `entered`. The answer the person gave is the
        // one the focused button shows.
        return confirmed && !cancelled;
    }
    false
}

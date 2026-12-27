//! The confirmation a command asks before it runs: one title, one body and the
//! two buttons, shared by the Agent tab's **Wrap it** and **Review it** entries
//! ([`crate::dialogs::wrap_it`], [`crate::dialogs::review_it`]) and the Workflow
//! pane's **Cancel run** ([`crate::dialogs::workflow_cancel`]).
//!
//! A click that lands by mistake must not start any of the work either entry
//! begins. Confirm (or Enter) closes the dialog and answers `true`, so the
//! caller runs the command; Cancel, Esc or a click outside closes it and
//! answers `false`. Enter counts only while this dialog is the one in front,
//! and a keyboard-focused Cancel answers Cancel - see [`Confirmation::show`].
//! The second click of a double click is no answer, on a button or outside: the
//! first one brought the question up, and nobody has read it yet.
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

use crate::dialogs::{is_multiple_click, material_modal_response};
use crate::material::button::{ButtonKind, button};
use crate::material::dialog::{dialog_actions, dialog_body};
use crate::metrics::space;
use crate::palette::Palette;

/// Width of the dialog, in points.
const WIDTH: f32 = 480.0;

/// The texts and keys of one confirmation dialog.
pub struct Confirmation<'a> {
    /// egui memory key of the open flag (also the accessible modal's id prefix).
    id: &'static str,
    /// The modal's own egui id.
    modal_id: &'static str,
    /// Title of the dialog, also its accessible name.
    title: &'static str,
    /// What the command is about to do, in the dialog's own words.
    body: &'a str,
    /// The button that runs the command. It is not the ribbon entry's own
    /// label: the two must stay distinguishable on screen and in the
    /// accessibility tree.
    confirm: &'static str,
    /// The button that closes the dialog without running anything.
    cancel: &'static str,
    /// The hint under the actions, naming the keys.
    hint: &'static str,
}

impl<'a> Confirmation<'a> {
    /// Describes one confirmation dialog.
    ///
    /// # Arguments
    ///
    /// * `id` - the egui memory key of the open flag.
    /// * `modal_id` - the modal's own egui id, unique to the dialog.
    /// * `title` - the dialog's title and accessible name.
    /// * `body` - what the command is about to do.
    /// * `confirm` - the confirming button's label.
    /// * `cancel` - the cancelling button's label.
    /// * `hint` - the hint naming the keys.
    #[must_use]
    pub const fn new(
        id: &'static str,
        modal_id: &'static str,
        title: &'static str,
        body: &'a str,
        confirm: &'static str,
        cancel: &'static str,
        hint: &'static str,
    ) -> Self {
        Self {
            id,
            modal_id,
            title,
            body,
            confirm,
            cancel,
            hint,
        }
    }

    /// The egui memory slot of the open flag; present while the dialog is open.
    fn state_id(&self) -> Id {
        Id::unique(self.id)
    }

    /// The egui memory slot set by [`Self::open`] until [`Self::show`] has drawn
    /// one frame: the click (or Enter) that opened the dialog must not also
    /// answer it.
    fn fresh_id(&self) -> Id {
        Id::unique((self.id, "fresh"))
    }

    /// Open the confirmation.
    ///
    /// # Arguments
    ///
    /// * `ctx` - the window's context.
    pub fn open(&self, ctx: &egui::Context) {
        ctx.data_mut(|d| d.insert_temp(self.state_id(), true));
        ctx.data_mut(|d| d.insert_temp(self.fresh_id(), true));
    }

    /// Whether the confirmation is open.
    ///
    /// # Arguments
    ///
    /// * `ctx` - the window's context.
    #[must_use]
    pub fn is_open(&self, ctx: &egui::Context) -> bool {
        ctx.data(|d| d.get_temp::<bool>(self.state_id()))
            .unwrap_or(false)
    }

    /// Close the confirmation without an answer, when what it asks about is
    /// gone.
    ///
    /// # Arguments
    ///
    /// * `ctx` - the window's context.
    pub fn close(&self, ctx: &egui::Context) {
        ctx.data_mut(|d| d.remove::<bool>(self.state_id()));
        ctx.data_mut(|d| d.remove::<bool>(self.fresh_id()));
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
    /// `true` when the person confirmed this frame (the dialog is then closed
    /// and the caller runs the command), else `false`.
    pub fn show(&self, ctx: &egui::Context, palette: &Palette) -> bool {
        if !self.is_open(ctx) {
            return false;
        }
        // The first frame only draws: the press that opened the dialog is not an
        // answer to it.
        let fresh = ctx
            .data_mut(|d| d.remove_temp::<bool>(self.fresh_id()))
            .is_some();
        let mut confirm = false;
        let mut cancel = false;
        let modal = material_modal_response(ctx, palette, self.modal_id, self.title, WIDTH, |ui| {
            dialog_body(ui, palette, self.body);
            dialog_actions(ui, |ui| {
                confirm = button(ui, palette, ButtonKind::Filled, None, self.confirm).clicked();
                cancel = button(ui, palette, ButtonKind::Text, None, self.cancel).clicked();
            });
            ui.add_space(space::MD);
            crate::dialogs::material_hint(ui, palette, self.hint);
        });
        // Enter answers the question only while this dialog is the one in front.
        // A running session can raise its permission dialog over this one - the
        // shell draws `dialogs::show` after this - and that dialog owns the
        // keyboard until it is answered, so Enter meant for it must not start the
        // command here. The two facts come from `ModalResponse`, which egui's own
        // Escape check reads under the same conditions, so Enter and Escape agree
        // on whose dialog it is ([`egui::ModalResponse::should_close`]).
        let entered = !fresh
            && modal.is_top_modal
            && !modal.any_popup_open
            && ctx.input(|i| i.key_pressed(egui::Key::Enter));
        // The second click of a double click was for what was here before.
        let repeated = is_multiple_click(ctx);
        // Esc or a click outside cancels too.
        let dismissed = modal.should_close() && !(repeated && modal.backdrop_response.clicked());
        let cancelled = (cancel && !repeated) || dismissed;
        let confirmed = (confirm && !repeated) || entered;
        if cancelled || confirmed {
            ctx.data_mut(|d| d.remove::<bool>(self.state_id()));
            // Cancel wins when both arrive: egui answers a keyboard-focused
            // button on Enter without consuming the key, so Enter on a focused
            // Cancel clicks Cancel *and* sets `entered`. The answer the person
            // gave is the one the focused button shows.
            return confirmed && !cancelled;
        }
        false
    }
}

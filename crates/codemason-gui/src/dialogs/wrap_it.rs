//! The **Wrap it** confirmation: the Agent tab's entry asks before it runs.
//!
//! The ribbon ([`crate::ribbon`]) opens this dialog instead of running
//! [`codemason_app_core::app::UiCommand::WrapIt`] straight away, because a Wrap
//! it press commits the session's work, pushes its branch and opens a pull
//! request: a click that lands by mistake must not start any of it. The dialog
//! itself is [`Confirmation`]: Confirm (or Enter) closes it and runs the
//! command ([`show`] returns `true`); Cancel, Esc or a click outside closes it
//! and runs nothing.
//!
//! Whether it is open is GUI state (egui memory), not App state: no other
//! frontend draws it.
//!
//! Dependencies: `egui`, and this crate's Material components and palette.

use crate::dialogs::command_confirm::Confirmation;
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

/// The dialog's texts and keys.
const DIALOG: Confirmation = Confirmation::new(
    "codemason_wrap_it",
    "codemason_wrap_it_modal",
    WRAP_IT_TITLE,
    WRAP_IT_BODY,
    CONFIRM_WRAP_IT,
    CANCEL_WRAP_IT,
    WRAP_IT_HINT,
);

/// Open the **Wrap it** confirmation.
///
/// # Arguments
///
/// * `ctx` - the window's context.
pub fn open(ctx: &egui::Context) {
    DIALOG.open(ctx);
}

/// Whether the confirmation is open.
///
/// # Arguments
///
/// * `ctx` - the window's context.
#[must_use]
pub fn is_open(ctx: &egui::Context) -> bool {
    DIALOG.is_open(ctx)
}

/// Close the dialog without doing anything, as Escape does.
pub(super) fn close(ctx: &egui::Context) {
    DIALOG.close(ctx);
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
    DIALOG.show(ctx, palette)
}

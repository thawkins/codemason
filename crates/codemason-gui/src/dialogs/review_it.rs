//! The **Review it** confirmation: the Agent tab's entry asks before it runs.
//!
//! The ribbon ([`crate::ribbon`]) opens this dialog instead of running
//! [`codemason_app_core::app::UiCommand::ReviewIt`] straight away, because a
//! Review it press spends a model call and posts a review on the pull request
//! the session is bound to: a click that lands by mistake must not start one.
//! The dialog itself is [`Confirmation`]: Confirm (or Enter) closes it and runs
//! the command ([`show`] returns `true`); Cancel, Esc or a click outside closes
//! it and runs nothing.
//!
//! Whether it is open is GUI state (egui memory), not App state: no other
//! frontend draws it.
//!
//! Dependencies: `egui`, and this crate's Material components and palette.

use crate::dialogs::command_confirm::Confirmation;
use crate::palette::Palette;

/// Title of the dialog, also its accessible name.
pub const REVIEW_IT_TITLE: &str = "Review this pull request?";

/// What the command is about to do, in the dialog's own words.
pub const REVIEW_IT_BODY: &str = "This asks CodeMason to review the GitHub pull request this \
     session is bound to, as `/review` does: the reviewer reads the diff in a worktree of its own \
     and posts one comment per finding. With reviews turned off it turns them on first, then \
     runs the review.";

/// The button that runs the command. It is not "Review it": that is the ribbon
/// entry's own label, and the two must stay distinguishable on screen and in
/// the accessibility tree.
pub const CONFIRM_REVIEW_IT: &str = "Yes, review it";

/// The button that closes the dialog without running anything.
pub const CANCEL_REVIEW_IT: &str = "Cancel";

/// The hint under the actions, naming the keys.
pub const REVIEW_IT_HINT: &str = "Enter reviews it  Esc cancels";

/// The dialog's texts and keys.
const DIALOG: Confirmation = Confirmation::new(
    "codemason_review_it",
    "codemason_review_it_modal",
    REVIEW_IT_TITLE,
    REVIEW_IT_BODY,
    CONFIRM_REVIEW_IT,
    CANCEL_REVIEW_IT,
    REVIEW_IT_HINT,
);

/// Open the **Review it** confirmation.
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

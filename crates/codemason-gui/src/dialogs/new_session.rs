//! The `New session` dialog, over `App::sidebar.new_session`.
//!
//! app-core runs the dialog as a small form
//! (`codemason_app_core::new_session_dialog`): `Tab` / `Shift+Tab` move
//! between the name and (for a session on its own branch) the branch, `Enter`
//! starts the session - in the project the dialog was opened on and, for a
//! session on its own branch, in a fresh worktree at the branch shown - and
//! `Esc` cancels. Those reach the App through the router, as in the TUI. The
//! fields are Material outlined fields bound to the App's own `InputField`s
//! ([`outlined_bound_field`]), so egui edits them: a click or drag places the
//! caret and selects, and `Ctrl+A` / `Ctrl+C` / `Ctrl+X` / `Ctrl+V` work as in
//! any other text field.
//!
//! A supporting line above the fields says whether the session gets its own
//! worktree. Start sends Enter and Cancel sends Esc. A refusal (a checkout
//! outside the permitted roots, a branch that already has a worktree, a blank
//! branch) keeps the dialog open with the reason, so the fields can be
//! changed or the dialog cancelled.
//!
//! The dialog is one of the App's input locks, so the prompt treats it as
//! one; typing goes to the focused field, never to the prompt behind it.
//!
//! Dependencies: `codemason-app-core` and `egui`.

use codemason_app_core::app::App;
use codemason_app_core::input_event::Key;
use codemason_app_core::new_session_dialog::Field;

use super::{material_actions, material_hint, material_modal, plain};
use crate::material::text_field::{
    focus_led_by, outlined_bound_field, outlined_bound_field_with_id,
};
use crate::metrics::{space, text_size};
use crate::palette::{palette_for, rgb};

/// The button that starts the session (Enter).
pub const CREATE: &str = "Create";

/// The button that closes the dialog without starting anything (Esc).
pub const CANCEL: &str = "Cancel";

/// Label, and accessible name, of the name field.
pub const NAME_LABEL: &str = "Session name";

/// The editor id of the name field. Its own, not the label's: the Rename and
/// New session dialogs share the label, and a shared id would share egui's
/// undo history between them (audit GU-15).
#[must_use]
pub fn name_field_id() -> egui::Id {
    egui::Id::unique(("new_session_dialog", NAME_LABEL))
}

/// Label, and accessible name, of the branch field.
pub const BRANCH_LABEL: &str = "Branch";

/// Width of the dialog's content, in points.
const WIDTH: f32 = 440.0;

/// The line above the fields: where the session will run.
const BRANCH_HINT: &str = "Gets its own git worktree at this branch";

/// The line above the field for a session in the project's own worktree.
const WORKTREE_HINT: &str = "Runs in the project's worktree";

/// The keys the dialog answers to.
const HINT: &str = "Tab next field  Enter create  Esc cancel";

/// Rewrite this frame's pastes as the text they hold, so they go through the
/// router in their own place in the frame.
///
/// `egui` turns `Ctrl+V` into an `Event::Paste`, which is not a key press, so
/// the router never forwards it. Rewritten as an `Event::Text`, a paste is
/// delivered as the characters it holds, in the position the frame holds it:
/// the field that has the keyboard at that point takes it
/// (`new_session_dialog::handle_key`), a `Tab` before it has already moved the
/// keyboard, a `Tab` after it has not, and the ordinary typing around it lands
/// where it was typed.
///
/// A paste while one of the fields is being edited is the editor's own: egui
/// applies it at the caret and replaces the selection, so it is left alone to
/// avoid inserting it twice.
///
/// The dialog is one of the App's input locks, so the prompt behind it takes
/// none of this.
///
/// # Arguments
///
/// * `ctx` - the frame's context, before the router reads input.
/// * `app` - the App whose `New session` dialog is open.
pub fn prepare(ctx: &egui::Context, app: &mut App) {
    if app.sidebar.new_session.is_none() || ctx.text_edit_focused() {
        return;
    }
    super::rewrite_pastes_as_text(ctx);
}

/// Draw the `New session` dialog while the App shows it.
///
/// # Arguments
///
/// * `ctx` - the frame's context.
/// * `app` - the App whose `sidebar.new_session` is drawn.
///
/// # Returns
///
/// `true` while the dialog is open.
pub fn show(ctx: &egui::Context, app: &mut App) -> bool {
    let palette = palette_for(app, ctx);
    let Some(dialog) = app.sidebar.new_session.as_mut() else {
        return false;
    };
    let title = dialog.title();
    let hint = if dialog.branch.is_some() {
        BRANCH_HINT
    } else {
        WORKTREE_HINT
    };
    let error = dialog.error.clone();
    material_modal(
        ctx,
        &palette,
        "codemason_new_session_dialog",
        &title,
        WIDTH,
        |ui| {
            ui.label(
                egui::RichText::new(hint)
                    .size(text_size::SMALL)
                    .color(rgb(palette.m3.on_surface_variant)),
            );
            ui.add_space(space::SM);
            let name = outlined_bound_field_with_id(
                ui,
                &palette,
                name_field_id(),
                NAME_LABEL,
                &mut dialog.name,
                None,
                false,
                0,
            );
            let branch = dialog.branch.as_mut().map(|branch| {
                ui.add_space(space::SM);
                outlined_bound_field(ui, &palette, BRANCH_LABEL, branch, None, false, 0)
            });
            // A click into a field makes egui give it the keyboard, and the
            // App's own `Tab` / `Shift+Tab` moves its `focus`; only a field that
            // has just gained the keyboard leads here, so a `Tab` is not undone
            // by the editor it left behind (see [`focus_led_by`]).
            if focus_led_by(&name, dialog.focus == Field::Name) {
                dialog.focus = Field::Name;
            } else if let Some(branch) = branch.as_ref()
                && focus_led_by(branch, dialog.focus == Field::Branch)
            {
                dialog.focus = Field::Branch;
            }
            if let Some(error) = error.as_deref() {
                ui.add_space(space::SM);
                crate::material::dialog::dialog_error(ui, &palette, error);
            }
            ui.add_space(space::LG);
            material_actions(
                ui,
                &palette,
                &[(CREATE, plain(Key::Enter)), (CANCEL, plain(Key::Esc))],
                true,
            );
            ui.add_space(space::MD);
            material_hint(ui, &palette, HINT);
        },
    );
    true
}

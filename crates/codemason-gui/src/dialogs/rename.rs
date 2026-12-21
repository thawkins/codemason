//! The `Rename session` dialog, over `App::sidebar.rename`.
//!
//! app-core runs the dialog as a one-field form
//! (`codemason_app_core::rename_dialog`): `Enter` saves and `Esc` cancels, and
//! every one of those reaches the App through the router, as in the TUI. The
//! name field is a Material outlined field bound to the App's own
//! `InputField` ([`outlined_bound_field`]), so egui edits it: a click or drag
//! places the caret and selects, and `Ctrl+A` / `Ctrl+C` / `Ctrl+X` /
//! `Ctrl+V` work as in any other text field.
//!
//! The session's current title is shown under the field; a refusal (a blank
//! name) stays in the dialog with the reason. Save sends Enter and Cancel
//! sends Esc.
//!
//! The dialog is one of the App's input locks, so the prompt treats it as one;
//! typing goes to the field, never to the prompt behind it.
//!
//! Dependencies: `codemason-app-core` and `egui`.
//!
//! [`outlined_bound_field`]: crate::material::text_field::outlined_bound_field

use codemason_app_core::app::App;
use codemason_app_core::input_event::Key;

use super::{material_actions, material_hint, material_modal, plain};
use crate::material::text_field::outlined_bound_field_with_id;
use crate::metrics::space;
use crate::palette::palette_for;

/// The button that saves the name (Enter).
pub const SAVE: &str = "Save";

/// The button that closes the dialog without renaming (Esc).
pub const CANCEL: &str = "Cancel";

/// Label, and accessible name, of the name field.
pub const NAME_LABEL: &str = "Session name";

/// The editor id of the name field. Its own, not the label's: the Rename and
/// New session dialogs share the label, and a shared id would share egui's
/// undo history between them (audit GU-15).
#[must_use]
pub fn name_field_id() -> egui::Id {
    egui::Id::unique(("rename_dialog", NAME_LABEL))
}

/// Width of the dialog's content, in points.
const WIDTH: f32 = 440.0;

/// The keys the dialog answers to.
const HINT: &str = "Enter save  Esc cancel";

/// Title of the dialog.
#[must_use]
pub fn rename_title() -> &'static str {
    "Rename session"
}

/// Rewrite this frame's pastes as the text they hold, so they go through the
/// router as the characters they carry rather than being lost.
///
/// `egui` turns `Ctrl+V` into an `Event::Paste`, which is not a key press, so
/// the router never forwards it. A paste while the name field is being edited
/// is the editor's own - egui applies it at the caret and replaces the
/// selection - so it is left alone to avoid inserting it twice.
///
/// # Arguments
///
/// * `ctx` - the frame's context, before the router reads input.
/// * `app` - the App whose `Rename session` dialog is open.
pub fn prepare(ctx: &egui::Context, app: &mut App) {
    if app.sidebar.rename.is_none() || ctx.text_edit_focused() {
        return;
    }
    super::rewrite_pastes_as_text(ctx);
}

/// Draw the `Rename session` dialog while the App shows it.
///
/// # Arguments
///
/// * `ctx` - the frame's context.
/// * `app` - the App whose `sidebar.rename` is drawn.
///
/// # Returns
///
/// `true` while the dialog is open.
pub fn show(ctx: &egui::Context, app: &mut App) -> bool {
    let palette = palette_for(app, ctx);
    let title = rename_title();
    let Some(dialog) = app.sidebar.rename.as_mut() else {
        return false;
    };
    let current = dialog.current.clone();
    let error = dialog.error.clone();
    material_modal(
        ctx,
        &palette,
        "codemason_rename_session_dialog",
        title,
        WIDTH,
        |ui| {
            let supporting = if current.is_empty() {
                "This session is untitled".to_string()
            } else {
                format!("Currently: {current}")
            };
            outlined_bound_field_with_id(
                ui,
                &palette,
                name_field_id(),
                NAME_LABEL,
                &mut dialog.name,
                Some(&supporting),
                error.is_some(),
                0,
            );
            if let Some(error) = error.as_deref() {
                ui.add_space(space::SM);
                crate::material::dialog::dialog_error(ui, &palette, error);
            }
            ui.add_space(space::LG);
            material_actions(
                ui,
                &palette,
                &[(SAVE, plain(Key::Enter)), (CANCEL, plain(Key::Esc))],
                dialog.session_name().is_some(),
            );
            ui.add_space(space::MD);
            material_hint(ui, &palette, HINT);
        },
    );
    true
}

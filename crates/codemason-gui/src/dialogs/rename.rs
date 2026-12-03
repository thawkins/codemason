//! The `Rename session` dialog, over `App::sidebar.rename`.
//!
//! app-core runs the dialog as a one-field form
//! (`codemason_app_core::rename_dialog`): typed characters edit the name, the
//! usual editing keys edit it, `Enter` saves and `Esc` cancels. Every one of
//! those reaches the App through the router, as in the TUI. A paste is
//! rewritten as the text it holds ([`prepare`]), so it goes through the router
//! in its own place in the frame.
//!
//! The field is drawn as a Material outlined field showing what the App
//! holds, with the session's current title under it; a click on it moves the
//! caret to the character it landed on (and drops the selection the dialog
//! opened with, so typing lands at the click); a refusal (a blank name)
//! stays in the dialog with the reason. Save sends Enter and Cancel sends Esc.
//!
//! The dialog is one of the App's input locks, so the prompt treats it as one;
//! typing goes to the field, never to the prompt behind it.
//!
//! Dependencies: `codemason-app-core` and `egui`.

use codemason_app_core::app::App;
use codemason_app_core::input_event::Key;

use super::{material_actions, material_hint, material_modal, plain};
use crate::material::text_field::{ValueCursor, outlined_editable_value};
use crate::metrics::{space, text_size};
use crate::palette::{palette_for, rgb};

/// The button that saves the name (Enter).
pub const SAVE: &str = "Save";

/// The button that closes the dialog without renaming (Esc).
pub const CANCEL: &str = "Cancel";

/// Label, and accessible name, of the name field.
pub const NAME_LABEL: &str = "Session name";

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
/// router in their own place in the frame (as the `New session` dialog's
/// [`super::new_session::prepare`] does).
///
/// # Arguments
///
/// * `ctx` - the frame's context, before the router reads input.
/// * `app` - the App whose `Rename session` dialog is open.
pub fn prepare(ctx: &egui::Context, app: &mut App) {
    if app.sidebar.rename.is_none() {
        return;
    }
    ctx.input_mut(|input| {
        for event in &mut input.events {
            if let egui::Event::Paste(text) = event {
                *event = egui::Event::Text(text.clone());
            }
        }
    });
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
    let Some(dialog) = app.sidebar.rename.as_ref() else {
        return false;
    };
    let title = rename_title();
    let current = dialog.current.clone();
    // A click on the field says "the caret goes here"; the caret belongs to the
    // App's field, so it is moved after the dialog is drawn (the field is
    // borrowed immutably while it draws).
    let mut press: Option<usize> = None;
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
            let (_, hit) = outlined_editable_value(
                ui,
                &palette,
                NAME_LABEL,
                dialog.name.text(),
                true,
                Some(&supporting),
                dialog.error.is_some(),
                Some(ValueCursor::of(&dialog.name)),
            );
            if let Some(hit) = hit {
                press = Some(hit.index);
            }
            if let Some(error) = dialog.error.as_deref() {
                ui.add_space(space::SM);
                ui.label(
                    egui::RichText::new(error)
                        .size(text_size::BODY)
                        .color(rgb(palette.m3.error)),
                );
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
    if let Some(index) = press
        && let Some(dialog) = app.sidebar.rename.as_mut()
    {
        dialog.set_caret(index);
    }
    true
}

//! The `New session` dialog, over `App::sidebar.new_session`.
//!
//! app-core runs the dialog as a small form
//! (`codemason_app_core::new_session_dialog`): typed characters fill the
//! focused field, the usual editing keys edit it, `Tab` / `Shift+Tab` move
//! between the name and (for a session on its own branch) the branch, `Enter`
//! starts the session - in the project the dialog was opened on and, for a
//! session on its own branch, in a fresh worktree at the branch shown - and
//! `Esc` cancels. The keys reach the App through the router, as in the TUI.
//!
//! The fields are drawn as Material outlined fields showing what the App
//! holds; a supporting line above them says whether the session gets its own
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
use crate::material::text_field::outlined_value;
use crate::metrics::{space, text_size};
use crate::palette::{palette_for, rgb};

/// The button that starts the session (Enter).
pub const CREATE: &str = "Create";

/// The button that closes the dialog without starting anything (Esc).
pub const CANCEL: &str = "Cancel";

/// Label, and accessible name, of the name field.
pub const NAME_LABEL: &str = "Session name";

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

/// Send this frame's pastes to the App, which puts them in the focused field
/// (`App::handle_paste_text`).
///
/// # Arguments
///
/// * `ctx` - the frame's context, before the router reads input.
/// * `app` - the App whose `New session` dialog is open.
pub fn prepare(ctx: &egui::Context, app: &mut App) {
    let mut pasted = Vec::new();
    ctx.input_mut(|input| {
        input.events.retain(|event| match event {
            egui::Event::Paste(text) => {
                pasted.push(text.clone());
                false
            }
            _ => true,
        });
    });
    for text in pasted {
        app.handle_paste_text(&text);
    }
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
    let Some(dialog) = app.sidebar.new_session.as_ref() else {
        return false;
    };
    let title = dialog.title();
    let hint = if dialog.branch.is_some() {
        BRANCH_HINT
    } else {
        WORKTREE_HINT
    };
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
            outlined_value(
                ui,
                &palette,
                NAME_LABEL,
                dialog.name.text(),
                dialog.focus == Field::Name,
                None,
                false,
            );
            if let Some(branch) = &dialog.branch {
                ui.add_space(space::SM);
                outlined_value(
                    ui,
                    &palette,
                    BRANCH_LABEL,
                    branch.text(),
                    dialog.focus == Field::Branch,
                    None,
                    false,
                );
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
                &[(CREATE, plain(Key::Enter)), (CANCEL, plain(Key::Esc))],
                true,
            );
            ui.add_space(space::MD);
            material_hint(ui, &palette, HINT);
        },
    );
    true
}

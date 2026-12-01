//! The `New session` dialog, over `App::sidebar.new_session`.
//!
//! app-core runs the dialog as a small form
//! (`codemason_app_core::new_session_dialog`): typed characters fill the
//! focused field, the usual editing keys edit it, `Tab` / `Shift+Tab` move
//! between the name and (for a session on its own branch) the branch, `Enter`
//! starts the session - in the project the dialog was opened on and, for a
//! session on its own branch, in a fresh worktree at the branch shown - and
//! `Esc` cancels. The typing keys reach the App through the router, as in the
//! TUI; a `Tab` and a paste are taken in the frame's own order
//! ([`prepare`]), so a paste that follows a `Tab` in one frame lands in the
//! field that `Tab` selected.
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

/// One input event this frame, taken out of `input.events` so it is applied
/// in the order the frame holds it.
enum Step {
    /// `Tab` / `Shift+Tab`: the keyboard moves to the other field.
    Focus(Key),
    /// `Paste`: its text goes into the field that has the keyboard.
    Paste(String),
}

/// Send this frame's focus moves and pastes to the App, in the order the frame
/// holds them, so a paste lands in the field a `Tab` before it selected.
///
/// Both are taken here rather than left to the router: `Event::Paste` is not a
/// key press, so the router never sees it, and a `Tab` left to the router would
/// move the keyboard only after this function had already pasted, which put
/// `Tab` then `Paste` in one frame into the field the `Tab` was leaving
/// (`App::handle_paste_text` for the paste,
/// `new_session_dialog::handle_key` for the focus move).
///
/// # Arguments
///
/// * `ctx` - the frame's context, before the router reads input.
/// * `app` - the App whose `New session` dialog is open.
pub fn prepare(ctx: &egui::Context, app: &mut App) {
    let Some(on_branch) = app
        .sidebar
        .new_session
        .as_ref()
        .map(|dialog| dialog.branch.is_some())
    else {
        return;
    };
    let mut steps = Vec::new();
    ctx.input_mut(|input| {
        let mut keep = Vec::with_capacity(input.events.len());
        for event in std::mem::take(&mut input.events) {
            match &event {
                egui::Event::Paste(text) => steps.push(Step::Paste(text.clone())),
                // A dialog with no branch has one field, so `Tab` keeps its
                // usual meaning and stays for the router.
                egui::Event::Key {
                    key: egui::Key::Tab,
                    pressed: true,
                    modifiers,
                    ..
                } if on_branch => steps.push(Step::Focus(if modifiers.shift {
                    Key::BackTab
                } else {
                    Key::Tab
                })),
                _ => keep.push(event),
            }
        }
        input.events = keep;
    });
    for step in steps {
        match step {
            Step::Focus(key) => {
                codemason_app_core::new_session_dialog::handle_key(app, plain(key));
            }
            Step::Paste(text) => app.handle_paste_text(&text),
        }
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

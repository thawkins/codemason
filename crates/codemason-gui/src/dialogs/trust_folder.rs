//! The trust-folder confirmation: the File tab's **Open** and **New** entries
//! ask before a folder they picked, outside every permitted root, becomes one.
//!
//! A folder the launch directory or a configured `dirs.allowed_roots` entry
//! already permits opens at once (`App::session_path_permitted`) and never
//! reaches this dialog. A folder chosen through the native picker that may lie
//! outside both cannot be opened until the user trusts it. **Trust folder** (or Enter) adds it to the user-global
//! `codemason.json` through [`App::add_allowed_root`] - the same effect as
//! `/dirs add roots <path> --global` and reloaded at once - and then lets the
//! caller run the action that asked for the folder (`App::add_project` for Open,
//! `App::new_session_in_dir` for New). Cancel, Esc, the
//! headline's close or a click outside closes the dialog and runs nothing, so
//! the folder is neither trusted nor opened.
//!
//! The body names the chosen folder, so the question is answered about a path
//! the reader can see. Enter trusts it while the dialog is the one in front and
//! Esc cancels, as the other confirmations do; a save that fails stays in the
//! dialog with its reason and does not run the action.
//!
//! Whether it is open is GUI state (egui memory), not App state: no other
//! frontend draws it. While it is up the shell sends no keys to the App
//! (`is_open` is part of [`crate::dialogs::overlay_open`]).
//!
//! Dependencies: `codemason-app-core` (the App and its root settings), `egui`,
//! and this crate's Material components and palette.

use std::path::{Path, PathBuf};

use codemason_app_core::app::App;
use egui::Id;

use crate::dialogs::{locks_prompt, material_modal_closable, saved_in};
use crate::material::button::{ButtonKind, button};
use crate::material::dialog::{dialog_actions, dialog_body, dialog_error};
use crate::metrics::space;
use crate::palette::Palette;
use crate::platform::files::FileIntent;

/// Title of the dialog, also its accessible name.
pub const TITLE: &str = "Trust this folder?";

/// The button that trusts the folder and runs the action.
pub const TRUST: &str = "Trust folder";

/// The button that closes the dialog without trusting or opening anything.
pub const CANCEL: &str = "Cancel";

/// The accessible name (and hover text) of the dialog's close ("X") button.
pub const CLOSE: &str = "Close";

/// Width of the dialog, in points.
const WIDTH: f32 = 520.0;

/// What the dialog holds while it is open.
#[derive(Debug, Clone)]
struct State {
    /// The folder the picker chose.
    path: PathBuf,
    /// The action the folder was chosen for (`OpenProject` or `NewProjectDir`).
    intent: FileIntent,
    /// What the last attempt to add the root refused with.
    error: Option<String>,
}

/// The egui memory slot of the dialog's state; present while it is open.
fn state_id() -> Id {
    Id::unique("codemason_trust_folder_dialog")
}

/// The egui memory slot set by [`open`] until [`show`] has drawn one frame: the
/// key press that ended the folder picker must not also answer the dialog.
fn fresh_id() -> Id {
    Id::unique(("codemason_trust_folder_dialog", "fresh"))
}

/// Open the confirmation for `path`, chosen for `intent`.
///
/// # Arguments
///
/// * `ctx` - the frame's context.
/// * `path` - the folder the picker chose.
/// * `intent` - what the folder is for.
pub fn open(ctx: &egui::Context, path: &Path, intent: FileIntent) {
    ctx.data_mut(|d| {
        d.insert_temp(
            state_id(),
            State {
                path: path.to_path_buf(),
                intent,
                error: None,
            },
        );
        d.insert_temp(fresh_id(), true);
    });
}

/// Whether the confirmation is open.
///
/// # Arguments
///
/// * `ctx` - the window's context.
#[must_use]
pub fn is_open(ctx: &egui::Context) -> bool {
    ctx.data(|d| d.get_temp::<State>(state_id())).is_some()
}

/// Close the dialog without doing anything, as Escape does.
pub(super) fn close(ctx: &egui::Context) {
    ctx.data_mut(|d| d.remove::<State>(state_id()));
}

/// Draw the confirmation while it is open.
///
/// # Arguments
///
/// * `ctx` - the frame's context.
/// * `app` - the App the trusted root is saved through.
/// * `palette` - the colours.
///
/// # Returns
///
/// `Some((path, intent))` on the frame the reader trusts the folder (the root
/// is then saved and the caller runs the action), else `None`.
pub fn show(
    ctx: &egui::Context,
    app: &mut App,
    palette: &Palette,
) -> Option<(PathBuf, FileIntent)> {
    let mut state = ctx.data(|d| d.get_temp::<State>(state_id()))?;
    // A modal of the App's own owns the keyboard: it is drawn in place of this
    // dialog, and this one waits in the context until it closes.
    if locks_prompt(app) {
        return None;
    }
    // The first frame only draws: the press that closed the picker is not an
    // answer to this question.
    let fresh = ctx
        .data_mut(|d| d.remove_temp::<bool>(fresh_id()))
        .is_some();
    let mut trust = false;
    let mut cancel = false;
    let (modal, headline_closed) = material_modal_closable(
        ctx,
        palette,
        "codemason_trust_folder_modal",
        TITLE,
        WIDTH,
        CLOSE,
        |ui| {
            dialog_body(
                ui,
                palette,
                &format!(
                    "Allow codemason to open projects and sessions in `{}`?",
                    state.path.display()
                ),
            );
            dialog_body(
                ui,
                palette,
                &format!(
                    "Trusting it adds the folder to {} under dirs.allowed_roots, and it \
                     becomes available at once.",
                    saved_in()
                ),
            );
            if let Some(error) = state.error.as_deref() {
                ui.add_space(space::SM);
                dialog_error(ui, palette, error);
            }
            ui.add_space(space::LG);
            dialog_actions(ui, |ui| {
                trust = button(ui, palette, ButtonKind::Filled, None, TRUST).clicked();
                cancel = button(ui, palette, ButtonKind::Text, None, CANCEL).clicked();
            });
        },
    );
    // Enter trusts while this dialog is the one in front (the same condition
    // `ModalResponse::should_close` reads for Escape).
    let entered = !fresh
        && modal.is_top_modal
        && !modal.any_popup_open
        && ctx.input(|i| i.key_pressed(egui::Key::Enter));
    let cancelled = cancel || headline_closed || modal.should_close();
    // Cancel wins when both arrive: egui answers a keyboard-focused Cancel on
    // Enter without consuming the key.
    if cancelled {
        ctx.data_mut(|d| d.remove::<State>(state_id()));
        return None;
    }
    if trust || entered {
        let path = state.path.display().to_string();
        match app.add_allowed_root(&path) {
            Ok(()) => {
                ctx.data_mut(|d| d.remove::<State>(state_id()));
                return Some((state.path, state.intent));
            }
            Err(message) => {
                state.error = Some(message);
                ctx.data_mut(|d| d.insert_temp(state_id(), state));
                return None;
            }
        }
    }
    ctx.data_mut(|d| d.insert_temp(state_id(), state));
    None
}

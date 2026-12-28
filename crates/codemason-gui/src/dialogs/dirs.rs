//! The `Config > Setup > Dirs` dialog: every permitted root the runtime
//! enforces now, each with a **Test** and a **Remove** button, and a folder
//! picker that adds a new one.
//!
//! The list is what `/dirs show` prints (`dirs.allowed_roots`), read from the
//! runtime directory lists when the dialog opens ([`App::dirs_settings`]). A
//! root is added from the native folder picker ([`FileIntent::AddRoot`]) and
//! goes through [`App::add_allowed_root`], which is the same effect as
//! `/dirs add roots <path>`: the folder is written into the user-global
//! `codemason.json` or the `--config` file, the runtime directory lists and the session
//! processor's config cache are reloaded, and the next folder check accepts it
//! without a restart. **Remove** goes through [`App::remove_allowed_root`],
//! taking the folder back out of that file and applying that at once
//! too. **Test** asks [`App::test_allowed_root`] whether the folder exists, is a
//! directory and is not blocked by an enforced denylist pattern, and shows the
//! answer under the row. [`refresh`] updates the open dialog's list once a pick
//! has landed.
//!
//! Whether it is open, the roots shown and the last test answers are GUI state
//! (egui memory), not App state: no other frontend draws this dialog. Its
//! buttons act locally rather than sending app-core keys, which is why it is one
//! of the overlays [`crate::dialogs::overlay_open`] reports: while it is up the
//! shell sends no keys to the App.
//!
//! Dependencies: `codemason-app-core` (the App, its roots snapshot and root
//! checks), `codemason-config` (whether there is a `--config` file), `egui`, and this crate's Material components and palette.

use std::collections::HashMap;

use codemason_app_core::app::{App, DirsSettings, RootTest};
use codemason_config::Config;
use egui::Id;

use crate::dialogs::{body_height, material_hint, material_modal_closable};
use crate::material::button::{ButtonKind, button};
use crate::material::card::{CardKind, card_frame};
use crate::material::dialog::{dialog_actions, dialog_error};
use crate::metrics::{space, text_size};
use crate::palette::{Palette, rgb};
use crate::platform::files::{self, FileIntent};

/// Title of the dialog, also its accessible name.
pub const TITLE: &str = "Dirs";

/// The button that opens the folder picker for a new root.
pub const ADD_FOLDER: &str = "Add folder...";

/// The button on each root that checks the folder for a denylist block.
pub const TEST: &str = "Test";

/// The button on each root that removes it from the user roots.
pub const REMOVE: &str = "Remove";

/// The button that closes the dialog.
pub const CLOSE: &str = "Close";

/// The accessible name (and hover text) of the dialog's close ("X") button.
pub const CLOSE_LABEL: &str = "Close dialog";

/// The hint shown while no root is configured.
pub const EMPTY: &str = "No roots are configured. Only the launch directory is allowed.";

/// Width of the dialog, in points.
const WIDTH: f32 = 560.0;

/// The share of the window's height the root cards may take.
const CARDS_SHARE: f32 = 0.6;

/// The points the rest of the dialog needs: its headline, the hint above the
/// cards and the action row.
const CHROME: f32 = 210.0;

/// What the dialog holds while it is open.
#[derive(Debug, Clone)]
struct State {
    /// The permitted roots as the runtime reports them.
    roots: Vec<String>,
    /// The last **Test** answer for each root, keyed by the root path.
    tested: HashMap<String, RootTest>,
    /// What the last read or add refused with, shown above the cards.
    error: Option<String>,
}

/// The file that the roots are saved in, as the dialog names it.
fn saved_in() -> String {
    Config::config_write_target().map_or_else(
        || "the user-global codemason.json".to_string(),
        |file| format!("the --config file {}", file.display()),
    )
}

/// The egui memory slot of the dialog's state; present while it is open.
fn state_id() -> Id {
    Id::unique("codemason_dirs_dialog")
}

/// Open the dialog on `settings`.
///
/// The roots are passed in rather than read here so that a caller decides what
/// snapshot the dialog starts from: the window reads the runtime's
/// ([`App::dirs_settings`]), a test hands over one it built.
///
/// # Arguments
///
/// * `ctx` - the frame's context.
/// * `settings` - the permitted roots the dialog lists.
pub fn open(ctx: &egui::Context, settings: DirsSettings) {
    ctx.data_mut(|d| {
        d.insert_temp(
            state_id(),
            State {
                roots: settings.allowed_roots,
                tested: HashMap::new(),
                error: None,
            },
        );
    });
}

/// Open the dialog on the roots `app` enforces now.
///
/// # Arguments
///
/// * `ctx` - the frame's context.
/// * `app` - the App whose permitted roots are listed.
pub fn open_for_app(ctx: &egui::Context, app: &App) {
    open(ctx, app.dirs_settings());
}

/// Reload the open dialog's list from `app`, clearing any earlier error.
///
/// Called once a root picked for the dialog has been saved so the new root is
/// listed at once; a closed dialog is left closed.
///
/// # Arguments
///
/// * `ctx` - the frame's context.
/// * `app` - the App whose permitted roots are listed.
pub fn refresh(ctx: &egui::Context, app: &App) {
    let Some(mut state) = ctx.data(|d| d.get_temp::<State>(state_id())) else {
        return;
    };
    state.roots = app.dirs_settings().allowed_roots;
    state.error = None;
    ctx.data_mut(|d| d.insert_temp(state_id(), state));
}

/// Show `message` in the open dialog, keeping its list as it is.
///
/// Called when a picked folder could not be saved as a root; a closed dialog is
/// left closed.
///
/// # Arguments
///
/// * `ctx` - the frame's context.
/// * `message` - what the add refused with.
pub fn set_error(ctx: &egui::Context, message: String) {
    let Some(mut state) = ctx.data(|d| d.get_temp::<State>(state_id())) else {
        return;
    };
    state.error = Some(message);
    ctx.data_mut(|d| d.insert_temp(state_id(), state));
}

/// Whether the dialog is open.
///
/// # Arguments
///
/// * `ctx` - the window's context.
#[must_use]
pub fn is_open(ctx: &egui::Context) -> bool {
    ctx.data(|d| d.get_temp::<State>(state_id())).is_some()
}

/// Draw the dialog while it is open.
///
/// # Arguments
///
/// * `ctx` - the frame's context.
/// * `app` - the App a root's **Test** and **Remove** act on.
/// * `palette` - the colours.
///
/// # Returns
///
/// `true` while the dialog is open (it reports `false` on the frame that closes
/// it).
pub fn show(ctx: &egui::Context, app: &mut App, palette: &Palette) -> bool {
    let Some(mut state) = ctx.data(|d| d.get_temp::<State>(state_id())) else {
        return false;
    };
    let mut add = false;
    let mut close = false;
    let mut test: Option<String> = None;
    let mut remove: Option<String> = None;
    let (modal, headline_closed) = material_modal_closable(
        ctx,
        palette,
        "codemason_dirs_modal",
        TITLE,
        WIDTH,
        CLOSE_LABEL,
        |ui| {
            material_hint(
                ui,
                palette,
                &format!(
                    "Folders projects and sessions may open in besides the launch directory. \
                     Each is saved in {} under dirs.allowed_roots and applies at once.",
                    saved_in()
                ),
            );
            ui.add_space(space::MD);
            if let Some(error) = state.error.as_deref() {
                dialog_error(ui, palette, error);
            }
            if state.roots.is_empty() {
                ui.label(
                    egui::RichText::new(EMPTY)
                        .size(text_size::BODY)
                        .color(rgb(palette.m3.on_surface_variant)),
                );
            } else {
                let height = body_height(ui.ctx(), CARDS_SHARE, CHROME);
                egui::ScrollArea::vertical()
                    .id_salt("codemason_dirs_roots")
                    .max_height(height)
                    .auto_shrink([false, true])
                    .show(ui, |ui| {
                        for root in &state.roots {
                            let (card_test, card_remove) =
                                root_card(ui, palette, root, state.tested.get(root));
                            if card_test {
                                test = Some(root.clone());
                            }
                            if card_remove {
                                remove = Some(root.clone());
                            }
                            ui.add_space(space::SM);
                        }
                    });
            }
            ui.add_space(space::LG);
            dialog_actions(ui, |ui| {
                add = button(ui, palette, ButtonKind::Filled, None, ADD_FOLDER).clicked();
                close = button(ui, palette, ButtonKind::Text, None, CLOSE).clicked();
            });
        },
    );
    if let Some(root) = test {
        let result = app.test_allowed_root(&root);
        state.tested.insert(root, result);
    }
    if let Some(root) = remove {
        match app.remove_allowed_root(&root) {
            Ok(true) => {
                state.tested.remove(&root);
                state.roots = app.dirs_settings().allowed_roots;
                state.error = None;
            }
            Ok(false) => {
                state.error = Some(format!("`{root}` is not set in {}.", saved_in()));
                state.roots = app.dirs_settings().allowed_roots;
            }
            Err(message) => state.error = Some(message),
        }
    }
    if add {
        // The native picker is the shell's: this queues a request for the
        // folder, and its answer adds the root (the dialog stays open and is
        // refreshed once the answer lands).
        files::request(ctx, app, FileIntent::AddRoot);
    }
    if close || headline_closed || modal.should_close() {
        ctx.data_mut(|d| d.remove::<State>(state_id()));
        return false;
    }
    ctx.data_mut(|d| d.insert_temp(state_id(), state));
    true
}

/// Draw one permitted root as a Material card, with its **Test** and
/// **Remove** buttons and the last test's answer under the path.
///
/// # Arguments
///
/// * `ui` - the dialog's body.
/// * `palette` - the colours.
/// * `root` - the root path.
/// * `tested` - the last **Test** answer for this root, when it was tested.
///
/// # Returns
///
/// `(test_clicked, remove_clicked)` for this card.
fn root_card(
    ui: &mut egui::Ui,
    palette: &Palette,
    root: &str,
    tested: Option<&RootTest>,
) -> (bool, bool) {
    let mut test = false;
    let mut remove = false;
    card_frame(CardKind::Outlined, palette).show(ui, |ui| {
        ui.set_width(ui.available_width());
        // The buttons come first, so that a long path wraps in the width that
        // they leave.
        ui.with_layout(egui::Layout::right_to_left(egui::Align::Min), |ui| {
            let remove_button = button(ui, palette, ButtonKind::Text, None, REMOVE)
                .on_hover_text(format!("Remove {root} from the user roots"));
            remove = remove_button.clicked();
            test = button(ui, palette, ButtonKind::Text, None, TEST)
                .on_hover_text(format!("Check that nothing blocks {root}"))
                .clicked();
            ui.with_layout(egui::Layout::top_down(egui::Align::Min), |ui| {
                // Its first line is level with the buttons.
                let font = egui::FontId::monospace(text_size::BODY);
                let line = ui.fonts_mut(|fonts| fonts.row_height(&font));
                ui.add_space((remove_button.rect.height() - line) / 2.0);
                ui.add(
                    egui::Label::new(
                        egui::RichText::new(root)
                            .font(font)
                            .color(rgb(palette.m3.on_surface)),
                    )
                    .wrap(),
                );
            });
        });
        if let Some(result) = tested {
            let colour = if result.is_ok() {
                palette.success
            } else {
                palette.error
            };
            ui.add(
                egui::Label::new(
                    egui::RichText::new(result.summary())
                        .size(text_size::SMALL)
                        .color(colour),
                )
                .wrap(),
            );
        }
    });
    (test, remove)
}

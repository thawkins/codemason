//! The dialog of the `DESK` switch: whether models may look at windows, and which.
//!
//! app-core owns what is shown ([`DeskView`]) and does what a button asks for. The
//! button [`TURN_ON`] is the only way to turn `DESK` on. So that no press meant for
//! something else can reach it, the first focus is on [`CLOSE`], and a press counts
//! only once the buttons have been drawn (`answer_guard`).
//!
//! It is driven with egui's own focus keys, as the Sandboxes dialog is; `Esc` reaches
//! the App, which closes it. Closing it stops no sharing.
//!
//! A name counts when its field loses the focus or Enter is pressed. Until then the
//! field keeps it in egui's memory, as a name that is taken gets a number.
//!
//! Dependencies: `egui`, `codemason-app-core` and [`crate::material`]. The pictures
//! are plain egui images: `material::thumbnail` always has a button that removes an
//! attachment.

use codemason_agent::desk::MAX_NAME;
use codemason_app_core::app::{App, DeskPicture, DeskView, DeskWindow};
use egui::{Align, Id, Layout, Vec2};

use super::{Headline, answer_guard, material_hint, material_modal_framed, sandboxes};
use crate::material::button::{ButtonKind, button};
use crate::material::dialog::{dialog_actions_wrapped, dialog_error};
use crate::material::strip::paragraph;
use crate::material::text_field::outlined_text_field_limited;
use crate::metrics::{space, text_size};
use crate::palette::{Palette, palette_for, rgb};
use crate::window_slot::window_slot;

/// Title of the dialog.
pub const DESK_TITLE: &str = "Let models look at windows";

/// What it means.
pub const DESK_BODY: &str = "Pictures of the windows you add here are sent to the provider of \
                             the model you use. In a chat a model can look, not click or type. A \
                             desktop step of a workflow can click and type, and asks you before \
                             each action.";

/// Turns `DESK` on.
pub const TURN_ON: &str = "Turn on";

/// Opens the dialog of the desktop, where a window is chosen.
pub const ADD_WINDOW: &str = "Add window";

/// Stops sharing one window.
pub const STOP_SHARING: &str = "Stop sharing";

/// Turns `DESK` off and stops sharing every window.
pub const TURN_OFF: &str = "Turn off";

/// Closes the dialog.
pub const CLOSE: &str = "Close";

/// The label of the field with the name of a window.
pub const NAME: &str = "Name";

/// Shown while no window is shared.
pub const NO_WINDOWS: &str = "No window is shared.";

/// Shown while the person is in the dialog of the desktop.
pub const CHOOSING: &str = "Choose a window in the dialog of your desktop.";

/// In place of the picture of a window that shows nothing.
pub const NO_PICTURE: &str = "No picture. Is it minimized?";

/// In place of a picture that is not there yet.
const LOADING: &str = "Loading...";

/// Width of the dialog's content, in points.
const WIDTH: f32 = 520.0;

/// The room of a picture, in points.
const PICTURE: Vec2 = Vec2::new(160.0, 100.0);

/// Names that are being edited, by the id of the window.
type Drafts = std::collections::BTreeMap<u32, String>;

/// What a control asked for; done after the dialog was drawn.
#[derive(Clone)]
enum Act {
    TurnOn,
    Add,
    TurnOff,
    Close,
    Stop(u32),
}

/// The memory slot of the dialog for [`answer_guard`].
fn slot() -> Id {
    Id::unique("codemason_desk")
}

/// The memory slot of the addresses of the pictures that egui has loaded.
fn pictures_slot(ctx: &egui::Context) -> Id {
    window_slot(ctx, slot()).with("pictures")
}

/// The memory slot of the names that are being edited, by window. One slot, so that
/// [`reset`] can drop them without knowing the windows.
fn drafts_slot(ctx: &egui::Context) -> Id {
    window_slot(ctx, slot()).with("drafts")
}

/// The id of the field with the name of the window `id`.
fn name_id(id: u32) -> Id {
    slot().with(("name", id))
}

/// Forget the dialog, which is not drawn now, with unfinished names and the pictures
/// of the windows.
///
/// # Arguments
///
/// * `ctx` - the frame's context.
pub(super) fn reset(ctx: &egui::Context) {
    answer_guard::forget(ctx, slot());
    let drafts = drafts_slot(ctx);
    ctx.data_mut(|d| d.remove::<Drafts>(drafts));
    let pictures = pictures_slot(ctx);
    for uri in ctx
        .data_mut(|d| d.remove_temp::<Vec<String>>(pictures))
        .unwrap_or_default()
    {
        ctx.forget_image(&uri);
    }
}

/// Take the repeats of a held Enter or Space, which would press whatever has the
/// focus by then.
///
/// # Arguments
///
/// * `ctx` - the frame's context, before the router reads input.
pub fn prepare(ctx: &egui::Context) {
    sandboxes::drop_repeats(ctx);
}

/// Draw the dialog while it is open (`App::desk_view`).
///
/// # Arguments
///
/// * `ctx` - the frame's context.
/// * `app` - the App whose switch and windows are shown, and that the controls act on.
///
/// # Returns
///
/// `true` while the dialog is open.
pub fn show(ctx: &egui::Context, app: &mut App) -> bool {
    let Some(view) = app.desk_view() else {
        return false;
    };
    let palette = palette_for(app, ctx);
    // Its buttons change with the switch, so that is another question.
    let guard = answer_guard::draw(ctx, slot(), u64::from(view.is_on));
    let mut act = None;
    let mut names = Vec::new();
    material_modal_framed(
        ctx,
        &palette,
        "codemason_desk_dialog",
        DESK_TITLE,
        WIDTH,
        Headline::Plain,
        &mut act,
        |ui, act| body(ui, &palette, &view, act, &mut names),
        |ui, act| footer(ui, &palette, &view, guard.is_new, act),
    );
    for (id, name) in names {
        app.rename_desk_window(id, &name);
    }
    if let Some(act) = act.filter(|_| guard.takes_clicks) {
        match act {
            Act::TurnOn => app.turn_desk_on(),
            Act::Add => app.add_desk_window(),
            Act::TurnOff => app.turn_desk_off(),
            Act::Close => app.close_desk(),
            Act::Stop(id) => app.stop_desk_window(id),
        }
        ctx.request_repaint();
    }
    true
}

/// What the switch means, and the shared windows. A name that was edited is added to
/// `names`.
fn body(
    ui: &mut egui::Ui,
    palette: &Palette,
    view: &DeskView,
    act: &mut Option<Act>,
    names: &mut Vec<(u32, String)>,
) {
    let colour = rgb(palette.m3.on_surface);
    paragraph(ui, DESK_BODY, text_size::BODY, colour);
    if !view.is_on {
        return;
    }
    ui.add_space(space::MD);
    if view.windows.is_empty() {
        paragraph(ui, NO_WINDOWS, text_size::BODY, colour);
    }
    for window in &view.windows {
        ui.horizontal(|ui| {
            picture(ui, palette, window);
            ui.add_space(space::MD);
            ui.vertical(|ui| {
                // The field's label stands on its border.
                ui.add_space(space::SM);
                if let Some(name) = name_field(ui, palette, window) {
                    names.push((window.id, name));
                }
                let stop = button(ui, palette, ButtonKind::Text, None, STOP_SHARING);
                if stop.clicked() {
                    *act = Some(Act::Stop(window.id));
                }
            });
        });
        ui.add_space(space::MD);
    }
}

/// The picture of a window, or why there is none.
fn picture(ui: &mut egui::Ui, palette: &Palette, window: &DeskWindow) {
    let layout = Layout::centered_and_justified(egui::Direction::TopDown);
    ui.allocate_ui_with_layout(PICTURE, layout, |ui| {
        ui.set_min_size(PICTURE);
        let words = match &window.picture {
            Some(DeskPicture::Png(number, png)) => {
                let uri = format!("bytes://desk/{number}.png");
                let slot = pictures_slot(ui.ctx());
                ui.data_mut(|d| {
                    let loaded = d.get_temp_mut_or_default::<Vec<String>>(slot);
                    if !loaded.contains(&uri) {
                        loaded.push(uri.clone());
                    }
                });
                let png = egui::load::Bytes::Shared(png.clone());
                ui.add(
                    egui::Image::from_bytes(uri, png)
                        .fit_to_exact_size(PICTURE)
                        .alt_text(format!("Picture of {}", window.name)),
                );
                return;
            }
            Some(DeskPicture::Nothing) => NO_PICTURE,
            None => LOADING,
        };
        let colour = rgb(palette.m3.on_surface_variant);
        ui.with_layout(Layout::top_down(Align::Center), |ui| {
            paragraph(ui, words, text_size::BODY, colour);
        });
    });
}

/// The field with the name of a window.
///
/// # Returns
///
/// The new name once it is finished.
fn name_field(ui: &mut egui::Ui, palette: &Palette, window: &DeskWindow) -> Option<String> {
    let id = name_id(window.id);
    let slot = drafts_slot(ui.ctx());
    let mut name = ui
        .data(|d| d.get_temp::<Drafts>(slot))
        .and_then(|mut drafts| drafts.remove(&window.id))
        .unwrap_or_else(|| window.name.clone());
    let field = outlined_text_field_limited(ui, palette, id, NAME, &mut name, None, MAX_NAME);
    if field.lost_focus() {
        ui.data_mut(|d| d.get_temp_mut_or_default::<Drafts>(slot).remove(&window.id));
        return (name != window.name).then_some(name);
    }
    if field.changed() {
        ui.data_mut(|d| {
            d.get_temp_mut_or_default::<Drafts>(slot)
                .insert(window.id, name)
        });
    }
    None
}

/// What went wrong or is awaited, and the buttons.
fn footer(
    ui: &mut egui::Ui,
    palette: &Palette,
    view: &DeskView,
    is_new: bool,
    act: &mut Option<Act>,
) {
    ui.add_space(space::MD);
    if let Some(problem) = &view.problem {
        dialog_error(ui, palette, problem);
        ui.add_space(space::SM);
    }
    if view.is_choosing {
        paragraph(ui, CHOOSING, text_size::BODY, rgb(palette.m3.on_surface));
        ui.add_space(space::SM);
    }
    // The first one is at the right edge.
    let on = [
        (ADD_WINDOW, ButtonKind::Filled, Act::Add),
        (TURN_OFF, ButtonKind::Outlined, Act::TurnOff),
        (CLOSE, ButtonKind::Text, Act::Close),
    ];
    let off = [
        (TURN_ON, ButtonKind::Filled, Act::TurnOn),
        (CLOSE, ButtonKind::Text, Act::Close),
    ];
    let buttons: &[(&str, ButtonKind, Act)] = if view.is_on { &on } else { &off };
    dialog_actions_wrapped(ui, |ui| {
        for (label, kind, asked) in buttons {
            let is_enabled = !(view.is_choosing && matches!(asked, Act::Add));
            let response = ui
                .add_enabled_ui(is_enabled, |ui| button(ui, palette, *kind, None, label))
                .inner;
            if is_new && matches!(asked, Act::Close) {
                response.request_focus();
            }
            if response.clicked() {
                *act = Some(asked.clone());
            }
        }
    });
    ui.add_space(space::SM);
    material_hint(ui, palette, "Tab moves  Enter presses  Esc closes");
}

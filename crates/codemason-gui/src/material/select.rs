//! Material Design 3 exposed dropdown menus: the field that names one value
//! out of a fixed list, and the menu that picks it.
//!
//! [`select`] draws the field as the outlined text field draws its own
//! ([`text_field::HEIGHT`](super::text_field::HEIGHT) points, a 1 point
//! `outline` border, 2 points of `primary` while its menu is open, and the label
//! in a gap in the top border), because the two stand in one column of a form
//! and must read as one control family. What it carries is the chosen option
//! rather than an editor, with a trailing chevron saying that pressing it offers
//! choices. Pressing it (or `Enter`/`Space` while it holds the keyboard) opens a
//! [`menu_frame`] of
//! [`menu_item`]s with the current one drawn selected; a
//! click on an option is the choice and closes the menu.
//!
//! The menu is an egui popup, so the dialog that holds the field keeps its own
//! keys: while a menu is open the first `Esc` closes the menu and the dialog
//! stays up, and `Esc` again is the dialog's.
//!
//! Dependencies: `egui`, and this crate's palette, metrics and Material
//! components.

use egui::{CornerRadius, Id, Rect, Response, Role, Sense, Stroke, StrokeKind, Vec2, WidgetInfo};

use super::menu::{menu_frame, menu_item, menu_item_selected};
use super::text_field::HEIGHT;
use super::{content_colour, icon_galley, paint_focus_ring, paint_state_layer, text_galley};
use crate::icons::Icon;
use crate::metrics::{radius, space, text_size};
use crate::palette::{Palette, rgb};

/// Horizontal padding inside the field, in points.
const PADDING: f32 = 16.0;

/// Size of the value text, in points.
const VALUE_SIZE: f32 = 16.0;

/// Height of a [`select_dense`], in points.
pub const DENSE_HEIGHT: f32 = 28.0;

/// Size of the floating label, in points.
const SMALL_SIZE: f32 = 12.0;

/// Space around the floating label in the border gap, in points.
const LABEL_GAP: f32 = 4.0;

/// Size of the trailing chevron, in points.
const CHEVRON_SIZE: f32 = 20.0;

/// Corner radius of the field, in points (M3 extra small, as the text field).
fn corner() -> CornerRadius {
    CornerRadius::same(radius::XS)
}

/// Narrowest field [`select`] draws, in points.
pub const MIN_WIDTH: f32 = 120.0;

/// Draw a select field filling the available width.
///
/// # Arguments
///
/// * `ui` - the ui to draw in; the field fills its available width.
/// * `palette` - the colours.
/// * `id` - the field's id, which also keys its open menu; two selects shown at
///   once need two ids.
/// * `label` - the field's label, also its accessible name.
/// * `options` - the options, top to bottom in the menu.
/// * `selected` - the index of the chosen option; an option clicked in the menu
///   sets it.
///
/// # Returns
///
/// The field's response, marked changed when a new option was chosen.
pub fn select(
    ui: &mut egui::Ui,
    palette: &Palette,
    id: Id,
    label: &str,
    options: &[&str],
    selected: &mut usize,
) -> Response {
    let width = ui.available_width();
    select_sized(ui, palette, id, label, width, options, selected)
}

/// [`select`] at a caller-chosen width, for a field beside another one rather
/// than alone in its column.
///
/// The arguments and the returned response are those of [`select`], with
/// `width` in points between [`MIN_WIDTH`] and the available width.
pub fn select_sized(
    ui: &mut egui::Ui,
    palette: &Palette,
    id: Id,
    label: &str,
    width: f32,
    options: &[&str],
    selected: &mut usize,
) -> Response {
    let width = width.clamp(MIN_WIDTH, ui.available_width().max(MIN_WIDTH));
    let size = Vec2::new(width, HEIGHT);
    draw(ui, palette, id, label, size, options, selected)
}

/// Draw a select [`DENSE_HEIGHT`] points high and exactly `width` wide, for a
/// row of a list. It draws no label, which is its accessible name only, so the
/// row or a heading over the column has to say what is chosen.
///
/// The arguments and the returned response are otherwise those of
/// [`select_sized`].
pub fn select_dense(
    ui: &mut egui::Ui,
    palette: &Palette,
    id: Id,
    label: &str,
    width: f32,
    options: &[&str],
    selected: &mut usize,
) -> Response {
    let size = Vec2::new(width, DENSE_HEIGHT);
    draw(ui, palette, id, label, size, options, selected)
}

/// Whether the menu of the select `id` is open.
#[must_use]
pub fn is_menu_open(ctx: &egui::Context, id: Id) -> bool {
    egui::Popup::is_id_open(ctx, menu_id(id))
}

/// The id of the menu of the select `id`.
fn menu_id(id: Id) -> Id {
    id.with("menu")
}

/// Draw a select of `size` and its menu.
fn draw(
    ui: &mut egui::Ui,
    palette: &Palette,
    id: Id,
    label: &str,
    size: Vec2,
    options: &[&str],
    selected: &mut usize,
) -> Response {
    let on_surface = content_colour(ui, palette, rgb(palette.m3.on_surface));
    let (rect, mut response) = ui.allocate_exact_size(size, Sense::click());
    response.widget_info(|| WidgetInfo::selected(Role::ComboBox, ui.is_enabled(), false, label));
    paint_state_layer(ui, &response, corner(), on_surface);
    // The menu opens on a press, or on Enter or Space while the field holds the
    // keyboard, as a native select does.
    let open = if response.clicked()
        || (response.has_focus()
            && ui.input(|i| i.key_pressed(egui::Key::Enter) || i.key_pressed(egui::Key::Space)))
    {
        Some(egui::SetOpenCommand::Bool(true))
    } else {
        None
    };
    let shown = egui::Popup::menu(&response)
        .id(menu_id(id))
        .open_memory(open)
        .frame(menu_frame(palette))
        .show(|ui| {
            ui.set_width(size.x);
            let mut clicked = None;
            for (index, option) in options.iter().enumerate() {
                let item = if index == *selected {
                    menu_item_selected(ui, palette, None, option, None)
                } else {
                    menu_item(ui, palette, None, option, None)
                };
                if item.clicked() {
                    clicked = Some(index);
                }
            }
            clicked
        });
    let chosen = options.get(*selected).copied().unwrap_or_default();
    // A screen reader announces the chosen option as the field's value, not as
    // a selection state, and is told whether the menu is open.
    let expanded = shown.is_some();
    ui.ctx().accesskit_node_builder(response.id, |node| {
        node.set_value(chosen);
        node.set_expanded(expanded);
    });
    if let Some(index) = shown.as_ref().and_then(|inner| inner.inner)
        && index != *selected
    {
        *selected = index;
        response.mark_changed();
    }
    paint_field(
        ui,
        palette,
        rect,
        label,
        options.get(*selected).copied().unwrap_or_default(),
        expanded,
        &response,
    );
    response
}

/// Paint the field over `rect`: the outline, the floating label, the value and
/// the trailing chevron.
fn paint_field(
    ui: &mut egui::Ui,
    palette: &Palette,
    rect: Rect,
    label: &str,
    chosen: &str,
    open: bool,
    response: &Response,
) {
    let m3 = &palette.m3;
    let accent = content_colour(
        ui,
        palette,
        if open {
            rgb(m3.primary)
        } else {
            rgb(m3.outline)
        },
    );
    let label_colour = if open {
        accent
    } else {
        content_colour(ui, palette, rgb(m3.on_surface_variant))
    };
    let on_surface = content_colour(ui, palette, rgb(m3.on_surface));
    let border_width = if open { 2.0 } else { 1.0 };
    ui.painter().rect_stroke(
        rect,
        corner(),
        Stroke::new(border_width, accent),
        StrokeKind::Inside,
    );
    let dense = rect.height() < HEIGHT;
    let (padding, value_size) = if dense {
        (space::SM, text_size::BODY)
    } else {
        (PADDING, VALUE_SIZE)
    };
    // A select always carries a value, so its label always floats.
    if !dense {
        paint_label(ui, rect, label, label_colour, border_width);
    }
    let chevron = icon_galley(ui, Icon::ChevronDown, CHEVRON_SIZE, label_colour);
    ui.painter().galley(
        egui::pos2(
            rect.right() - padding - chevron.size().x,
            rect.center().y - chevron.size().y / 2.0,
        ),
        chevron,
        label_colour,
    );
    let value = text_galley(
        ui,
        chosen,
        egui::FontId::proportional(value_size),
        on_surface,
    );
    ui.painter().galley(
        egui::pos2(
            rect.left() + padding,
            rect.center().y - value.size().y / 2.0,
        ),
        value,
        on_surface,
    );
    paint_focus_ring(ui, response, corner(), palette);
}

/// Paint `label` over the top border of `rect`, in a gap in that border.
fn paint_label(ui: &egui::Ui, rect: Rect, label: &str, colour: egui::Color32, border_width: f32) {
    let small = text_galley(ui, label, egui::FontId::proportional(SMALL_SIZE), colour);
    let pos = egui::pos2(rect.left() + PADDING, rect.top() - small.size().y / 2.0);
    let gap = Rect::from_min_size(
        egui::pos2(pos.x - LABEL_GAP, rect.top() - border_width),
        Vec2::new(LABEL_GAP.mul_add(2.0, small.size().x), 2.0 * border_width),
    );
    ui.painter().rect_filled(gap, 0.0, ui.visuals().panel_fill);
    ui.painter().galley(pos, small, colour);
}

//! Material Design 3 radio buttons.
//!
//! [`radio`] draws one: a 20 point circle drawn in `on_surface_variant` while it
//! is off, and in `primary` with a filled inner dot while it is on. The label
//! sits to its right and the whole row - circle and label - is the click
//! target, as M3 specifies.
//!
//! [`radio_group`] draws the set: one [`radio`] per option, stacked, with the
//! group itself carrying the options' shared label, so a reader is told which
//! choice the buttons belong to and exactly one of them can be on.
//!
//! Dependencies: `egui`, and this crate's palette, metrics and Material
//! helpers.

use egui::{CornerRadius, Response, Role, Sense, Stroke, Vec2, WidgetInfo};

use super::{content_colour, paint_focus_ring, paint_state_layer};
use crate::metrics::{radius, space, text_size};
use crate::palette::{Palette, rgb};

/// Size of a radio button's circle, in points.
pub const BUTTON: f32 = 20.0;

/// Width of the circle's stroke, in points.
const STROKE: f32 = 2.0;

/// Padding between the circle and the label, in points.
const GAP: f32 = 12.0;

/// Least height of one radio row, in points. A label that wraps makes it higher.
pub const HEIGHT: f32 = 40.0;

/// Paint a radio circle: a ring, with a dot of half its size while it is on.
///
/// # Arguments
///
/// * `painter` - where to paint.
/// * `centre` - the circle's centre.
/// * `size` - its diameter, in points.
/// * `selected` - whether it is on.
/// * `colour` - the colour of the ring and the dot.
pub(crate) fn paint_circle(
    painter: &egui::Painter,
    centre: egui::Pos2,
    size: f32,
    selected: bool,
    colour: egui::Color32,
) {
    painter.circle_stroke(centre, size / 2.0, Stroke::new(STROKE, colour));
    if selected {
        painter.circle_filled(centre, size / 4.0, colour);
    }
}

/// Draw a radio button with its label to the right.
///
/// # Arguments
///
/// * `ui` - the ui to draw in; the row fills its available width, so a click to
///   the right of the label selects it too.
/// * `palette` - the colours.
/// * `selected` - whether this option is the chosen one.
/// * `label` - the option's label, also its accessible name.
///
/// # Returns
///
/// The row's response: `clicked()` when the row was pressed. Selecting is the
/// caller's job, because the group owns which option is on.
pub fn radio(ui: &mut egui::Ui, palette: &Palette, selected: bool, label: &str) -> Response {
    let m3 = &palette.m3;
    let on_surface = content_colour(ui, palette, rgb(m3.on_surface));
    let primary = content_colour(ui, palette, rgb(m3.primary));
    let outline = content_colour(ui, palette, rgb(m3.on_surface_variant));
    let font = egui::FontId::proportional(text_size::BODY);
    let width = ui.available_width();
    // Half an option can look like another one, so a long label wraps.
    let room = (width - BUTTON - GAP).max(0.0);
    let text = ui
        .painter()
        .layout(label.to_owned(), font, on_surface, room);
    let height = HEIGHT.max(2.0f32.mul_add(space::SM, text.size().y));
    let (rect, response) = ui.allocate_exact_size(Vec2::new(width, height), Sense::click());
    response
        .widget_info(|| WidgetInfo::selected(Role::RadioButton, ui.is_enabled(), selected, label));
    paint_state_layer(ui, &response, CornerRadius::same(radius::SM), on_surface);
    let centre = egui::pos2(rect.left() + BUTTON / 2.0, rect.center().y);
    let colour = if selected { primary } else { outline };
    paint_circle(ui.painter(), centre, BUTTON, selected, colour);
    let text_pos = egui::pos2(
        rect.left() + BUTTON + GAP,
        rect.center().y - text.size().y / 2.0,
    );
    ui.painter().galley(text_pos, text, on_surface);
    paint_focus_ring(ui, &response, CornerRadius::same(radius::SM), palette);
    response
}

/// Draw a single-select group of radio buttons, one per option, stacked.
///
/// A click on an option selects it and reports `changed()`; the buttons
/// themselves are the keyboard's stops, so a caller that answers Enter itself
/// checks them before its own fields.
///
/// # Arguments
///
/// * `ui` - the ui to draw in.
/// * `palette` - the colours.
/// * `label` - the group's label, which is its accessible name.
/// * `options` - the option labels, top to bottom.
/// * `selected` - the index of the chosen option; a click on another option
///   sets it.
///
/// # Returns
///
/// The group's response, marked changed when the selection changed.
pub fn radio_group(
    ui: &mut egui::Ui,
    palette: &Palette,
    label: &str,
    options: &[&str],
    selected: &mut usize,
) -> Response {
    radio_group_each(ui, palette, label, options, selected, |_, _| {})
}

/// [`radio_group`] that hands every button to its caller, such as a pane in which
/// each control that has the focus must claim the keyboard.
///
/// # Arguments
///
/// * `ui` - the ui to draw in.
/// * `palette` - the colours.
/// * `label` - the group's label, which is its accessible name.
/// * `options` - the option labels, top to bottom.
/// * `selected` - the index of the chosen option.
/// * `each` - called with every button once it is drawn.
///
/// # Returns
///
/// The group's response, marked changed when the selection changed.
pub fn radio_group_each(
    ui: &mut egui::Ui,
    palette: &Palette,
    label: &str,
    options: &[&str],
    selected: &mut usize,
    each: impl Fn(&egui::Ui, &Response),
) -> Response {
    let mut changed = false;
    let mut group = ui
        .vertical(|ui| {
            ui.spacing_mut().item_spacing.y = 0.0;
            for (index, option) in options.iter().enumerate() {
                let button = radio(ui, palette, *selected == index, option);
                each(ui, &button);
                if button.clicked() && *selected != index {
                    *selected = index;
                    changed = true;
                }
            }
        })
        .response;
    let enabled = ui.is_enabled();
    group.widget_info(|| WidgetInfo::labeled(Role::RadioGroup, enabled, label));
    if changed {
        group.mark_changed();
    }
    group
}

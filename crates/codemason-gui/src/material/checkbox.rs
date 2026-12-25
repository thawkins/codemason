//! Material Design 3 checkboxes.
//!
//! [`checkbox`] draws one: an 18 point box with a small corner radius, filled
//! with `primary` and drawn with an `on_primary` check while it is on, and an
//! `on_surface_variant` outline while it is off. The label sits to its right
//! and the whole row - box and label - is the click target, as M3 specifies.
//! [`checkbox_row`] draws the same control with a second line under the label,
//! for a list of related items, and [`checkbox_box`] the box alone, for a table
//! whose cells say what it stands for.
//!
//! Dependencies: `egui`, and this crate's palette, icons and metrics.

use egui::{CornerRadius, Response, Role, Sense, Stroke, StrokeKind, Vec2, WidgetInfo};

use super::{content_colour, icon_galley, paint_focus_ring, paint_state_layer};
use crate::icons::Icon;
use crate::metrics::{radius, text_size};
use crate::palette::{Palette, rgb};

/// Size of a checkbox's box, in points.
pub const BOX: f32 = 18.0;

/// Padding between the box and the label, in points.
const GAP: f32 = 12.0;

/// Size of the check inside the box, in points.
const CHECK_SIZE: f32 = 14.0;

/// Height of a checkbox row with one line of text, in points.
pub const HEIGHT: f32 = 40.0;

/// Height of a checkbox row with a second line, in points.
pub const TWO_LINE_HEIGHT: f32 = 56.0;

/// Corner radius of the state layer, in points.
fn layer_corner() -> CornerRadius {
    CornerRadius::same(radius::SM)
}

/// The colour a checkbox row's label takes beyond the theme's own, for a list
/// whose rows do not all mean the same thing.
///
/// A row that is still attached to something live and a row nothing holds are
/// both legitimate list items, so the tone is the label's colour and nothing
/// else: the box, the second line and the click target stay as they are, and the
/// control still reports one tick state.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum Tone {
    /// The theme's `on_surface`: the row is an ordinary item.
    #[default]
    Neutral,
    /// The theme's success colour: the row is on disk and nothing owns it.
    Positive,
    /// The theme's error colour: the row is attached to something live, so
    /// removing it takes that thing with it.
    Negative,
}

/// Draw a checkbox with its label to the right.
///
/// # Arguments
///
/// * `ui` - the ui to draw in; the control fills its available width, so the
///   whole row is clickable.
/// * `palette` - the colours.
/// * `checked` - whether the box is ticked; the caller flips it on a click.
/// * `label` - the text beside the box, also the control's accessible name.
///
/// # Returns
///
/// The control's response; `clicked()` reports a click anywhere on the row.
pub fn checkbox(ui: &mut egui::Ui, palette: &Palette, checked: bool, label: &str) -> Response {
    draw(ui, palette, checked, label, None, Tone::Neutral)
}

/// Draw a checkbox with a second line under its label.
///
/// # Arguments
///
/// * `ui` - the ui to draw in.
/// * `palette` - the colours.
/// * `checked` - whether the box is ticked.
/// * `label` - the text beside the box, also the control's accessible name.
/// * `supporting` - the second line: what the item is, or where it lives.
///
/// # Returns
///
/// The control's response; `clicked()` reports a click anywhere on the row.
pub fn checkbox_row(
    ui: &mut egui::Ui,
    palette: &Palette,
    checked: bool,
    label: &str,
    supporting: &str,
) -> Response {
    draw(ui, palette, checked, label, Some(supporting), Tone::Neutral)
}

/// [`checkbox_row`] whose label carries a [`Tone`].
///
/// # Arguments
///
/// * `ui` - the ui to draw in.
/// * `palette` - the colours.
/// * `checked` - whether the box is ticked.
/// * `label` - the text beside the box, also the control's accessible name.
/// * `supporting` - the second line: what the item is, or where it lives.
/// * `tone` - the label's colour.
///
/// # Returns
///
/// The control's response; `clicked()` reports a click anywhere on the row.
pub fn checkbox_row_toned(
    ui: &mut egui::Ui,
    palette: &Palette,
    checked: bool,
    label: &str,
    supporting: &str,
    tone: Tone,
) -> Response {
    draw(ui, palette, checked, label, Some(supporting), tone)
}

/// Draw a checkbox without a visible label, in a [`HEIGHT`] point square.
///
/// # Arguments
///
/// * `ui` - the ui to draw in; a disabled ui draws a disabled box.
/// * `palette` - the colours.
/// * `checked` - whether the box is ticked; the caller flips it on a click.
/// * `label` - the control's accessible name: what the box ticks.
///
/// # Returns
///
/// The control's response; `clicked()` reports a click anywhere in the square.
pub fn checkbox_box(ui: &mut egui::Ui, palette: &Palette, checked: bool, label: &str) -> Response {
    let (rect, response) = ui.allocate_exact_size(Vec2::splat(HEIGHT), Sense::click());
    describe(ui, &response, checked, label);
    if ui.is_rect_visible(rect) {
        let round = CornerRadius::same((HEIGHT / 2.0) as u8);
        paint_state_layer(ui, &response, round, rgb(palette.m3.on_surface));
        paint_box(ui, palette, rect.center(), checked);
        paint_focus_ring(ui, &response, layer_corner(), palette);
    }
    response
}

/// Tell assistive technology what the control is called and its state.
fn describe(ui: &egui::Ui, response: &Response, checked: bool, label: &str) {
    response.widget_info(|| WidgetInfo::selected(Role::CheckBox, ui.is_enabled(), checked, label));
    // egui passes `selected` on for tabs and options only; a checkbox states
    // its own state, so assistive technology hears it.
    ui.ctx().accesskit_node_builder(response.id, |node| {
        node.set_toggled(if checked {
            egui::accesskit::Toggled::True
        } else {
            egui::accesskit::Toggled::False
        });
    });
}

/// Paint the box around `centre`, with its check while it is on.
fn paint_box(ui: &egui::Ui, palette: &Palette, centre: egui::Pos2, checked: bool) {
    let m3 = &palette.m3;
    let rect = egui::Rect::from_center_size(centre, Vec2::splat(BOX));
    let corner = CornerRadius::same(radius::XS);
    if checked {
        let fill = content_colour(ui, palette, rgb(m3.primary));
        ui.painter().rect_filled(rect, corner, fill);
        let glyph = icon_galley(ui, Icon::Check, CHECK_SIZE, rgb(m3.on_primary));
        let pos = rect.center() - glyph.size() / 2.0;
        ui.painter().galley(pos, glyph, rgb(m3.on_primary));
    } else {
        let outline = content_colour(ui, palette, rgb(m3.on_surface_variant));
        let stroke = Stroke::new(2.0, outline);
        ui.painter()
            .rect_stroke(rect, corner, stroke, StrokeKind::Inside);
    }
}

/// Draw a checkbox, with a second line under the label when one is given.
///
/// The row is measured before it is allocated: a label or path wider than the
/// row wraps, and the box must be `HEIGHT`/`TWO_LINE_HEIGHT` tall *at minimum*
/// so a long one grows the row instead of drawing past the next entry. `HEIGHT`
/// and `TWO_LINE_HEIGHT` are therefore the one-line heights a caller can rely
/// on; a wrapped row reports its real height from [`Response::rect`].
fn draw(
    ui: &mut egui::Ui,
    palette: &Palette,
    checked: bool,
    label: &str,
    supporting: Option<&str>,
    tone: Tone,
) -> Response {
    let m3 = &palette.m3;
    let minimum = if supporting.is_some() {
        TWO_LINE_HEIGHT
    } else {
        HEIGHT
    };
    let width = ui.available_width();
    // The same text width the galley will be given after allocation, so the
    // measurement and the drawing agree.
    let text_left = BOX + GAP;
    let text_width = (width - text_left).max(1.0);
    let content = content_colour(
        ui,
        palette,
        match tone {
            Tone::Neutral => rgb(m3.on_surface),
            Tone::Positive => palette.success,
            Tone::Negative => palette.error,
        },
    );
    let variant = content_colour(ui, palette, rgb(m3.on_surface_variant));
    let head = ui.painter().layout(
        label.to_string(),
        super::label_large(ui.ctx()),
        content,
        text_width,
    );
    let sub = supporting.map(|text| {
        ui.painter().layout(
            text.to_string(),
            egui::FontId::proportional(text_size::SMALL),
            variant,
            text_width,
        )
    });
    let block = head.size().y + sub.as_ref().map_or(0.0, |s| s.size().y);
    // A wrapped block taller than the one-line minimum grows the row; the row
    // never shrinks below the Material height.
    let height = minimum.max(block.max(BOX));
    let (rect, response) = ui.allocate_exact_size(Vec2::new(width, height), Sense::click());
    describe(ui, &response, checked, label);
    if let Some(supporting) = supporting {
        ui.ctx().accesskit_node_builder(response.id, |node| {
            node.set_description(supporting.to_string());
        });
    }
    if !ui.is_rect_visible(rect) {
        return response;
    }
    // The text block is centred in the row and the box sits on the first line,
    // so a grown row keeps its box beside the label rather than floating.
    let block_top = rect.center().y - block / 2.0;
    let head_height = head.size().y;
    let box_centre_y = block_top + head_height / 2.0;
    let box_centre = egui::pos2(rect.left() + BOX / 2.0, box_centre_y);
    // The state layer covers the whole row, which is the click target.
    paint_state_layer(ui, &response, layer_corner(), content);
    paint_box(ui, palette, box_centre, checked);
    // A label wider than the row wraps instead of being cut: a checkbox names
    // the thing it removes, and half a name is worse than two lines. The galleys
    // were laid out before the row was allocated, so the row is already tall
    // enough to hold them.
    let painter = ui.painter();
    let text_left = rect.left() + text_left;
    painter.galley(egui::pos2(text_left, block_top), head, content);
    if let Some(sub) = sub {
        painter.galley(egui::pos2(text_left, block_top + head_height), sub, variant);
    }
    paint_focus_ring(ui, &response, layer_corner(), palette);
    response
}

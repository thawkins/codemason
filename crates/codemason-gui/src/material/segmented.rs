//! Material Design 3 segmented buttons, single-select.
//!
//! [`segmented_buttons`] draws a row of 40-point segments inside one
//! outlined, fully rounded border. The selected segment is filled with
//! `secondary_container` and shows a check icon before its label.
//! [`segmented_buttons_with`] can instead mark it by highlight alone
//! ([`SegmentMark::Highlight`]): filled with `primary`, with no check icon.
//! [`segmented_field`] draws the row as a form field: labelled above as an
//! outlined field's floating label is, with supporting text under it, so it
//! reads as one of a form's fields rather than as loose hint text (R-43).
//!
//! Dependencies: `egui`, and this crate's palette and icons.

use egui::{CornerRadius, Rect, Response, Role, Sense, Stroke, StrokeKind, Vec2, WidgetInfo};

use super::{
    content_colour, icon_galley, label_large, paint_focus_ring, paint_state_layer, text_galley,
};
use crate::icons::Icon;
use crate::palette::{Palette, rgb};

/// Height of the segments, in points.
pub const HEIGHT: f32 = 40.0;

/// Horizontal padding inside a segment, in points.
const PADDING: f32 = 12.0;

/// Narrowest segment, in points.
const MIN_WIDTH: f32 = 48.0;

/// Size of the selected segment's check icon, in points.
const ICON_SIZE: f32 = 18.0;

/// Gap between the check icon and the label, in points.
const ICON_GAP: f32 = 8.0;

/// How the selected segment is marked.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum SegmentMark {
    /// Filled with `secondary_container`, with a check icon before the
    /// label (the Material default).
    #[default]
    Check,
    /// Filled with `primary` and labelled in `on_primary`, with no check
    /// icon, so the selection reads from the highlight alone.
    Highlight,
}

/// The id of a segment of the [`segmented_buttons`] that are drawn directly in
/// `ui`, for a caller that looks after the keyboard.
///
/// # Arguments
///
/// * `ui` - the ui they are drawn in, which holds no other segmented buttons.
/// * `index` - the segment, from the left.
///
/// # Returns
///
/// The egui id of the segment.
#[must_use]
pub fn segment_id(ui: &egui::Ui, index: usize) -> egui::Id {
    ui.scope_id().with(("segment", index))
}

/// [`segment_id`] for a [`segmented_field`] with this `label`, drawn directly in
/// `ui`.
#[must_use]
pub fn field_segment_id(ui: &egui::Ui, label: &str, index: usize) -> egui::Id {
    field_group_id(ui, label).with(("segment", index))
}

/// The id of the radio group of a [`segmented_field`].
fn field_group_id(ui: &egui::Ui, label: &str) -> egui::Id {
    ui.scope_id().with(("segments", label))
}

/// Draw a single-select row of segmented buttons, the selected one marked
/// with a check ([`SegmentMark::Check`]).
///
/// # Arguments
///
/// * `ui` - the ui to draw in.
/// * `palette` - the colours.
/// * `options` - the segment labels, left to right.
/// * `selected` - the index of the selected segment; a click on another
///   segment sets it.
///
/// # Returns
///
/// The union of the segments' responses, marked changed when the selection
/// changed.
pub fn segmented_buttons(
    ui: &mut egui::Ui,
    palette: &Palette,
    options: &[&str],
    selected: &mut usize,
) -> Response {
    segmented_buttons_with(ui, palette, options, selected, SegmentMark::Check)
}

/// [`segmented_buttons`] with the selected segment marked as `mark` says.
///
/// # Arguments
///
/// * `ui` - the ui to draw in.
/// * `palette` - the colours.
/// * `options` - the segment labels, left to right.
/// * `selected` - the index of the selected segment; a click on another
///   segment sets it.
/// * `mark` - how the selected segment is marked.
///
/// # Returns
///
/// The union of the segments' responses, marked changed when the selection
/// changed.
pub fn segmented_buttons_with(
    ui: &mut egui::Ui,
    palette: &Palette,
    options: &[&str],
    selected: &mut usize,
    mark: SegmentMark,
) -> Response {
    let m3 = &palette.m3;
    let check_width = match mark {
        SegmentMark::Check => ICON_SIZE + ICON_GAP,
        SegmentMark::Highlight => 0.0,
    };
    let (fill, on_fill) = match mark {
        SegmentMark::Check => (m3.secondary_container, m3.on_secondary_container),
        SegmentMark::Highlight => (m3.primary, m3.on_primary),
    };
    let font = label_large(ui.ctx());
    let widths: Vec<f32> = options
        .iter()
        .map(|label| {
            let text = text_galley(ui, label, font.clone(), rgb(m3.on_surface));
            PADDING
                .mul_add(2.0, text.size().x + check_width)
                .max(MIN_WIDTH)
        })
        .collect();
    let total = Vec2::new(widths.iter().sum(), HEIGHT);
    let (outer, mut union) = ui.allocate_exact_size(total, Sense::hover());
    let radius = CornerRadius::same((HEIGHT / 2.0) as u8);
    let mut focused = None;
    let mut x = outer.left();
    let last = options.len().saturating_sub(1);
    for (index, (label, width)) in options.iter().zip(&widths).enumerate() {
        let rect = Rect::from_min_size(egui::pos2(x, outer.top()), Vec2::new(*width, HEIGHT));
        x += width;
        let response = ui.interact(rect, segment_id(ui, index), Sense::click());
        if response.clicked() && *selected != index {
            *selected = index;
            union.mark_changed();
        }
        let on = *selected == index;
        response
            .widget_info(|| WidgetInfo::selected(Role::RadioButton, ui.is_enabled(), on, *label));
        let segment_radius = CornerRadius {
            nw: if index == 0 { radius.nw } else { 0 },
            sw: if index == 0 { radius.sw } else { 0 },
            ne: if index == last { radius.ne } else { 0 },
            se: if index == last { radius.se } else { 0 },
        };
        let content = content_colour(
            ui,
            palette,
            if on { rgb(on_fill) } else { rgb(m3.on_surface) },
        );
        if on {
            ui.painter().rect_filled(rect, segment_radius, rgb(fill));
        }
        paint_state_layer(ui, &response, segment_radius, content);
        if index > 0 {
            ui.painter().vline(
                rect.left(),
                rect.y_range(),
                Stroke::new(1.0, rgb(m3.outline)),
            );
        }
        let text = text_galley(ui, label, font.clone(), content);
        let checked = on && mark == SegmentMark::Check;
        let content_width = text.size().x + if checked { check_width } else { 0.0 };
        let mut cx = rect.center().x - content_width / 2.0;
        if checked {
            let glyph = icon_galley(ui, Icon::Check, ICON_SIZE, content);
            let y = rect.center().y - glyph.size().y / 2.0;
            ui.painter().galley(egui::pos2(cx, y), glyph, content);
            cx += check_width;
        }
        let y = rect.center().y - text.size().y / 2.0;
        ui.painter().galley(egui::pos2(cx, y), text, content);
        if response.has_focus() {
            focused = Some((response.clone(), segment_radius));
        }
        union = union.union(response);
    }
    ui.painter().rect_stroke(
        outer,
        radius,
        Stroke::new(1.0, rgb(m3.outline)),
        StrokeKind::Inside,
    );
    // Over the next segment and the outline.
    if let Some((segment, corners)) = focused {
        paint_focus_ring(ui, &segment, corners, palette);
    }
    union
}

/// Size of a segmented field's label, in points: an outlined field's floating
/// label size, so the label reads as the field's, not as a hint.
pub const FIELD_LABEL_SIZE: f32 = 12.0;

/// Indent of a segmented field's supporting text, in points: an outlined
/// field's, so supporting text lines up down a form.
const SUPPORTING_INDENT: f32 = 16.0;

/// Draw a labelled row of segmented buttons, as a form field: the label above
/// in an outlined field's label style, the segments, and optional supporting
/// text under them in an outlined field's supporting style.
///
/// # Arguments
///
/// * `ui` - the ui to draw in.
/// * `palette` - the colours.
/// * `label` - the field's label, also the segments' group name.
/// * `options` - the segment labels, left to right.
/// * `selected` - the index of the selected segment; a click on another
///   segment sets it.
/// * `supporting` - optional supporting text under the segments.
///
/// # Returns
///
/// The segments' response, marked changed when the selection changed.
pub fn segmented_field(
    ui: &mut egui::Ui,
    palette: &Palette,
    label: &str,
    options: &[&str],
    selected: &mut usize,
    supporting: Option<&str>,
) -> Response {
    let m3 = &palette.m3;
    let group = egui::UiBuilder::new().scope_id(field_group_id(ui, label));
    ui.vertical(|ui| {
        let font = super::label_font(ui.ctx(), FIELD_LABEL_SIZE);
        let colour = content_colour(ui, palette, rgb(m3.on_surface_variant));
        ui.label(egui::RichText::new(label).font(font).color(colour));
        // The segments are one radio group named by the label, so assistive
        // technology says which setting "On" and "Off" belong to.
        let enabled = ui.is_enabled();
        let inner = ui.scope_builder(group, |ui| {
            segmented_buttons(ui, palette, options, selected)
        });
        let mut response = inner.response;
        response.widget_info(|| WidgetInfo::labeled(Role::RadioGroup, enabled, label));
        if inner.inner.changed() {
            response.mark_changed();
        }
        if let Some(supporting) = supporting {
            ui.horizontal(|ui| {
                ui.add_space(SUPPORTING_INDENT);
                ui.label(
                    egui::RichText::new(supporting)
                        .size(crate::metrics::text_size::SMALL)
                        .color(colour),
                );
            });
        }
        response
    })
    .inner
}

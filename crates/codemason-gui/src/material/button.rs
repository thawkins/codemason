//! Material Design 3 common buttons: filled, tonal, outlined and text.
//!
//! [`button`] draws one: 40 points high, fully rounded, a label in the
//! "label large" font and an optional leading icon. A disabled ui draws it
//! in the disabled colours and does not report clicks. [`link`] draws a line of
//! text that opens what it names.
//!
//! Dependencies: `egui`, and this crate's palette and icons.

use egui::{CornerRadius, Response, Role, Sense, Stroke, StrokeKind, Vec2, WidgetInfo};

use super::{
    DISABLED_CONTAINER_OPACITY, content_colour, icon_galley, label_large, paint_focus_ring,
    paint_state_layer, text_galley,
};
use crate::icons::Icon;
use crate::palette::{Palette, rgb};

/// Height of a button, in points.
pub const HEIGHT: f32 = 40.0;

/// Horizontal padding beside the label, in points.
const PADDING: f32 = 24.0;

/// Padding before a leading icon, in points.
const ICON_PADDING: f32 = 16.0;

/// Size of a leading icon, in points.
const ICON_SIZE: f32 = 18.0;

/// Gap between the icon and the label, in points.
const ICON_GAP: f32 = 8.0;

/// The emphasis of a button, from highest to lowest.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ButtonKind {
    /// The main action: `primary` fill.
    Filled,
    /// A secondary action that still stands out: `secondary_container` fill.
    Tonal,
    /// A medium-emphasis action: an `outline` border, no fill.
    Outlined,
    /// The lowest emphasis: no fill and no border.
    Text,
}

/// The width [`button`] gives `label` when it has no icon, in points, for a row
/// that lays something out beside its buttons.
#[must_use]
pub(crate) fn width(ui: &egui::Ui, label: &str) -> f32 {
    // Measuring only: no pixel is painted, so no colour is needed.
    let text = text_galley(ui, label, label_large(ui.ctx()), egui::Color32::TRANSPARENT);
    PADDING + text.size().x + PADDING
}

/// Draw a button.
///
/// # Arguments
///
/// * `ui` - the ui to draw in; a disabled ui draws a disabled button.
/// * `palette` - the colours.
/// * `kind` - the button's emphasis.
/// * `icon` - an optional leading icon.
/// * `label` - the button's text, also its accessible name.
///
/// # Returns
///
/// The button's response; `clicked()` is true when it was pressed.
pub fn button(
    ui: &mut egui::Ui,
    palette: &Palette,
    kind: ButtonKind,
    icon: Option<Icon>,
    label: &str,
) -> Response {
    let m3 = &palette.m3;
    let (fill, content) = match kind {
        ButtonKind::Filled => (Some(rgb(m3.primary)), rgb(m3.on_primary)),
        ButtonKind::Tonal => (
            Some(rgb(m3.secondary_container)),
            rgb(m3.on_secondary_container),
        ),
        ButtonKind::Outlined | ButtonKind::Text => (None, rgb(m3.primary)),
    };
    let content = content_colour(ui, palette, content);
    let text = text_galley(ui, label, label_large(ui.ctx()), content);
    let leading = if icon.is_some() {
        ICON_PADDING
    } else {
        PADDING
    };
    let icon_width = if icon.is_some() {
        ICON_SIZE + ICON_GAP
    } else {
        0.0
    };
    let width = leading + icon_width + text.size().x + PADDING;
    let (rect, response) = ui.allocate_exact_size(Vec2::new(width, HEIGHT), Sense::click());
    response.widget_info(|| WidgetInfo::labeled(Role::Button, ui.is_enabled(), label));
    if !ui.is_rect_visible(rect) {
        return response;
    }
    let radius = CornerRadius::same((HEIGHT / 2.0) as u8);
    let painter = ui.painter();
    match fill {
        Some(fill) if ui.is_enabled() => {
            painter.rect_filled(rect, radius, fill);
        }
        Some(_) => {
            painter.rect_filled(
                rect,
                radius,
                rgb(m3.on_surface).gamma_multiply(DISABLED_CONTAINER_OPACITY),
            );
        }
        None => {}
    }
    if kind == ButtonKind::Outlined {
        let outline = if ui.is_enabled() {
            rgb(m3.outline)
        } else {
            rgb(m3.on_surface).gamma_multiply(DISABLED_CONTAINER_OPACITY)
        };
        painter.rect_stroke(rect, radius, Stroke::new(1.0, outline), StrokeKind::Inside);
    }
    paint_state_layer(ui, &response, radius, content);
    let mut x = rect.left() + leading;
    if let Some(icon) = icon {
        let glyph = icon_galley(ui, icon, ICON_SIZE, content);
        let y = rect.center().y - glyph.size().y / 2.0;
        ui.painter().galley(egui::pos2(x, y), glyph, content);
        x += icon_width;
    }
    let y = rect.center().y - text.size().y / 2.0;
    ui.painter().galley(egui::pos2(x, y), text, content);
    paint_focus_ring(ui, &response, radius, palette);
    response
}

/// Height of a [`small_button`], in points: one small text line and padding.
pub const SMALL_HEIGHT: f32 = 24.0;

/// Horizontal padding beside a small button's label, in points.
const SMALL_PADDING: f32 = 12.0;

/// Draw a small, click-only button for a toolbar or a row of actions (UI-13).
///
/// It is outlined, or filled `secondary_container` when it is a toggle in its
/// on state, with its label in the small text size. It senses clicks only and
/// so never takes the keyboard focus: a focusable button would share Enter
/// with the prompt, which sends the draft. A control a panel offers as its own
/// action is drawn with [`focusable_small_button`] instead, which registers
/// itself so that it keeps the `Enter` it takes.
///
/// # Arguments
///
/// * `ui` - the ui to draw in; a disabled ui draws a disabled button.
/// * `palette` - the colours.
/// * `label` - the button's text, also its accessible name.
/// * `selected` - `Some(on)` for a toggle, reported to accessibility as
///   toggled; `None` for a plain button.
///
/// # Returns
///
/// The button's response; `clicked()` is true when it was pressed.
pub fn small_button(
    ui: &mut egui::Ui,
    palette: &Palette,
    label: &str,
    selected: Option<bool>,
) -> Response {
    small_button_in(ui, palette, label, selected, Sense::CLICK)
}

/// Draw a small button that takes the keyboard focus, for a panel's own action.
///
/// It is [`small_button`] with the focus: `Tab` reaches it, the Material focus
/// ring shows where it is, and `Enter` or `Space` on it presses it. Use it for a
/// control a reader must be able to run without a pointer. The panel that draws
/// it also registers its id with [`crate::panels::keyboard_owner`], without
/// which the same `Enter` would send the prompt's draft as well.
///
/// # Arguments
///
/// * `ui` - the ui to draw in; a disabled ui draws a disabled button.
/// * `palette` - the colours.
/// * `label` - the button's text, also its accessible name.
/// * `selected` - `Some(on)` for a toggle, reported to accessibility as
///   toggled; `None` for a plain button.
///
/// # Returns
///
/// The button's response; `clicked()` is true when it was pressed, by the
/// pointer or by `Enter`/`Space` on the focused button.
pub fn focusable_small_button(
    ui: &mut egui::Ui,
    palette: &Palette,
    label: &str,
    selected: Option<bool>,
) -> Response {
    small_button_in(ui, palette, label, selected, Sense::click())
}

/// [`small_button`] with the sense its caller chose: `Sense::CLICK` for a
/// click-only button, `Sense::click()` to add the focus and the focus ring.
///
/// # Arguments
///
/// * `ui` - the ui to draw in; a disabled ui draws a disabled button.
/// * `palette` - the colours.
/// * `label` - the button's text, also its accessible name.
/// * `selected` - `Some(on)` for a toggle, `None` for a plain button.
/// * `sense` - how the button is reached; its focus is what the ring reports.
///
/// # Returns
///
/// The button's response.
fn small_button_in(
    ui: &mut egui::Ui,
    palette: &Palette,
    label: &str,
    selected: Option<bool>,
    sense: Sense,
) -> Response {
    let m3 = &palette.m3;
    let on = selected == Some(true);
    let content = if on {
        rgb(m3.on_secondary_container)
    } else {
        rgb(m3.primary)
    };
    let content = content_colour(ui, palette, content);
    let font = super::label_font(ui.ctx(), crate::metrics::text_size::SMALL);
    let text = text_galley(ui, label, font, content);
    let width = SMALL_PADDING + text.size().x + SMALL_PADDING;
    let (rect, response) = ui.allocate_exact_size(Vec2::new(width, SMALL_HEIGHT), sense);
    response.widget_info(|| match selected {
        Some(on) => WidgetInfo::selected(Role::Button, ui.is_enabled(), on, label),
        None => WidgetInfo::labeled(Role::Button, ui.is_enabled(), label),
    });
    if !ui.is_rect_visible(rect) {
        return response;
    }
    let radius = CornerRadius::same((SMALL_HEIGHT / 2.0) as u8);
    let painter = ui.painter();
    if on {
        let fill = if ui.is_enabled() {
            rgb(m3.secondary_container)
        } else {
            rgb(m3.on_surface).gamma_multiply(DISABLED_CONTAINER_OPACITY)
        };
        painter.rect_filled(rect, radius, fill);
    } else {
        let outline = if ui.is_enabled() {
            rgb(m3.outline)
        } else {
            rgb(m3.on_surface).gamma_multiply(DISABLED_CONTAINER_OPACITY)
        };
        painter.rect_stroke(rect, radius, Stroke::new(1.0, outline), StrokeKind::Inside);
    }
    paint_state_layer(ui, &response, radius, content);
    let y = rect.center().y - text.size().y / 2.0;
    ui.painter()
        .galley(egui::pos2(rect.left() + SMALL_PADDING, y), text, content);
    // A click-only button never holds the focus, so the ring draws only for the
    // focusable variant.
    paint_focus_ring(ui, &response, radius, palette);
    response
}

/// Draw a link: `primary` text on one line that opens what it names.
///
/// It is underlined while the pointer is over it or it has the keyboard. A label
/// longer than the ui's width is cut, with the whole of it on hover and as the
/// accessible name.
///
/// # Arguments
///
/// * `ui` - the ui to draw in; a disabled ui draws a disabled link.
/// * `palette` - the colours.
/// * `label` - the link's text, also its accessible name.
///
/// # Returns
///
/// The link's response; `clicked()` is true when it was pressed.
pub fn link(ui: &mut egui::Ui, palette: &Palette, label: &str) -> Response {
    let colour = content_colour(ui, palette, rgb(palette.m3.primary));
    let font = egui::FontId::proportional(crate::metrics::text_size::BODY);
    let text = super::elided_galley(ui, label, font, colour, ui.available_width());
    let elided = text.elided;
    let (rect, response) = ui.allocate_exact_size(text.size(), Sense::click());
    response.widget_info(|| WidgetInfo::labeled(Role::Link, ui.is_enabled(), label));
    if ui.is_rect_visible(rect) {
        if response.hovered() || response.has_focus() {
            let line = Stroke::new(1.0, colour);
            ui.painter().hline(rect.x_range(), rect.bottom(), line);
        }
        ui.painter().galley(rect.min, text, colour);
        paint_focus_ring(ui, &response, CornerRadius::same(2), palette);
    }
    let response = response.on_hover_cursor(egui::CursorIcon::PointingHand);
    if elided {
        response.on_hover_text(label)
    } else {
        response
    }
}

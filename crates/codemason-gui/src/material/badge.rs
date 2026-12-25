//! Material Design 3 badge: a small pill that labels a state ("Installed",
//! "Signed in").
//!
//! [`badge`] draws one: [`HEIGHT`] points high with 8 point corners, the
//! label in the small label size, filled with the tone's `<tone>_container`
//! role and the text in `on_<tone>_container`. The palette's M3 roles have
//! no success container, so [`BadgeTone::Success`] uses the one of the state
//! colour, and [`BadgeTone::TertiarySolid`] fills with the `tertiary` role itself, for a
//! state whose colour is shared with a stroke elsewhere in the window.
//!
//! [`paint_badge`] draws the same pill into a rectangle of the caller's
//! choosing without adding a widget, for a row whose own accessible name
//! already says what the pill says.
//!
//! Dependencies: `egui`, and this crate's palette, fonts and metrics.

use egui::{Color32, CornerRadius, Response, Role, Sense, Vec2, WidgetInfo};

use super::text_galley;
use crate::fonts::bold_font;
use crate::metrics::text_size;
use crate::palette::{Palette, rgb};

/// Height of a badge, in points.
pub const HEIGHT: f32 = 18.0;

/// Corner radius of a badge, in points.
const RADIUS: u8 = 8;

/// Padding beside the label, in points.
const PADDING: f32 = 8.0;

/// The colour family of a badge.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum BadgeTone {
    /// A positive state such as "Installed".
    Success,
    /// A state that is underway rather than settled, such as a spec run's
    /// `3 of 5`.
    Progress,
    /// The primary accent.
    Primary,
    /// The secondary accent.
    Secondary,
    /// The tertiary accent.
    Tertiary,
    /// The tertiary hue as a solid fill: the `tertiary` role itself, with
    /// `on_tertiary` content.
    ///
    /// Every other tone fills with a *container* role, which is what a state
    /// read on its own wants. This one exists for a state whose colour has to
    /// match a stroke drawn elsewhere in the window: a merged pull or merge
    /// request, whose sidebar icon is stroked in the same `tertiary` role, so
    /// the icon and this badge name one role rather than two shades of it.
    TertiarySolid,
    /// A problem.
    Error,
    /// No emphasis.
    Neutral,
}

/// The fill and text colours of a badge.
///
/// # Arguments
///
/// * `palette` - the colours.
/// * `tone` - the badge's colour family.
///
/// # Returns
///
/// `(fill, text)`: the tone's container role and its `on_` role, or for a state
/// colour its container and `on_surface`.
#[must_use]
pub fn badge_colours(palette: &Palette, tone: BadgeTone) -> (Color32, Color32) {
    let m3 = &palette.m3;
    match tone {
        // The Material roles have no container for these two, and the tertiary one
        // is pink in the light theme, which reads as an error. The state colour's
        // own container carries them, inked with `on_surface`: it is the state
        // colour mixed 20% into the background, which `on_surface` reads against
        // in every theme.
        BadgeTone::Success => (palette.success_container, rgb(m3.on_surface)),
        BadgeTone::Progress => (palette.progress_container, rgb(m3.on_surface)),
        BadgeTone::TertiarySolid => (rgb(m3.tertiary), rgb(m3.on_tertiary)),
        BadgeTone::Tertiary => (rgb(m3.tertiary_container), rgb(m3.on_tertiary_container)),
        BadgeTone::Primary => (rgb(m3.primary_container), rgb(m3.on_primary_container)),
        BadgeTone::Secondary => (rgb(m3.secondary_container), rgb(m3.on_secondary_container)),
        BadgeTone::Error => (rgb(m3.error_container), rgb(m3.on_error_container)),
        BadgeTone::Neutral => (rgb(m3.surface_container_high), rgb(m3.on_surface)),
    }
}

/// The font a badge's label is drawn in: the window's bold UI family, or
/// egui's proportional family when the font stack is not installed (a test
/// harness).
fn badge_font(ui: &egui::Ui) -> egui::FontId {
    let bold = egui::FontFamily::Name(crate::fonts::BOLD_FAMILY.into());
    let installed = ui
        .ctx()
        .fonts_mut(|f| f.definitions().families.contains_key(&bold));
    if installed {
        bold_font(text_size::SMALL, false)
    } else {
        egui::FontId::proportional(text_size::SMALL)
    }
}

/// The size a badge needs to draw `label`: its text plus the padding beside
/// it, and the badge's own height.
///
/// A caller that paints its own row measures its badges first, so the row can
/// reserve their width before it is laid out.
///
/// # Arguments
///
/// * `ui` - the ui the badge would be drawn in, for its font stack.
/// * `label` - the badge's text.
///
/// # Returns
///
/// The badge's outer size, in points.
#[must_use]
pub fn badge_size(ui: &egui::Ui, label: &str) -> Vec2 {
    // Measuring only: no pixel is painted, so the placeholder colour never
    // reaches the screen (and must not be a theme literal).
    let text = text_galley(ui, label, badge_font(ui), Color32::TRANSPARENT);
    Vec2::new(PADDING.mul_add(2.0, text.size().x), HEIGHT)
}

/// Paint a badge for a caller that lays its own row out: the badge's right
/// edge at `right`, vertically centred on `centre_y`.
///
/// The badge is painted, not added as a widget, so a row that reports one
/// accessible name for its whole content (a card that is one link) does not
/// announce the badge a second time. It is otherwise [`badge`]'s drawing:
/// the tone's container fill at [`CornerRadius`] `8` with its `on_` colour.
///
/// # Arguments
///
/// * `ui` - the ui to paint in.
/// * `palette` - the colours.
/// * `tone` - the badge's colour family.
/// * `label` - the badge's text.
/// * `right` - the x of the badge's right edge.
/// * `centre_y` - the y of the badge's vertical centre.
///
/// # Returns
///
/// The rectangle the badge occupies.
pub fn badge_at(
    ui: &egui::Ui,
    palette: &Palette,
    tone: BadgeTone,
    label: &str,
    right: f32,
    centre_y: f32,
) -> egui::Rect {
    let size = badge_size(ui, label);
    let rect = egui::Rect::from_min_size(egui::pos2(right - size.x, centre_y - size.y / 2.0), size);
    paint_badge(ui, palette, tone, label, rect);
    rect
}

/// Paint a badge in `rect` without adding a widget to the accessibility tree.
///
/// A badge marks something on a row that already has an accessible name - a
/// list item whose description states the same fact - and a second node saying
/// it again would be read twice. The rectangle is [`badge_size`]'s, placed by
/// the caller. [`badge_at`] anchors the same drawing by its right edge; both
/// draw here, so a badge looks the same however it was placed.
///
/// # Arguments
///
/// * `ui` - the ui to paint in.
/// * `palette` - the colours.
/// * `tone` - the badge's colour family.
/// * `label` - the badge's text.
/// * `rect` - where the badge goes.
pub fn paint_badge(
    ui: &egui::Ui,
    palette: &Palette,
    tone: BadgeTone,
    label: &str,
    rect: egui::Rect,
) {
    if !ui.is_rect_visible(rect) {
        return;
    }
    let (fill, content) = badge_colours(palette, tone);
    let text = text_galley(ui, label, badge_font(ui), content);
    ui.painter()
        .rect_filled(rect, CornerRadius::same(RADIUS), fill);
    let pos = egui::pos2(rect.left() + PADDING, rect.center().y - text.size().y / 2.0);
    ui.painter().galley(pos, text, content);
}

/// Draw a badge.
///
/// # Arguments
///
/// * `ui` - the ui to draw in.
/// * `palette` - the colours.
/// * `tone` - the badge's colour family.
/// * `label` - the badge's text, also its accessible name.
///
/// # Returns
///
/// The badge's response (it is not interactive).
pub fn badge(ui: &mut egui::Ui, palette: &Palette, tone: BadgeTone, label: &str) -> Response {
    let size = badge_size(ui, label);
    let (rect, response) = ui.allocate_exact_size(size, Sense::hover());
    response.widget_info(|| WidgetInfo::labeled(Role::Label, ui.is_enabled(), label));
    badge_at(ui, palette, tone, label, rect.right(), rect.center().y);
    response
}

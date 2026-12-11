//! Material Design 3 primary tabs.
//!
//! [`primary_tabs`] draws a row of 48-point tabs sharing the available
//! width, a divider under them, and a 3-point `primary` indicator under the
//! active tab's label. Each tab is a craft-ui [`Tab`], which gives it the
//! accessible tab role and selected state and draws its keyboard focus.
//!
//! Dependencies: `egui`, `craft-ui` (tabs), and this crate's palette.

use craft_ui::tabs::Tab;
use egui::{CornerRadius, Rect, Response, Sense, Stroke, Vec2};

use super::badge::BadgeTone;
use super::{content_colour, label_large, paint_state_layer, text_galley};
use crate::palette::{Palette, rgb};

/// Height of the tab row, in points.
pub const HEIGHT: f32 = 48.0;

/// Height of the active indicator, in points.
pub const INDICATOR_HEIGHT: f32 = 3.0;

/// Narrowest active indicator, in points.
const MIN_INDICATOR_WIDTH: f32 = 24.0;

/// Draw a row of primary tabs.
///
/// # Arguments
///
/// * `ui` - the ui to draw in; the tabs share its available width.
/// * `palette` - the colours.
/// * `labels` - the tab labels, left to right.
/// * `selected` - the index of the active tab; a click on another tab sets
///   it.
///
/// # Returns
///
/// The union of the tabs' responses, marked changed when the active tab
/// changed.
pub fn primary_tabs(
    ui: &mut egui::Ui,
    palette: &Palette,
    labels: &[&str],
    selected: &mut usize,
) -> Response {
    primary_tabs_badged(ui, palette, labels, selected, &[])
}

/// A tab's badge: an error dot with a word, or a count (R-37).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct TabBadge {
    /// The badge's tone: `Error` for a problem, else a neutral count.
    pub tone: BadgeTone,
    /// The badge's text (`!`, `2`), added to the tab's accessible name with
    /// [`Self::spoken`].
    pub text: String,
    /// What the badge means, for the accessible name (`has an error`,
    /// `2 changed`).
    pub spoken: String,
}

/// [`primary_tabs`] with a badge after a tab's label where `badges` holds one
/// (M3 tabs carry a badge for a count or an alert).
///
/// # Arguments
///
/// * `ui` - the ui to draw in; the tabs share its available width.
/// * `palette` - the colours.
/// * `labels` - the tab labels, left to right.
/// * `selected` - the index of the active tab; a click on another tab sets it.
/// * `badges` - each tab's badge by index; a missing or `None` entry draws none.
///
/// # Returns
///
/// The union of the tabs' responses, marked changed when the active tab
/// changed.
pub fn primary_tabs_badged(
    ui: &mut egui::Ui,
    palette: &Palette,
    labels: &[&str],
    selected: &mut usize,
    badges: &[Option<TabBadge>],
) -> Response {
    let m3 = &palette.m3;
    let size = Vec2::new(ui.available_width(), HEIGHT);
    let (outer, mut union) = ui.allocate_exact_size(size, Sense::hover());
    let count = labels.len().max(1) as f32;
    let tab_width = outer.width() / count;
    for (index, label) in labels.iter().enumerate() {
        let left = tab_width.mul_add(index as f32, outer.left());
        let rect = Rect::from_min_size(egui::pos2(left, outer.top()), Vec2::new(tab_width, HEIGHT));
        let on = *selected == index;
        let id = ui.scope_id().with(("tab", index));
        let badge = badges.get(index).and_then(Option::as_ref);
        // The badge is spoken with the tab, so a screen reader hears what a
        // sighted reader sees beside the label.
        let name = match badge {
            Some(badge) => format!("{label}, {}", badge.spoken),
            None => (*label).to_string(),
        };
        let response = Tab::new(id, &name, on)
            .focus_stroke(Stroke::new(2.0, rgb(m3.secondary)))
            .show_at(ui, rect, |ui, response| {
                paint_tab(ui, palette, response, label, on, badge);
            });
        if response.clicked() && !on {
            *selected = index;
            union.mark_changed();
        }
        union = union.union(response);
    }
    ui.painter().hline(
        outer.x_range(),
        outer.bottom() - 0.5,
        Stroke::new(1.0, rgb(m3.outline_variant)),
    );
    union
}

/// Paint one tab: the state layer, its label, and the active indicator
/// under the label when it is the active tab.
fn paint_tab(
    ui: &egui::Ui,
    palette: &Palette,
    response: &Response,
    label: &str,
    on: bool,
    badge: Option<&TabBadge>,
) {
    let m3 = &palette.m3;
    let rect = response.rect;
    let content = content_colour(
        ui,
        palette,
        if on {
            rgb(m3.primary)
        } else {
            rgb(m3.on_surface_variant)
        },
    );
    paint_state_layer(ui, response, CornerRadius::ZERO, content);
    let text = text_galley(ui, label, label_large(ui.ctx()), content);
    let text_width = text.size().x;
    let text_size = text.size();
    ui.painter()
        .galley(rect.center() - text_size / 2.0, text, content);
    if let Some(badge) = badge {
        paint_badge(
            ui,
            palette,
            badge,
            rect.center() + Vec2::new(text_size.x / 2.0, 0.0),
        );
    }
    if on {
        let width = text_width.max(MIN_INDICATOR_WIDTH);
        let indicator = Rect::from_min_size(
            egui::pos2(
                rect.center().x - width / 2.0,
                rect.bottom() - INDICATOR_HEIGHT,
            ),
            Vec2::new(width, INDICATOR_HEIGHT),
        );
        let top = INDICATOR_HEIGHT as u8;
        ui.painter().rect_filled(
            indicator,
            CornerRadius {
                nw: top,
                ne: top,
                sw: 0,
                se: 0,
            },
            rgb(m3.primary),
        );
    }
}

/// Gap between a tab's label and its badge, in points.
const BADGE_GAP: f32 = 4.0;

/// Paint `badge` as a small pill whose left edge is `BADGE_GAP` after
/// `label_end` (the label's right-middle point).
fn paint_badge(ui: &egui::Ui, palette: &Palette, badge: &TabBadge, label_end: egui::Pos2) {
    let (fill, ink) = super::badge::badge_colours(palette, badge.tone);
    let text = text_galley(
        ui,
        &badge.text,
        egui::FontId::proportional(crate::metrics::text_size::SMALL),
        ink,
    );
    let size = Vec2::new((text.size().x + 8.0).max(16.0), 16.0);
    let rect = Rect::from_min_size(
        egui::pos2(label_end.x + BADGE_GAP, label_end.y - size.y / 2.0),
        size,
    );
    ui.painter().rect_filled(rect, CornerRadius::same(8), fill);
    ui.painter()
        .galley(rect.center() - text.size() / 2.0, text, ink);
}

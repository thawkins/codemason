//! A step card: one workflow step on the live-view graph, a fixed-size
//! outlined card naming the step, its kind and its state.
//!
//! [`step_card`] draws into a rectangle of the caller's choosing, such as a
//! place on a pan-and-zoom canvas, and takes every size from that rectangle
//! and from points, so it is the same at any zoom. The state is always drawn
//! as an icon and as text; the tone's colours ([`tone_colours`]) only repeat
//! it.
//!
//! Dependencies: `egui`, and this crate's palette, icons and metrics.

use egui::{Color32, Rect, Response, Role, Sense, Stroke, StrokeKind, Vec2, WidgetInfo};

use super::card::{CardKind, corner_radius, paint_card_filled};
use super::{
    elided_galley, icon_galley, label_large, paint_focus_ring, paint_state_layer, supporting_role,
};
use crate::icons::Icon;
use crate::metrics::text_size;
use crate::palette::{Palette, rgb};

/// The size a step card is designed for, in points.
pub const SIZE: Vec2 = egui::vec2(176.0, 72.0);

/// Padding inside the card, in points; less than a [`super::card`]'s, so
/// three lines fit.
const PADDING: f32 = 10.0;

/// Size of the state icon, in points.
const ICON_SIZE: f32 = 20.0;

/// Gap between the icon and the text, in points.
const GAP: f32 = 8.0;

/// Width of a selected card's outline, in points.
const SELECTED_WIDTH: f32 = 2.0;

/// The most characters of a title that are laid out: more than the card can
/// show, so a huge title from a workflow file costs no more than a long one.
const TITLE_CHARS: usize = 256;

/// The colour family of a step card.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum StepTone {
    /// Not started.
    Idle,
    /// Under way.
    Active,
    /// Waiting for the person.
    Attention,
    /// Finished well.
    Good,
    /// Failed.
    Bad,
    /// Will not run, or was abandoned.
    Muted,
}

/// What a step card shows.
#[derive(Debug, Clone, Copy)]
pub struct StepCard<'a> {
    /// The step's name; any text, drawn on one line.
    pub title: &'a str,
    /// The kind of step, such as `check`.
    pub kind: &'a str,
    /// The step's state in words, such as `waiting`.
    pub state: &'a str,
    /// The icon of the state.
    pub icon: Icon,
    /// The colour family of the state.
    pub tone: StepTone,
    /// Whether the card is the selected one.
    pub selected: bool,
}

/// The fill and content colours of a step card.
///
/// # Arguments
///
/// * `palette` - the colours.
/// * `tone` - the card's colour family.
///
/// # Returns
///
/// `(fill, content)`: a Material fill or surface role and the role for
/// the text and icon on it.
#[must_use]
pub fn tone_colours(palette: &Palette, tone: StepTone) -> (Color32, Color32) {
    let m3 = &palette.m3;
    let (fill, content) = match tone {
        StepTone::Idle => (m3.surface_container_high, m3.on_surface),
        StepTone::Active => (m3.secondary_container, m3.on_secondary_container),
        // The solid role: some themes give the primary and tertiary
        // containers one colour, and "waiting for you" must stand out.
        StepTone::Attention => (m3.primary, m3.on_primary),
        StepTone::Good => (m3.tertiary_container, m3.on_tertiary_container),
        StepTone::Bad => (m3.error_container, m3.on_error_container),
        StepTone::Muted => (m3.surface, supporting_role(m3, false)),
    };
    (rgb(fill), rgb(content))
}

/// Draw a step card into `rect`, allocating exactly that rectangle.
///
/// # Arguments
///
/// * `ui` - the ui to draw in.
/// * `palette` - the colours.
/// * `rect` - where the card goes, normally [`SIZE`] large.
/// * `card` - what it shows.
///
/// # Returns
///
/// The card's response, a button named `title, kind, state`; `clicked()`
/// reports a click and, while it has focus, `Enter` or `Space`.
pub fn step_card(
    ui: &mut egui::Ui,
    palette: &Palette,
    rect: Rect,
    card: &StepCard<'_>,
) -> Response {
    let response = ui.allocate_rect(rect, Sense::click());
    let name = format!("{}, {}, {}", card.title, card.kind, card.state);
    response
        .widget_info(|| WidgetInfo::selected(Role::Button, ui.is_enabled(), card.selected, &name));
    // egui passes `selected` on for tabs and options only; a card states it
    // itself, as a list item does.
    ui.ctx().accesskit_node_builder(response.id, |node| {
        node.set_selected(card.selected);
    });
    if !ui.is_rect_visible(rect) {
        return response;
    }

    let (fill, content) = tone_colours(palette, card.tone);
    let radius = corner_radius();
    paint_card_filled(ui, CardKind::Outlined, palette, rect, fill);
    paint_state_layer(ui, &response, radius, content);
    if card.selected {
        ui.painter().rect_stroke(
            rect,
            radius,
            Stroke::new(SELECTED_WIDTH, content),
            StrokeKind::Inside,
        );
    }

    let painter = ui.painter().with_clip_rect(rect);
    let icon = icon_galley(ui, card.icon, ICON_SIZE, content);
    let icon_slot = Rect::from_min_size(
        egui::pos2(rect.left() + PADDING, rect.center().y - ICON_SIZE / 2.0),
        Vec2::splat(ICON_SIZE),
    );
    painter.galley(icon_slot.center() - icon.size() / 2.0, icon, content);

    let left = icon_slot.right() + GAP;
    let width = rect.right() - PADDING - left;
    let title: String = card
        .title
        .chars()
        .take(TITLE_CHARS)
        .map(|c| {
            if c.is_control() || c == '\u{2028}' || c == '\u{2029}' {
                ' '
            } else {
                c
            }
        })
        .collect();
    let small = egui::FontId::proportional(text_size::SMALL);
    let lines = [
        elided_galley(ui, &title, label_large(ui.ctx()), content, width),
        elided_galley(ui, card.kind, small.clone(), content, width),
        elided_galley(ui, card.state, small, content, width),
    ];
    let height: f32 = lines.iter().map(|line| line.size().y).sum();
    let mut top = rect.center().y - height / 2.0;
    for line in lines {
        let below = top + line.size().y;
        painter.galley(egui::pos2(left, top), line, content);
        top = below;
    }

    paint_focus_ring(ui, &response, radius, palette);
    response
}

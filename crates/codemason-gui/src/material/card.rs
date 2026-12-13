//! Material Design 3 cards: elevated, filled and outlined.
//!
//! [`card_frame`] is the frame a card's content is drawn in: medium (12
//! point) corners and 16 points of padding, with the fill, border and
//! shadow of its kind.
//!
//! Dependencies: `egui`, and this crate's palette and metrics.

use egui::{CornerRadius, Frame, Margin, Stroke, StrokeKind};

use super::elevation_shadow;
use crate::metrics::radius;
use crate::palette::{Palette, rgb};

/// Padding inside a card, in points.
pub const PADDING: i8 = 16;

/// The style of a card.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum CardKind {
    /// `surface_container_low` with the elevation-1 shadow.
    Elevated,
    /// `surface_container_highest`, no shadow.
    Filled,
    /// `surface` with an `outline_variant` border.
    Outlined,
}

/// The frame of a card.
///
/// # Arguments
///
/// * `kind` - the card's style.
/// * `palette` - the colours.
///
/// # Returns
///
/// A frame with medium corners, 16 points of padding, and the fill, border
/// and shadow of `kind`.
#[must_use]
pub fn card_frame(kind: CardKind, palette: &Palette) -> Frame {
    let m3 = &palette.m3;
    let frame = Frame::new()
        .corner_radius(CornerRadius::same(radius::MD))
        .inner_margin(Margin::same(PADDING));
    match kind {
        CardKind::Elevated => frame
            .fill(rgb(m3.surface_container_low))
            .shadow(elevation_shadow(1, palette)),
        CardKind::Filled => frame.fill(rgb(m3.surface_container_highest)),
        CardKind::Outlined => frame
            .fill(rgb(m3.surface))
            .stroke(Stroke::new(1.0, rgb(m3.outline_variant))),
    }
}

/// Who wrote a chat bubble's message.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum BubbleRole {
    /// The person: `secondary_container`, set in from the left.
    User,
    /// The model: `surface_container_high`.
    Assistant,
}

/// How far a user bubble is set in from the left, in points.
pub const BUBBLE_INSET: i8 = 48;

/// The frame of a chat bubble: a filled card whose fill says who wrote it,
/// with small padding, so a question and its answer read apart.
///
/// # Arguments
///
/// * `role` - who wrote the message.
/// * `palette` - the colours.
///
/// # Returns
///
/// The bubble's frame; a [`BubbleRole::User`] bubble also carries a left
/// outer margin so it sits to the right of the answers.
#[must_use]
pub fn chat_bubble(role: BubbleRole, palette: &Palette) -> Frame {
    let m3 = &palette.m3;
    let frame = Frame::new()
        .corner_radius(CornerRadius::same(radius::MD))
        .inner_margin(Margin::symmetric(PADDING, PADDING / 2));
    match role {
        BubbleRole::User => frame
            .fill(rgb(m3.secondary_container))
            .outer_margin(Margin {
                left: BUBBLE_INSET,
                ..Margin::ZERO
            }),
        BubbleRole::Assistant => frame.fill(rgb(m3.surface_container_high)),
    }
}

/// Paint `kind`'s card surface into `rect`, for a component that lays its own
/// content out and so cannot nest a [`Frame`].
///
/// The fill, the medium (12 point) corners and the border are [`card_frame`]'s,
/// so a hand-laid card looks like a framed one. A card's elevation shadow is
/// `Frame`'s to draw and is not painted here: a component that wants it uses
/// [`card_frame`].
///
/// # Arguments
///
/// * `ui` - the ui to paint in.
/// * `kind` - the card's style.
/// * `palette` - the colours.
/// * `rect` - the card's rectangle.
pub fn paint_card(ui: &egui::Ui, kind: CardKind, palette: &Palette, rect: egui::Rect) {
    let frame = card_frame(kind, palette);
    paint_over(ui, &frame, rect, frame.fill);
}

/// Paint `kind`'s card surface into `rect` filled with `fill` instead of the
/// kind's own fill, for a card whose state changes its colour - the selected
/// row of a list fills with `secondary_container` - while it keeps the kind's
/// corners and border.
///
/// # Arguments
///
/// * `ui` - the ui to paint in.
/// * `kind` - the card's style.
/// * `palette` - the colours.
/// * `rect` - the card's rectangle.
/// * `fill` - the role the card's surface is filled with.
pub fn paint_card_filled(
    ui: &egui::Ui,
    kind: CardKind,
    palette: &Palette,
    rect: egui::Rect,
    fill: egui::Color32,
) {
    paint_over(ui, &card_frame(kind, palette), rect, fill);
}

/// Fill `rect` and stroke its border as `frame` says, with `fill` as the
/// surface. Both painters above draw here, so a card looks one way however it
/// was placed.
fn paint_over(ui: &egui::Ui, frame: &Frame, rect: egui::Rect, fill: egui::Color32) {
    let painter = ui.painter();
    painter.rect_filled(rect, frame.corner_radius, fill);
    if frame.stroke != Stroke::NONE {
        painter.rect_stroke(rect, frame.corner_radius, frame.stroke, StrokeKind::Inside);
    }
}

/// The padding inside a card, in points: [`card_frame`]'s inset, for a caller
/// that lays its content out itself.
#[must_use]
pub fn padding() -> f32 {
    f32::from(PADDING)
}

/// The corner radius of a card: the Material Design 3 "medium" shape.
#[must_use]
pub fn corner_radius() -> CornerRadius {
    CornerRadius::same(radius::MD)
}

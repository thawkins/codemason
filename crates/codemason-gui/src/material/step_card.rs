//! A step card: one workflow step on the live-view graph, a fixed-size
//! outlined card naming the step, its kind and its state. [`step_row`] is the
//! same step as one row of a list, and [`exit_port`] is one of the ways a step
//! can finish, for a person to drag a link from.
//!
//! [`step_card`] draws into a rectangle of the caller's choosing, such as a
//! place on a pan-and-zoom canvas, and takes every size from that rectangle
//! and from points, so it is the same at any zoom. The state is always drawn
//! as an icon and as text; the tone's colours ([`tone_colours`]) only repeat
//! it.
//!
//! Dependencies: `egui`, `codemason-app-core` for the size that the arrangement of a
//! workflow expects, and this crate's palette, icons and metrics.

use codemason_app_core::workflow_editor::CARD;
use egui::{
    Color32, CornerRadius, Rect, Response, Role, Sense, Stroke, StrokeKind, Vec2, WidgetInfo,
};

use super::card::{CardKind, corner_radius, paint_card_filled};
use super::{
    elided_galley, icon_galley, label_font, label_large, one_line, paint_focus_ring,
    paint_state_layer, supporting_role, text_galley,
};
use crate::icons::Icon;
use crate::metrics::{radius, text_size};
use crate::palette::{Palette, rgb};

/// The size a step card is designed for, in points.
pub const SIZE: Vec2 = egui::vec2(CARD[0] as f32, CARD[1] as f32);

/// Padding inside the card, in points; less than a [`super::card`]'s, so
/// three lines fit.
const PADDING: f32 = 10.0;

/// Size of the state icon, in points.
const ICON_SIZE: f32 = 20.0;

/// Gap between the icon and the text, in points.
const GAP: f32 = 8.0;

/// Width of a selected card's outline, in points.
const SELECTED_WIDTH: f32 = 2.0;

/// Height of a [`step_row`], in points.
pub const ROW_HEIGHT: f32 = 28.0;

/// Size of the icon in a [`step_row`], in points.
const ROW_ICON_SIZE: f32 = 16.0;

/// Height of the state pill in a [`step_row`], in points.
const PILL_HEIGHT: f32 = 18.0;

/// Height of an [`exit_port`], in points.
pub const PORT_HEIGHT: f32 = 20.0;

/// Padding beside the name of an [`exit_port`], in points.
const PORT_PADDING: f32 = 6.0;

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
        // Material has no success role, and in several themes the tertiary
        // container is as red as the error container.
        StepTone::Good => return (palette.success_container, rgb(m3.on_surface)),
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
/// reports a click and, while it has focus, `Enter` or `Space`. Hovering a
/// card whose title is cut shows the title.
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
    let title = one_line(card.title);
    let small = egui::FontId::proportional(text_size::SMALL);
    let lines = [
        elided_galley(ui, &title, label_large(ui.ctx()), content, width),
        elided_galley(ui, card.kind, small.clone(), content, width),
        elided_galley(ui, card.state, small, content, width),
    ];
    let cut = lines[0].elided;
    let height: f32 = lines.iter().map(|line| line.size().y).sum();
    let mut top = rect.center().y - height / 2.0;
    for line in lines {
        let below = top + line.size().y;
        painter.galley(egui::pos2(left, top), line, content);
        top = below;
    }

    paint_focus_ring(ui, &response, radius, palette);
    if cut {
        return response.on_hover_text(title);
    }
    response
}

/// Draw a step as one row of a list box: its icon, its title and, at the right
/// edge, its state in a pill of the tone's colours.
///
/// The row takes no keyboard focus: the list box that holds it has the focus
/// and moves the selection.
///
/// # Arguments
///
/// * `ui` - the ui to draw in; the row fills its available width and is
///   [`ROW_HEIGHT`] tall.
/// * `palette` - the colours.
/// * `card` - what it shows.
///
/// # Returns
///
/// The row's response, a list box option named `title, kind, state`, without a
/// kind that is empty.
pub fn step_row(ui: &mut egui::Ui, palette: &Palette, card: &StepCard<'_>) -> Response {
    let size = Vec2::new(ui.available_width(), ROW_HEIGHT);
    let (rect, response) = ui.allocate_exact_size(size, Sense::CLICK);
    let name = if card.kind.is_empty() {
        format!("{}, {}", card.title, card.state)
    } else {
        format!("{}, {}, {}", card.title, card.kind, card.state)
    };
    response.widget_info(|| {
        WidgetInfo::selected(Role::ListBoxOption, ui.is_enabled(), card.selected, &name)
    });
    ui.ctx().accesskit_node_builder(response.id, |node| {
        node.set_selected(card.selected);
    });
    if !ui.is_rect_visible(rect) {
        return response;
    }
    let m3 = &palette.m3;
    let radius = CornerRadius::same(radius::XS);
    let ink = if card.selected {
        ui.painter()
            .rect_filled(rect, radius, rgb(m3.secondary_container));
        rgb(m3.on_secondary_container)
    } else {
        rgb(m3.on_surface)
    };
    paint_state_layer(ui, &response, radius, ink);

    let painter = ui.painter().with_clip_rect(rect.intersect(ui.clip_rect()));
    let (fill, content) = tone_colours(palette, card.tone);
    let state = text_galley(
        ui,
        card.state,
        label_font(ui.ctx(), text_size::SMALL),
        content,
    );
    let pill = Rect::from_min_size(
        egui::pos2(
            rect.right() - 3.0f32.mul_add(GAP, state.size().x),
            rect.center().y - PILL_HEIGHT / 2.0,
        ),
        Vec2::new(2.0f32.mul_add(GAP, state.size().x), PILL_HEIGHT),
    );
    painter.rect_filled(pill, PILL_HEIGHT / 2.0, fill);
    // Some tones share their fill with the row under them.
    painter.rect_stroke(
        pill,
        PILL_HEIGHT / 2.0,
        Stroke::new(1.0, rgb(m3.outline_variant)),
        StrokeKind::Inside,
    );
    painter.galley(pill.center() - state.size() / 2.0, state, content);

    let icon = icon_galley(ui, card.icon, ROW_ICON_SIZE, ink);
    let icon_centre = egui::pos2(rect.left() + GAP + ROW_ICON_SIZE / 2.0, rect.center().y);
    painter.galley(icon_centre - icon.size() / 2.0, icon, ink);

    let left = rect.left() + 2.0f32.mul_add(GAP, ROW_ICON_SIZE);
    let title = one_line(card.title);
    let font = egui::FontId::proportional(text_size::BODY);
    let line = elided_galley(ui, &title, font, ink, pill.left() - GAP - left);
    let cut = line.elided;
    painter.galley(
        egui::pos2(left, rect.center().y - line.size().y / 2.0),
        line,
        ink,
    );
    if cut {
        return response.on_hover_text(title);
    }
    response
}

/// The size an [`exit_port`] needs to show all of its name.
///
/// # Arguments
///
/// * `ui` - the ui it will be drawn in.
/// * `exit` - the name of the exit.
///
/// # Returns
///
/// The size, in points.
#[must_use]
pub fn exit_port_size(ui: &egui::Ui, exit: &str) -> Vec2 {
    let font = label_font(ui.ctx(), text_size::SMALL);
    // Only measured here, so it needs no colour.
    let name = text_galley(ui, exit, font, Color32::TRANSPARENT);
    Vec2::new(2.0f32.mul_add(PORT_PADDING, name.size().x), PORT_HEIGHT)
}

/// Draw an exit of a step into `rect`, as a pill that a person drags a link
/// from.
///
/// It takes no keyboard focus, as a key press on it does nothing: by keyboard a
/// step is linked elsewhere.
///
/// # Arguments
///
/// * `ui` - the ui to draw in.
/// * `palette` - the colours.
/// * `rect` - where the port goes, normally [`exit_port_size`] large.
/// * `exit` - the name of the exit.
///
/// # Returns
///
/// The port's response, named `exit, exit`, such as `done, exit`. It senses
/// drags, and clicks so that they do not reach what is behind it.
pub fn exit_port(ui: &mut egui::Ui, palette: &Palette, rect: Rect, exit: &str) -> Response {
    let response = ui.allocate_rect(rect, Sense::CLICK | Sense::DRAG);
    let name = format!("{exit}, exit");
    response.widget_info(|| WidgetInfo::labeled(Role::Button, ui.is_enabled(), &name));
    if !ui.is_rect_visible(rect) {
        return response;
    }
    let m3 = &palette.m3;
    let radius = CornerRadius::same((PORT_HEIGHT / 2.0) as u8);
    let ink = rgb(m3.on_secondary_container);
    let painter = ui.painter();
    painter.rect(
        rect,
        radius,
        rgb(m3.secondary_container),
        Stroke::new(1.0, rgb(m3.outline)),
        StrokeKind::Inside,
    );
    paint_state_layer(ui, &response, radius, ink);
    let font = label_font(ui.ctx(), text_size::SMALL);
    let name = elided_galley(ui, exit, font, ink, rect.width());
    painter.galley(rect.center() - name.size() / 2.0, name, ink);
    response.on_hover_cursor(egui::CursorIcon::Crosshair)
}

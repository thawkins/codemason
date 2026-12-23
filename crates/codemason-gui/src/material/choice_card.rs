//! Choice cards: a radio button that says what it stands for.
//!
//! [`choice_card`] draws one: an outlined card with a radio circle, a title
//! and a line or two on what the choice means. [`choice_cards`] lays a set out
//! in one row of equal cards, which is one radio group: Tab stops at the chosen
//! card only, and the arrow keys move the choice, as in a native radio group.
//!
//! Material Design 3 has no such component. This one is made of its parts: the
//! outlined card ([`super::card`]), the radio circle ([`super::radio`]) and,
//! for the chosen card, the selected colours of a list item.
//!
//! Dependencies: `egui`, and this crate's palette, metrics and Material
//! helpers.

use std::sync::Arc;

use egui::{Color32, Galley, Id, Key, Rect, Response, Role, Sense, Stroke, Vec2, WidgetInfo};

use super::card::{CardKind, corner_radius, padding, paint_card_filled};
use super::radio::paint_circle;
use super::{content_colour, label_large, paint_focus_ring, paint_state_layer, supporting_role};
use crate::metrics::{space, text_size};
use crate::palette::{Palette, rgb};

/// Size of a card's radio circle, in points.
const CIRCLE: f32 = 18.0;

/// Width of the chosen card's border, in points.
const SELECTED_STROKE: f32 = 2.0;

/// A card's texts laid out for its width.
struct Layout {
    title: Arc<Galley>,
    body: Arc<Galley>,
    colour: Color32,
    body_colour: Color32,
    /// Whether only the title is drawn.
    compact: bool,
}

impl Layout {
    /// Lay `title` and `body` out in a card `width` points wide.
    fn new(
        ui: &egui::Ui,
        palette: &Palette,
        selected: bool,
        title: &str,
        body: &str,
        compact: bool,
        width: f32,
    ) -> Self {
        let m3 = &palette.m3;
        let strong = if selected {
            m3.on_secondary_container
        } else {
            m3.on_surface
        };
        let colour = content_colour(ui, palette, rgb(strong));
        let body_colour = content_colour(ui, palette, rgb(supporting_role(m3, selected)));
        let inner = (width - padding() - padding()).max(1.0);
        let title_width = (inner - CIRCLE - space::SM).max(1.0);
        let font = label_large(ui.ctx());
        let title = ui
            .painter()
            .layout(title.to_string(), font, colour, title_width);
        let font = egui::FontId::proportional(text_size::BODY);
        let body = ui
            .painter()
            .layout(body.to_string(), font, body_colour, inner);
        Self {
            title,
            body,
            colour,
            body_colour,
            compact,
        }
    }

    /// The room between the card's edge and its texts.
    fn padding(&self) -> f32 {
        if self.compact { space::MD } else { padding() }
    }

    /// The height of the row with the circle and the title.
    fn head(&self) -> f32 {
        self.title.size().y.max(CIRCLE)
    }

    /// The height the card needs.
    fn height(&self) -> f32 {
        let body = if self.compact {
            0.0
        } else {
            space::SM + self.body.size().y
        };
        self.padding() + self.head() + body + self.padding()
    }
}

/// Draw a choice card over the available width.
///
/// # Arguments
///
/// * `ui` - the ui to draw in; the card fills its available width.
/// * `palette` - the colours.
/// * `selected` - whether this is the chosen card.
/// * `title` - the choice, also the card's accessible name.
/// * `body` - what the choice means, also its accessible description.
///
/// # Returns
///
/// The card's response: `clicked()` when it was pressed. Choosing is the
/// caller's job; [`choice_cards`] does it for a set.
pub fn choice_card(
    ui: &mut egui::Ui,
    palette: &Palette,
    selected: bool,
    title: &str,
    body: &str,
) -> Response {
    let width = ui.available_width();
    let layout = Layout::new(ui, palette, selected, title, body, false, width);
    let (_, response) = ui.allocate_exact_size(Vec2::new(width, layout.height()), Sense::click());
    paint(ui, palette, selected, title, body, layout, &response);
    response
}

/// Paint a card over `response`'s rectangle and name it for assistive
/// technology.
fn paint(
    ui: &egui::Ui,
    palette: &Palette,
    selected: bool,
    title: &str,
    body: &str,
    layout: Layout,
    response: &Response,
) {
    response
        .widget_info(|| WidgetInfo::selected(Role::RadioButton, ui.is_enabled(), selected, title));
    ui.ctx()
        .accesskit_node_builder(response.id, |node| node.set_description(body));
    let rect = response.rect;
    if !ui.is_rect_visible(rect) {
        return;
    }
    let m3 = &palette.m3;
    if selected {
        let fill = rgb(m3.secondary_container);
        paint_card_filled(ui, CardKind::Outlined, palette, rect, fill);
        let border = content_colour(ui, palette, rgb(m3.primary));
        ui.painter().rect_stroke(
            rect,
            corner_radius(),
            Stroke::new(SELECTED_STROKE, border),
            egui::StrokeKind::Inside,
        );
    } else {
        // The colour of what the card lies on, as a text field has: the plain
        // card's own is close to black on a dark dialog.
        let fill = ui.visuals().panel_fill;
        paint_card_filled(ui, CardKind::Outlined, palette, rect, fill);
        let border = content_colour(ui, palette, rgb(m3.outline));
        ui.painter().rect_stroke(
            rect,
            corner_radius(),
            Stroke::new(1.0, border),
            egui::StrokeKind::Inside,
        );
    }
    paint_state_layer(ui, response, corner_radius(), layout.colour);
    let origin = rect.min + Vec2::splat(layout.padding());
    let head = layout.head();
    let centre = origin + Vec2::new(CIRCLE / 2.0, head / 2.0);
    // On the chosen card's own fill the circle takes the text's colour, which
    // is checked against it in every theme.
    let circle = if selected {
        layout.colour
    } else {
        content_colour(ui, palette, rgb(m3.on_surface_variant))
    };
    // The ring is drawn half outside its size.
    paint_circle(ui.painter(), centre, CIRCLE - 2.0, selected, circle);
    let title_at = origin + Vec2::new(CIRCLE + space::SM, (head - layout.title.size().y) / 2.0);
    ui.painter().galley(title_at, layout.title, layout.colour);
    if !layout.compact {
        let body_at = origin + Vec2::new(0.0, head + space::SM);
        ui.painter()
            .galley(body_at, layout.body, layout.body_colour);
    }
    paint_focus_ring(ui, response, corner_radius(), palette);
}

/// Draw `options` as one row of equal choice cards, of which one is chosen.
///
/// # Arguments
///
/// * `ui` - the ui to draw in; the row fills its available width.
/// * `palette` - the colours.
/// * `id` - the group's id, unique among the widgets drawn at once.
/// * `label` - what is chosen, the group's accessible name. It is not drawn.
/// * `options` - each card's title and body, left to right.
/// * `compact` - whether to draw the titles only, for a window with little
///   height; the bodies then show while the pointer is on a card.
/// * `selected` - the index of the chosen card; a click on another card, or an
///   arrow key while the group holds the keyboard, sets it.
///
/// # Returns
///
/// The group's response, marked changed when the choice changed.
pub fn choice_cards(
    ui: &mut egui::Ui,
    palette: &Palette,
    id: Id,
    label: &str,
    options: &[(&str, &str)],
    compact: bool,
    selected: &mut usize,
) -> Response {
    let gap = space::MD;
    let count = options.len().max(1) as f32;
    let width = ((ui.available_width() + gap) / count - gap).max(1.0);
    let card_id = |index: usize| id.with(index);
    let before = *selected;
    if ui.is_enabled() && ui.memory(|m| m.has_focus(card_id(before))) {
        // The arrows are the group's; without the lock egui moves the focus
        // off to the next widget in that direction.
        ui.memory_mut(|m| {
            m.set_focus_lock_filter(
                card_id(before),
                egui::EventFilter {
                    horizontal_arrows: true,
                    vertical_arrows: true,
                    ..egui::EventFilter::default()
                },
            );
        });
        let last = options.len().saturating_sub(1);
        let (back, on) = ui.input(|i| {
            (
                i.key_pressed(Key::ArrowLeft) || i.key_pressed(Key::ArrowUp),
                i.key_pressed(Key::ArrowRight) || i.key_pressed(Key::ArrowDown),
            )
        });
        if back {
            *selected = before.checked_sub(1).unwrap_or(last);
        } else if on {
            *selected = if before >= last { 0 } else { before + 1 };
        }
    }
    let layouts: Vec<Layout> = options
        .iter()
        .enumerate()
        .map(|(index, (title, body))| {
            Layout::new(ui, palette, index == *selected, title, body, compact, width)
        })
        .collect();
    let height = layouts.iter().map(Layout::height).fold(0.0, f32::max);
    let size = Vec2::new(ui.available_width(), height);
    let (outer, mut group) = ui.allocate_exact_size(size, Sense::hover());
    let enabled = ui.is_enabled();
    group.widget_info(|| WidgetInfo::labeled(Role::RadioGroup, enabled, label));
    let drawn = *selected;
    for (index, ((title, body), layout)) in options.iter().zip(layouts).enumerate() {
        let left = (width + gap).mul_add(index as f32, outer.left());
        let rect = Rect::from_min_size(egui::pos2(left, outer.top()), Vec2::new(width, height));
        // Only the chosen card is a Tab stop.
        let sense = if index == drawn {
            Sense::click()
        } else {
            Sense::CLICK
        };
        let response = ui.interact(rect, card_id(index), sense);
        if response.clicked() {
            *selected = index;
        }
        paint(ui, palette, index == drawn, title, body, layout, &response);
        if compact {
            response.on_hover_text(*body);
        }
    }
    if *selected != before {
        ui.memory_mut(|m| m.request_focus(card_id(*selected)));
        ui.ctx().request_repaint();
        group.mark_changed();
    }
    group
}

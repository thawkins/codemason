//! A rating: a whole number from 1 up, shown as stars.
//!
//! Material Design 3 has no rating. This one behaves as a slider with few
//! steps: a click or a drag sets the value to the star under the pointer, and
//! with the keyboard the arrows, `Home`, `End` and the number keys set it. The
//! whole row is one `Tab` stop and one slider to a screen reader, which hears
//! "3 of 5" and can step it.
//!
//! The stars are painted, because the bundled icon font has none.
//!
//! Dependencies: `egui`, and this crate's palette and metrics.

use egui::accesskit::Action;
use egui::{Color32, CornerRadius, Id, Key, Pos2, Response, Sense, Stroke, Vec2, WidgetInfo};

use super::{content_colour, paint_focus_ring, paint_state_layer};
use crate::metrics::radius;
use crate::palette::{Palette, rgb};

/// The room of one star, in points.
pub const STAR_WIDTH: f32 = 22.0;

/// The height of the row, in points.
pub const HEIGHT: f32 = 28.0;

/// The distance from a star's centre to its tips, in points.
const TIP: f32 = 8.0;

/// The inner corners' share of [`TIP`].
const WAIST: f32 = 0.45;

/// The number keys, from 1.
const DIGITS: [Key; 9] = [
    Key::Num1,
    Key::Num2,
    Key::Num3,
    Key::Num4,
    Key::Num5,
    Key::Num6,
    Key::Num7,
    Key::Num8,
    Key::Num9,
];

/// Draw a rating of `max` stars, `value` of them filled.
///
/// # Arguments
///
/// * `ui` - the ui to draw in; the row is `max` times [`STAR_WIDTH`] wide.
/// * `palette` - the colours.
/// * `id` - the rating's id, unique among those drawn at once.
/// * `label` - the accessible name.
/// * `max` - the number of stars, the highest value.
/// * `value` - the rating, from 1; what the reader sets is written to it.
///
/// # Returns
///
/// The response, marked changed when `value` changed.
pub fn rating(
    ui: &mut egui::Ui,
    palette: &Palette,
    id: Id,
    label: &str,
    max: u8,
    value: &mut u8,
) -> Response {
    let max = max.max(1);
    let size = Vec2::new(STAR_WIDTH * f32::from(max), HEIGHT);
    let (rect, _) = ui.allocate_exact_size(size, Sense::hover());
    let mut response = ui.interact(rect, id, Sense::click_and_drag());
    let before = *value;
    let mut new = before;
    if let Some(pointer) = response.interact_pointer_pos() {
        let star = ((pointer.x - rect.left()) / STAR_WIDTH).floor();
        // A float to integer cast saturates, so left of the row is 0.
        new = (star as u8).saturating_add(1);
    }
    if response.has_focus() {
        // The arrows are the rating's; without the lock egui moves the focus
        // off to the next widget in that direction.
        ui.memory_mut(|m| {
            m.set_focus_lock_filter(
                id,
                egui::EventFilter {
                    horizontal_arrows: true,
                    vertical_arrows: true,
                    ..egui::EventFilter::default()
                },
            );
        });
        ui.input(|input| {
            let pressed = |key| input.key_pressed(key);
            if pressed(Key::ArrowRight) || pressed(Key::ArrowUp) {
                new = new.saturating_add(1);
            }
            if pressed(Key::ArrowLeft) || pressed(Key::ArrowDown) {
                new = new.saturating_sub(1);
            }
            if pressed(Key::Home) {
                new = 1;
            }
            if pressed(Key::End) {
                new = max;
            }
            for (star, key) in (1..=max).zip(DIGITS) {
                if pressed(key) {
                    new = star;
                }
            }
        });
    }
    ui.input(|input| {
        if input.has_accesskit_action_request(id, Action::Increment) {
            new = new.saturating_add(1);
        }
        if input.has_accesskit_action_request(id, Action::Decrement) {
            new = new.saturating_sub(1);
        }
    });
    if new != before {
        *value = new.clamp(1, max);
    }
    if *value != before {
        response.mark_changed();
    }
    let shown = *value;
    response.widget_info(|| WidgetInfo::slider(ui.is_enabled(), f64::from(shown), label));
    ui.ctx().accesskit_node_builder(id, |node| {
        node.set_value(format!("{shown} of {max}"));
        node.set_min_numeric_value(1.0);
        node.set_max_numeric_value(f64::from(max));
        node.set_numeric_value_step(1.0);
        node.add_action(Action::Increment);
        node.add_action(Action::Decrement);
    });
    if ui.is_rect_visible(rect) {
        let corner = CornerRadius::same(radius::SM);
        let filled = content_colour(ui, palette, rgb(palette.m3.primary));
        let empty = content_colour(ui, palette, rgb(palette.m3.on_surface_variant));
        paint_state_layer(ui, &response, corner, filled);
        for star in 0..max {
            let x = STAR_WIDTH.mul_add(f32::from(star) + 0.5, rect.left());
            let centre = Pos2::new(x, rect.center().y);
            if star < shown {
                paint_star(ui.painter(), centre, filled, true);
            } else {
                paint_star(ui.painter(), centre, empty, false);
            }
        }
        paint_focus_ring(ui, &response, corner, palette);
    }
    response
}

/// Paint one star around `centre`: solid, or its outline only.
fn paint_star(painter: &egui::Painter, centre: Pos2, colour: Color32, solid: bool) {
    let corners: Vec<Pos2> = (0..10_u8)
        .map(|corner| {
            let turn = f32::from(corner) * std::f32::consts::TAU / 10.0;
            let reach = if corner % 2 == 0 { TIP } else { TIP * WAIST };
            centre + reach * Vec2::new(turn.sin(), -turn.cos())
        })
        .collect();
    if solid {
        // A star is not convex, so it is filled as triangles about its centre.
        let mut mesh = egui::Mesh::default();
        mesh.colored_vertex(centre, colour);
        for corner in &corners {
            mesh.colored_vertex(*corner, colour);
        }
        for corner in 0..10_u32 {
            mesh.add_triangle(0, corner + 1, (corner + 1) % 10 + 1);
        }
        painter.add(mesh);
    }
    // The outline also smooths the edge of the triangles.
    painter.add(egui::Shape::closed_line(corners, Stroke::new(1.2, colour)));
}

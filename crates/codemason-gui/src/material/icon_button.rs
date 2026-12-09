//! Material Design 3 icon buttons: standard and filled, each optionally a
//! toggle.
//!
//! [`icon_button`] draws one: a 40-point circle around a 24-point icon. The
//! icon has no visible text, so the accessible name is passed separately and
//! is also shown as the hover text.
//!
//! Dependencies: `egui`, and this crate's palette and icons.

use egui::{CornerRadius, Response, Role, Sense, Vec2, WidgetInfo};

use super::{
    DISABLED_CONTAINER_OPACITY, content_colour, icon_galley, paint_focus_ring, paint_state_layer,
};
use crate::icons::Icon;
use crate::palette::{Palette, rgb};

/// Width and height of an icon button, in points.
pub const SIZE: f32 = 40.0;

/// Size of the icon, in points.
const ICON_SIZE: f32 = 24.0;

/// Width and height of a dense icon button, in points: a toolbar row.
pub const DENSE_SIZE: f32 = 32.0;

/// Size of a dense button's icon, in points.
pub const DENSE_ICON_SIZE: f32 = 20.0;

/// Width and height of an inline icon button, in points: one text row.
pub const INLINE_SIZE: f32 = 18.0;

/// Size of an inline button's icon, in points: just above the body text.
pub const INLINE_ICON_SIZE: f32 = 16.0;

/// The style of an icon button.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum IconButtonKind {
    /// No container; the icon in `on_surface_variant`.
    Standard,
    /// A `primary` container with the icon in `on_primary`.
    Filled,
}

/// Draw an icon button.
///
/// # Arguments
///
/// * `ui` - the ui to draw in; a disabled ui draws a disabled button.
/// * `palette` - the colours.
/// * `kind` - standard or filled.
/// * `icon` - the icon.
/// * `label` - the accessible name and hover text.
/// * `selected` - `None` for a plain button; `Some(on)` for a toggle, drawn
///   in its selected colours when `on`.
///
/// # Returns
///
/// The button's response, with its hover text; `clicked()` is true when it
/// was pressed. A toggle's caller flips its own state on a click.
pub fn icon_button(
    ui: &mut egui::Ui,
    palette: &Palette,
    kind: IconButtonKind,
    icon: Icon,
    label: &str,
    selected: Option<bool>,
) -> Response {
    draw(ui, palette, kind, icon, label, selected, SIZE, ICON_SIZE)
}

/// Draw an icon button at Material's dense size: a toolbar row's control.
///
/// The dense size is for a strip of controls over content, where a
/// [`SIZE`]-point target per control would cost more height than the
/// content it governs. It keeps a comfortable 32-point target and a 20-point
/// glyph.
///
/// # Arguments
///
/// As [`icon_button`]; the button is [`DENSE_SIZE`] square with a
/// [`DENSE_ICON_SIZE`] icon.
///
/// # Returns
///
/// The button's response, as [`icon_button`].
pub fn icon_button_dense(
    ui: &mut egui::Ui,
    palette: &Palette,
    kind: IconButtonKind,
    icon: Icon,
    label: &str,
    selected: Option<bool>,
) -> Response {
    draw(
        ui,
        palette,
        kind,
        icon,
        label,
        selected,
        DENSE_SIZE,
        DENSE_ICON_SIZE,
    )
}

/// Draw an icon button small enough to sit on a one-row line of text.
///
/// The inline size is for a control that shares a row with text the reader
/// is typing or reading: the row keeps its own height rather than growing
/// to a larger target it does not need.
///
/// # Arguments
///
/// As [`icon_button`]; the button is [`INLINE_SIZE`] square with an
/// [`INLINE_ICON_SIZE`] icon.
///
/// # Returns
///
/// The button's response, as [`icon_button`].
pub fn icon_button_inline(
    ui: &mut egui::Ui,
    palette: &Palette,
    kind: IconButtonKind,
    icon: Icon,
    label: &str,
    selected: Option<bool>,
) -> Response {
    draw(
        ui,
        palette,
        kind,
        icon,
        label,
        selected,
        INLINE_SIZE,
        INLINE_ICON_SIZE,
    )
}

/// Draw one icon button at `size` with an `icon_size` icon.
#[allow(clippy::too_many_arguments)]
fn draw(
    ui: &mut egui::Ui,
    palette: &Palette,
    kind: IconButtonKind,
    icon: Icon,
    label: &str,
    selected: Option<bool>,
    size: f32,
    icon_size: f32,
) -> Response {
    let m3 = &palette.m3;
    let on = selected.unwrap_or(true);
    let (fill, content) = match (kind, on) {
        (IconButtonKind::Standard, true) if selected.is_some() => (None, rgb(m3.primary)),
        (IconButtonKind::Standard, _) => (None, rgb(m3.on_surface_variant)),
        (IconButtonKind::Filled, true) => (Some(rgb(m3.primary)), rgb(m3.on_primary)),
        (IconButtonKind::Filled, false) => {
            (Some(rgb(m3.surface_container_highest)), rgb(m3.primary))
        }
    };
    let content = content_colour(ui, palette, content);
    let (rect, response) = ui.allocate_exact_size(Vec2::splat(size), Sense::click());
    response.widget_info(|| match selected {
        Some(on) => WidgetInfo::selected(Role::Button, ui.is_enabled(), on, label),
        None => WidgetInfo::labeled(Role::Button, ui.is_enabled(), label),
    });
    if ui.is_rect_visible(rect) {
        let radius = CornerRadius::same((size / 2.0) as u8);
        match fill {
            Some(fill) if ui.is_enabled() => {
                ui.painter().rect_filled(rect, radius, fill);
            }
            Some(_) => {
                ui.painter().rect_filled(
                    rect,
                    radius,
                    rgb(m3.on_surface).gamma_multiply(DISABLED_CONTAINER_OPACITY),
                );
            }
            None => {}
        }
        paint_state_layer(ui, &response, radius, content);
        let glyph = icon_galley(ui, icon, icon_size, content);
        let pos = rect.center() - glyph.size() / 2.0;
        ui.painter().galley(pos, glyph, content);
        paint_focus_ring(ui, &response, radius, palette);
    }
    response.on_hover_text(label)
}

/// An icon the bundled icon font subset has no glyph for, painted as
/// shapes instead: the row controls of the Sessions pane.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum PaintedIcon {
    /// A trash can: delete.
    Trash,
    /// Two vertical bars: pause.
    Pause,
    /// A right-facing filled triangle: run / play.
    Play,
    /// A circular arrow (refresh style): an agent row's activity indicator.
    Refresh,
    /// A clock face: a session a schedule started.
    Schedule,
}

impl PaintedIcon {
    /// Every painted icon.
    pub const ALL: [Self; 5] = [
        Self::Trash,
        Self::Pause,
        Self::Play,
        Self::Refresh,
        Self::Schedule,
    ];
}

/// The radius of [`PaintedIcon::Schedule`]'s ring, as a fraction of its square.
const SCHEDULE_RADIUS: f32 = 0.34;

/// The number of segments [`PaintedIcon::Schedule`]'s ring is drawn with.
const SCHEDULE_SEGMENTS: u8 = 24;

/// The shapes of `icon` in the square `rect`, in `colour`. Points are
/// fractions of the square, so the icon scales with it.
///
/// # Arguments
///
/// * `rect` - the square to draw in.
/// * `icon` - the icon.
/// * `colour` - its colour.
///
/// # Returns
///
/// The shapes, for a painter (or a test) to take.
#[must_use]
pub fn painted_icon_shapes(
    rect: egui::Rect,
    icon: PaintedIcon,
    colour: egui::Color32,
) -> Vec<egui::Shape> {
    let at = |x: f32, y: f32| rect.lerp_inside(egui::vec2(x, y));
    let stroke = egui::Stroke::new((rect.width() / 12.0).max(1.0), colour);
    match icon {
        PaintedIcon::Trash => {
            let body = vec![at(0.25, 0.3), at(0.75, 0.3), at(0.7, 0.9), at(0.3, 0.9)];
            vec![
                egui::Shape::closed_line(body, stroke),
                egui::Shape::line_segment([at(0.15, 0.22), at(0.85, 0.22)], stroke),
                egui::Shape::line(
                    vec![at(0.4, 0.22), at(0.4, 0.1), at(0.6, 0.1), at(0.6, 0.22)],
                    stroke,
                ),
                egui::Shape::line_segment([at(0.43, 0.42), at(0.43, 0.78)], stroke),
                egui::Shape::line_segment([at(0.57, 0.42), at(0.57, 0.78)], stroke),
            ]
        }
        PaintedIcon::Pause => [0.28, 0.58]
            .into_iter()
            .map(|x| {
                egui::Shape::rect_filled(
                    egui::Rect::from_min_max(at(x, 0.2), at(x + 0.14, 0.8)),
                    1.0,
                    colour,
                )
            })
            .collect(),
        PaintedIcon::Play => vec![egui::Shape::convex_polygon(
            vec![at(0.3, 0.18), at(0.82, 0.5), at(0.3, 0.82)],
            colour,
            egui::Stroke::NONE,
        )],
        PaintedIcon::Refresh => refresh_icon_shapes(rect, colour, 0.0),
        // A clock face: the ring, then the hour hand up and the minute hand
        // right, as a clock at three o'clock draws them.
        PaintedIcon::Schedule => {
            let ring: Vec<egui::Pos2> = (0..=SCHEDULE_SEGMENTS)
                .map(|i| {
                    let turn = std::f32::consts::TAU * f32::from(i) / f32::from(SCHEDULE_SEGMENTS);
                    let (sin, cos) = turn.sin_cos();
                    at(
                        SCHEDULE_RADIUS.mul_add(cos, 0.5),
                        SCHEDULE_RADIUS.mul_add(sin, 0.5),
                    )
                })
                .collect();
            vec![
                egui::Shape::line(ring, stroke),
                egui::Shape::line_segment([at(0.5, 0.5), at(0.5, 0.26)], stroke),
                egui::Shape::line_segment([at(0.5, 0.5), at(0.74, 0.5)], stroke),
            ]
        }
    }
}

/// The shapes of [`PaintedIcon::Refresh`], the circular arrow, turned by
/// `angle` radians (clockwise) about the square's centre: how the activity
/// indicator spins. It is a three-quarter ring with an arrowhead at its open
/// end; every point lies on a circle inside the square, so the icon stays in
/// it at any angle.
///
/// # Arguments
///
/// * `rect` - the square to draw in.
/// * `colour` - its colour.
/// * `angle` - the turn, in radians.
///
/// # Returns
///
/// The shapes, for a painter (or a test) to take.
#[must_use]
pub fn refresh_icon_shapes(
    rect: egui::Rect,
    colour: egui::Color32,
    angle: f32,
) -> Vec<egui::Shape> {
    let centre = rect.center();
    let radius = rect.width().min(rect.height()) * 0.3;
    let stroke = egui::Stroke::new((rect.width() / 12.0).max(1.0), colour);
    let point = |a: f32, r: f32| centre + r * egui::vec2(a.cos(), a.sin());
    const SEGMENTS: usize = 18;
    let sweep = 1.5 * std::f32::consts::PI;
    let ring: Vec<egui::Pos2> = (0..=SEGMENTS)
        .map(|i| point(angle + sweep * i as f32 / SEGMENTS as f32, radius))
        .collect();
    // The arrowhead sits at the ring's end, pointing on round the circle.
    let end = angle + sweep;
    let head = radius * 0.55;
    let arrow = vec![
        point(end, radius - head),
        point(end, radius + head),
        point(end + 0.6, radius),
    ];
    vec![
        egui::Shape::line(ring, stroke),
        egui::Shape::convex_polygon(arrow, colour, egui::Stroke::NONE),
    ]
}

/// What an agent row's activity indicator shows.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Activity {
    /// The agent's loop is working: the arrow turns, in cyan.
    Active,
    /// Not working now: the arrow is still, in `on_surface_variant`.
    Idle,
    /// A row that cannot work again (a finished sub-agent, a teammate that
    /// has not started): still and greyed.
    Inert,
}

impl Activity {
    /// The indicator's accessible name: `Active` or `Idle`.
    #[must_use]
    pub const fn label(self) -> &'static str {
        match self {
            Self::Active => "Active",
            Self::Idle | Self::Inert => "Idle",
        }
    }
}

/// Draw an activity indicator over `rect`: the circular arrow
/// ([`PaintedIcon::Refresh`]) turned by `angle` while `activity` is
/// [`Activity::Active`], still otherwise. A working agent's arrow is cyan
/// (`palette.info`, the theme's cyan); an idle one is `on_surface_variant`.
/// It is labelled for assistive technology ([`Activity::label`]) and takes no
/// clicks. It asks for no repaint itself: the caller schedules the next frame
/// while any indicator it drew is active.
///
/// # Arguments
///
/// * `ui` - the ui to draw in.
/// * `id` - a unique id for the indicator.
/// * `rect` - where it goes (a slot another widget reserved).
/// * `palette` - the colours.
/// * `activity` - what it shows.
/// * `angle` - the turn, in radians, used while active.
///
/// # Returns
///
/// Its response (hover only).
pub fn activity_indicator(
    ui: &egui::Ui,
    id: egui::Id,
    rect: egui::Rect,
    palette: &Palette,
    activity: Activity,
    angle: f32,
) -> Response {
    let response = ui.interact(rect, id, Sense::hover());
    response.widget_info(|| WidgetInfo::labeled(Role::Image, true, activity.label()));
    if ui.is_rect_visible(rect) {
        let (colour, turn) = match activity {
            Activity::Active => (palette.info, angle),
            Activity::Idle => (rgb(palette.m3.on_surface_variant), 0.0),
            Activity::Inert => (
                rgb(palette.m3.on_surface).gamma_multiply(super::DISABLED_CONTENT_OPACITY),
                0.0,
            ),
        };
        let square = egui::Rect::from_center_size(
            rect.center(),
            Vec2::splat(rect.width().min(rect.height()) * 0.8),
        );
        ui.painter()
            .extend(refresh_icon_shapes(square, colour, turn));
    }
    response
}

/// Draw a small standard icon button over `rect` holding a painted icon
/// (see [`PaintedIcon`]): no container, the icon in `on_surface_variant`,
/// the Material state layer while hovered or pressed, and the disabled
/// content colour when `enabled` is false (a disabled button acts on no
/// click, but still keeps clicks on its slot from the widget under it).
///
/// Unlike [`icon_button`] it does not allocate its own space: it is laid
/// over a slot another widget reserved (a list row's trailing controls), and
/// registered after that widget, so it takes the clicks on its slot.
///
/// # Arguments
///
/// * `ui` - the ui to draw in.
/// * `id` - a unique id for the button.
/// * `rect` - where it goes.
/// * `palette` - the colours.
/// * `icon` - the painted icon.
/// * `label` - the accessible name and hover text.
/// * `enabled` - whether it can be clicked.
///
/// # Returns
///
/// The button's response; `clicked()` is only ever true when `enabled`.
pub fn painted_icon_button(
    ui: &egui::Ui,
    id: egui::Id,
    rect: egui::Rect,
    palette: &Palette,
    icon: PaintedIcon,
    label: &str,
    enabled: bool,
) -> Response {
    let sense = if enabled {
        Sense::click()
    } else {
        // A disabled button still takes the clicks on its slot, so they do
        // not reach the widget under it (the row it sits on); they do
        // nothing here.
        let _ = ui.interact(rect, id.with("disabled_click"), Sense::click()); // INTENTIONAL: swallows the click
        Sense::hover()
    };
    let response = ui.interact(rect, id, sense);
    response.widget_info(|| WidgetInfo::labeled(Role::Button, enabled, label));
    let content = if enabled {
        rgb(palette.m3.on_surface_variant)
    } else {
        rgb(palette.m3.on_surface).gamma_multiply(super::DISABLED_CONTENT_OPACITY)
    };
    if ui.is_rect_visible(rect) {
        let radius = CornerRadius::same((rect.height() / 2.0) as u8);
        if enabled {
            paint_state_layer(ui, &response, radius, content);
        }
        let square = egui::Rect::from_center_size(
            rect.center(),
            Vec2::splat(rect.width().min(rect.height()) * 0.8),
        );
        ui.painter()
            .extend(painted_icon_shapes(square, icon, content));
    }
    response.on_hover_text(label)
}

//! Material Design 3 feedback components: slider, linear and circular
//! progress indicators, plain and card tooltips and snackbar.
//!
//! - [`slider`] edits a value in a range by dragging, clicking the track, or
//!   the arrow keys while focused.
//! - [`linear_progress`] shows how far along a task is, or that it is
//!   running when the progress is unknown.
//! - [`circular_progress`] is the indeterminate spinner: an arc that turns
//!   once per 1333 ms, for a task whose length is unknown in a place too
//!   narrow for a track.
//! - [`stacked_progress`] shows how a whole is shared out, one coloured
//!   segment per part, on the progress indicator's track; [`swatch`] is the
//!   matching legend square.
//! - [`plain_tooltip`] shows a short `inverse_surface` label under a
//!   hovered widget; [`card_tooltip`] is the M3 **rich** tooltip - a heading,
//!   a coloured state line and labelled facts on an elevated
//!   `surface_container` card - for a widget with more to say than one line;
//!   [`card_surface`] draws that same card for a caller that has rows of its
//!   own to put under the facts.
//! - [`snackbar`] shows a message with an optional action at the bottom
//!   centre of the window, and [`snackbar_at_top`] at the top;
//!   [`snackbar_with_actions`] is the one for a long message with several.
//! - [`error_banner`] states an error in full, wrapped, on an
//!   `error_container` surface, with room for the actions that answer it.
//! - [`notice`] says in which mode a pane is, on an `inverse_surface`.
//!
//! Dependencies: `egui`, `codemason-app-core` (the tip a card tooltip draws)
//! and this crate's palette and metrics.

use std::ops::RangeInclusive;
use std::sync::Arc;
use std::time::Duration;

use egui::{
    Align2, Area, Color32, CornerRadius, FontId, Frame, Galley, Id, Key, Margin, Order, Pos2, Rect,
    Response, Role, Sense, Stroke, Vec2, WidgetInfo, text::LayoutJob,
};

use super::button::ButtonKind;
use super::strip::{Weight, line};
use super::{
    HOVER_OPACITY, content_colour, elevation_shadow, label_font, label_large, paint_focus_ring,
};
use crate::icons::{Icon, icon_label};
use crate::metrics::{radius, text_size};
use crate::palette::{Palette, rgb};
use codemason_app_core::agent_rows::{RowTip, TipTone};

/// Height of the slider's touch area, in points.
pub const SLIDER_HEIGHT: f32 = 44.0;

/// Height of a slider track and of a progress indicator, in points.
pub const TRACK_HEIGHT: f32 = 4.0;

/// Diameter of the slider's handle, in points.
const HANDLE_SIZE: f32 = 20.0;

/// Diameter of the state layer around a hovered or dragged handle, in
/// points.
const HANDLE_HALO: f32 = 40.0;

/// Number of arrow-key steps across the whole range.
const KEY_STEPS: f32 = 100.0;

/// Seconds an indeterminate progress indicator takes to cross its track.
const INDETERMINATE_PERIOD: f64 = 1.5;

/// Fraction of the track the indeterminate segment covers.
const INDETERMINATE_WIDTH: f32 = 0.3;

/// Diameter of the circular progress indicator, in points.
pub const CIRCULAR_SIZE: f32 = 24.0;

/// Stroke width of the circular progress indicator, in points (M3's 4 dp).
pub const CIRCULAR_STROKE: f32 = 4.0;

/// Seconds the circular progress indicator takes for one turn (M3's
/// 1333 ms).
pub const CIRCULAR_PERIOD: f64 = 1.333;

/// Fraction of the circle the indicator's arc covers.
const CIRCULAR_SWEEP: f32 = 0.75;

/// Segments the indicator's arc is drawn with: enough for a smooth curve
/// at [`CIRCULAR_SIZE`], and cheap.
const CIRCULAR_SEGMENTS: usize = 32;

/// How often the circular progress indicator asks for its next frame: 30
/// frames a second, smooth at [`CIRCULAR_SIZE`] without waking an idle
/// window more than it needs (the status bar's smaller spinner asks for
/// 60 ms).
const CIRCULAR_FRAME: Duration = Duration::from_millis(33);

/// How often an indicator smaller than [`CIRCULAR_SIZE`] (a text-height
/// spinner, such as the status bar's) asks for its next frame: at that size
/// 60 ms still reads as smooth, and it wakes an idle window half as often.
const SMALL_CIRCULAR_FRAME: Duration = Duration::from_millis(60);

/// Thinnest stroke a small circular indicator is drawn with, in points.
const MIN_CIRCULAR_STROKE: f32 = 2.0;

/// Height of a stacked progress indicator, in points: taller than
/// [`TRACK_HEIGHT`] so narrow segments stay visible.
pub const STACKED_TRACK_HEIGHT: f32 = 6.0;

/// Gap between two segments of a stacked progress indicator, in points.
const STACKED_GAP: f32 = 1.0;

/// Side of a legend swatch, in points.
pub const SWATCH_SIZE: f32 = 10.0;

/// Corner radius of a legend swatch, in points.
pub(crate) const SWATCH_RADIUS: u8 = 2;

/// Distance of the snackbar from the edge that it is at, in points.
pub(crate) const SNACKBAR_MARGIN: f32 = 16.0;

/// The room around what is on a snackbar.
const SNACKBAR_PADDING: Margin = Margin::symmetric(16, 14);

/// Width of a snackbar whose message is wrapped, in points, where the window has it.
const SNACKBAR_MAX_WIDTH: f32 = 560.0;

/// How many lines of a wrapped message are drawn.
const SNACKBAR_MAX_ROWS: usize = 4;

/// Draw a slider.
///
/// # Arguments
///
/// * `ui` - the ui to draw in; the slider fills its available width.
/// * `palette` - the colours.
/// * `value` - the value; clamped into `range`.
/// * `range` - the values the slider covers, start below end.
/// * `label` - the accessible name.
///
/// # Returns
///
/// The slider's response, marked changed when `value` changed.
pub fn slider(
    ui: &mut egui::Ui,
    palette: &Palette,
    value: &mut f32,
    range: RangeInclusive<f32>,
    label: &str,
) -> Response {
    let size = Vec2::new(ui.available_width(), SLIDER_HEIGHT);
    slider_sized(ui, palette, value, range, label, size)
}

/// Draw a slider of a given size, e.g. a compact one in a status bar.
///
/// # Arguments
///
/// * `size` - the slider's touch area; the track runs across its middle.
/// * the others as for [`slider`].
///
/// # Returns
///
/// The slider's response, marked changed when `value` changed.
pub fn slider_sized(
    ui: &mut egui::Ui,
    palette: &Palette,
    value: &mut f32,
    range: RangeInclusive<f32>,
    label: &str,
    size: Vec2,
) -> Response {
    let m3 = &palette.m3;
    let (start, end) = (*range.start(), *range.end());
    let span = (end - start).max(f32::EPSILON);
    let (rect, mut response) = ui.allocate_exact_size(size, Sense::click_and_drag());
    let track = rect.shrink2(Vec2::new(HANDLE_SIZE / 2.0, 0.0));
    let before = *value;
    if let Some(pointer) = response.interact_pointer_pos() {
        let fraction = ((pointer.x - track.left()) / track.width().max(1.0)).clamp(0.0, 1.0);
        *value = fraction.mul_add(span, start);
    }
    if response.has_focus() {
        let step = span / KEY_STEPS;
        ui.input(|input| {
            if input.key_pressed(Key::ArrowRight) || input.key_pressed(Key::ArrowUp) {
                *value += step;
            }
            if input.key_pressed(Key::ArrowLeft) || input.key_pressed(Key::ArrowDown) {
                *value -= step;
            }
        });
    }
    *value = value.clamp(start, end);
    if (*value - before).abs() > f32::EPSILON {
        response.mark_changed();
    }
    let shown = f64::from(*value);
    response.widget_info(|| WidgetInfo::slider(ui.is_enabled(), shown, label));
    if !ui.is_rect_visible(rect) {
        return response;
    }
    let active = content_colour(ui, palette, rgb(m3.primary));
    let inactive = content_colour(ui, palette, rgb(m3.secondary_container));
    let fraction = (*value - start) / span;
    let handle_x = fraction.mul_add(track.width(), track.left());
    let y = rect.center().y;
    let half = TRACK_HEIGHT / 2.0;
    let rounded = CornerRadius::same(half as u8);
    let painter = ui.painter();
    painter.rect_filled(
        Rect::from_min_max(
            egui::pos2(track.left(), y - half),
            egui::pos2(track.right(), y + half),
        ),
        rounded,
        inactive,
    );
    painter.rect_filled(
        Rect::from_min_max(
            egui::pos2(track.left(), y - half),
            egui::pos2(handle_x, y + half),
        ),
        rounded,
        active,
    );
    let centre = egui::pos2(handle_x, y);
    if ui.is_enabled() && (response.hovered() || response.dragged()) {
        painter.circle_filled(
            centre,
            HANDLE_HALO / 2.0,
            active.gamma_multiply(HOVER_OPACITY),
        );
    }
    painter.circle_filled(centre, HANDLE_SIZE / 2.0, active);
    paint_focus_ring(ui, &response, CornerRadius::same(radius::SM), palette);
    response
}

/// Draw a linear progress indicator.
///
/// # Arguments
///
/// * `ui` - the ui to draw in; the indicator fills its available width.
/// * `palette` - the colours.
/// * `progress` - how far along the task is, 0.0 to 1.0, or `None` while it
///   is unknown, which animates a moving segment.
///
/// # Returns
///
/// The indicator's response.
pub fn linear_progress(ui: &mut egui::Ui, palette: &Palette, progress: Option<f32>) -> Response {
    let size = Vec2::new(ui.available_width(), TRACK_HEIGHT);
    let (rect, response) = ui.allocate_exact_size(size, Sense::hover());
    response.widget_info(|| WidgetInfo::labeled(Role::ProgressIndicator, true, "Progress"));
    paint_linear_progress(ui, palette, rect, progress);
    response
}

/// Paint a [`linear_progress`] in `rect`, for a widget that is one accessible
/// node with the text beside the bar. It should be [`TRACK_HEIGHT`] tall.
///
/// # Arguments
///
/// * `ui` - the ui to paint in.
/// * `palette` - the colours.
/// * `rect` - where the track goes.
/// * `progress` - as [`linear_progress`] takes it.
pub fn paint_linear_progress(ui: &egui::Ui, palette: &Palette, rect: Rect, progress: Option<f32>) {
    paint_progress_in(ui, palette, rect, progress, rgb(palette.m3.primary));
}

/// [`paint_linear_progress`] with the done part in `active` instead of the
/// `primary` colour, for a bar that also says how the task stands.
pub(super) fn paint_progress_in(
    ui: &egui::Ui,
    palette: &Palette,
    rect: Rect,
    progress: Option<f32>,
    active: Color32,
) {
    let rounded = CornerRadius::same((TRACK_HEIGHT / 2.0) as u8);
    let track = rgb(palette.m3.secondary_container);
    ui.painter().rect_filled(rect, rounded, track);
    let (from, to) = match progress {
        Some(done) => (0.0, done.clamp(0.0, 1.0)),
        None => {
            let time = ui.input(|input| input.time);
            let phase = (time / INDETERMINATE_PERIOD).fract() as f32;
            let lead = phase * (1.0 + INDETERMINATE_WIDTH);
            ui.ctx().request_repaint();
            ((lead - INDETERMINATE_WIDTH).max(0.0), lead.min(1.0))
        }
    };
    if to > from {
        let segment = Rect::from_min_max(
            egui::pos2(from.mul_add(rect.width(), rect.left()), rect.top()),
            egui::pos2(to.mul_add(rect.width(), rect.left()), rect.bottom()),
        );
        ui.painter().rect_filled(segment, rounded, active);
    }
}

/// Draw a circular progress indicator: an indeterminate arc in the
/// `primary` colour, turning once every [`CIRCULAR_PERIOD`] seconds.
///
/// The indicator asks for its next frame after `CIRCULAR_FRAME` rather
/// than at once, so a window showing one still sleeps between frames
/// instead of spinning at full rate.
///
/// # Arguments
///
/// * `ui` - the ui to draw in; the indicator takes a [`CIRCULAR_SIZE`]
///   square.
/// * `palette` - the colours.
/// * `label` - the accessible name, e.g. `Loading models`.
///
/// # Returns
///
/// The indicator's response.
pub fn circular_progress(ui: &mut egui::Ui, palette: &Palette, label: &str) -> Response {
    circular_progress_sized(ui, palette, CIRCULAR_SIZE, label)
}

/// [`circular_progress`] at `size` points across, for an indicator that sits
/// in a line of text. The stroke keeps M3's proportion to the diameter (never
/// thinner than 2 points), and an indicator smaller than [`CIRCULAR_SIZE`]
/// asks for a frame every 60 ms instead of every 33 ms.
///
/// # Arguments
///
/// * `ui` - the ui to draw in; the indicator takes a `size` square.
/// * `palette` - the colours.
/// * `size` - the indicator's diameter, in points.
/// * `label` - the accessible name, e.g. `Working`.
///
/// # Returns
///
/// The indicator's response.
pub fn circular_progress_sized(
    ui: &mut egui::Ui,
    palette: &Palette,
    size: f32,
    label: &str,
) -> Response {
    let (rect, response) = ui.allocate_exact_size(Vec2::splat(size), Sense::hover());
    response.widget_info(|| WidgetInfo::labeled(Role::ProgressIndicator, true, label));
    if !ui.is_rect_visible(rect) {
        return response;
    }
    // Turning clockwise from twelve o'clock: the angle grows with time and
    // wraps once per period, so the arc's start is wherever it was a period
    // ago.
    let start = (ui.input(|input| input.time) / CIRCULAR_PERIOD).fract() as f32;
    paint_arc(ui, palette, rect, start);
    let frame = if size < CIRCULAR_SIZE {
        SMALL_CIRCULAR_FRAME
    } else {
        CIRCULAR_FRAME
    };
    ui.ctx().request_repaint_after(frame);
    response
}

/// [`circular_progress_sized`] for work that goes on for minutes: the arc moves
/// on by a sixth of a turn each second, and asks for one frame a second.
///
/// # Arguments
///
/// * `ui` - the ui to draw in; the indicator takes a `size` square.
/// * `palette` - the colours.
/// * `size` - the indicator's diameter, in points.
/// * `label` - the accessible name, e.g. `Working`.
///
/// # Returns
///
/// The indicator's response.
pub fn circular_progress_slow(
    ui: &mut egui::Ui,
    palette: &Palette,
    size: f32,
    label: &str,
) -> Response {
    let (rect, response) = ui.allocate_exact_size(Vec2::splat(size), Sense::hover());
    response.widget_info(|| WidgetInfo::labeled(Role::ProgressIndicator, true, label));
    if ui.is_rect_visible(rect) {
        let start = (ui.input(|input| input.time).floor() / SLOW_TURN).fract() as f32;
        paint_arc(ui, palette, rect, start);
        ui.ctx().request_repaint_after(SLOW_FRAME);
    }
    response
}

/// Seconds that [`circular_progress_slow`] takes for a turn.
const SLOW_TURN: f64 = 6.0;

/// Time between two frames of [`circular_progress_slow`].
const SLOW_FRAME: Duration = Duration::from_secs(1);

/// Paint the arc of a circular indicator in the square `rect`, from the fraction
/// `start` of a turn after twelve o'clock.
fn paint_arc(ui: &egui::Ui, palette: &Palette, rect: Rect, start: f32) {
    let size = rect.width();
    let stroke = (size / CIRCULAR_SIZE * CIRCULAR_STROKE).max(MIN_CIRCULAR_STROKE);
    let radius = (size - stroke) / 2.0;
    let centre = rect.center();
    let points: Vec<egui::Pos2> = (0..=CIRCULAR_SEGMENTS)
        .map(|step| {
            let turn = step as f32 / CIRCULAR_SEGMENTS as f32;
            let angle = turn
                .mul_add(CIRCULAR_SWEEP, start)
                .mul_add(std::f32::consts::TAU, -std::f32::consts::FRAC_PI_2);
            centre + radius * egui::vec2(angle.cos(), angle.sin())
        })
        .collect();
    ui.painter().add(egui::Shape::line(
        points,
        egui::Stroke::new(stroke, rgb(palette.m3.primary)),
    ));
}

/// Draw a stacked progress indicator: the track with one segment per part,
/// left to right, each as wide as its fraction of the track.
///
/// Fractions are clamped to `0.0..=1.0` and the segments stop at the end of
/// the track, so parts that add up to more than the whole are cut. Segments
/// narrower than a point are skipped; the others are parted by a hairline.
///
/// # Arguments
///
/// * `ui` - the ui to draw in; the indicator fills its available width.
/// * `palette` - the colours (the track is `secondary_container`).
/// * `segments` - `(fraction, colour)` of each part, in drawing order.
/// * `label` - the accessible name, e.g. `31% used`.
///
/// # Returns
///
/// The indicator's response.
pub fn stacked_progress(
    ui: &mut egui::Ui,
    palette: &Palette,
    segments: &[(f32, egui::Color32)],
    label: &str,
) -> Response {
    let size = Vec2::new(ui.available_width(), STACKED_TRACK_HEIGHT);
    let (rect, response) = ui.allocate_exact_size(size, Sense::hover());
    response.widget_info(|| WidgetInfo::labeled(Role::ProgressIndicator, true, label));
    let rounded = CornerRadius::same((STACKED_TRACK_HEIGHT / 2.0) as u8);
    let painter = ui.painter_at(rect);
    painter.rect_filled(rect, rounded, rgb(palette.m3.secondary_container));
    let mut left = rect.left();
    for &(fraction, colour) in segments {
        let width = (fraction.clamp(0.0, 1.0) * rect.width()).min(rect.right() - left);
        if width < 1.0 {
            continue;
        }
        let segment = Rect::from_min_max(
            egui::pos2(left, rect.top()),
            egui::pos2((left + width - STACKED_GAP).max(left + 1.0), rect.bottom()),
        );
        painter.rect_filled(segment, CornerRadius::ZERO, colour);
        left += width;
    }
    response
}

/// Draw a legend swatch: a small rounded square of `colour`, centred on
/// the line.
///
/// # Arguments
///
/// * `ui` - the ui to draw in.
/// * `colour` - the swatch's colour.
///
/// # Returns
///
/// The swatch's response.
pub fn swatch(ui: &mut egui::Ui, colour: egui::Color32) -> Response {
    let (rect, response) = ui.allocate_exact_size(Vec2::splat(SWATCH_SIZE), Sense::hover());
    ui.painter()
        .rect_filled(rect, CornerRadius::same(SWATCH_RADIUS), colour);
    response
}

/// The rectangle of a legend swatch whose top-left corner is `min`.
pub(crate) fn swatch_rect(min: egui::Pos2) -> Rect {
    Rect::from_min_size(min, Vec2::splat(SWATCH_SIZE))
}

/// Draw an error stated in full on an `error_container` surface, with the
/// actions that answer it beneath.
///
/// The text is wrapped, never cut: an error is read to decide what to do, so
/// a one-line excerpt with the rest hidden is the wrong shape for it. The text
/// is `on_error_container`, the role paired with the surface, so it keeps
/// contrast on every theme where `palette.error` text on a card would not.
///
/// # Arguments
///
/// * `ui` - the ui to draw in.
/// * `palette` - the colours.
/// * `text` - the error, in full.
/// * `actions` - draws the banner's buttons on one row under the text. When it draws
///   none, the banner ends with the text.
///
/// # Returns
///
/// The banner's response, whose accessible name is the error.
pub fn error_banner<R>(
    ui: &mut egui::Ui,
    palette: &Palette,
    text: &str,
    actions: impl FnOnce(&mut egui::Ui) -> R,
) -> egui::InnerResponse<R> {
    let inner = Frame::new()
        .fill(rgb(palette.m3.error_container))
        .corner_radius(CornerRadius::same(radius::MD))
        .inner_margin(Margin::same(ERROR_BANNER_PADDING))
        .show(ui, |ui| {
            ui.set_width(ui.available_width());
            ui.add(
                egui::Label::new(
                    egui::RichText::new(text)
                        .size(text_size::SMALL)
                        .color(rgb(palette.m3.on_error_container)),
                )
                .wrap(),
            );
            // `horizontal_wrapped` would take the height of a row for no button too.
            let size = Vec2::new(ui.available_width(), ui.spacing().interact_size.y);
            let row = egui::Rect::from_min_size(ui.cursor().min, size);
            let layout = egui::Layout::left_to_right(egui::Align::Center).with_main_wrap(true);
            let mut row = ui.new_child(egui::UiBuilder::new().max_rect(row).layout(layout));
            let drawn = actions(&mut row);
            if row.min_rect().is_positive() {
                ui.advance_cursor_after_rect(row.min_rect());
            }
            drawn
        });
    inner
        .response
        .widget_info(|| WidgetInfo::labeled(Role::Alert, true, text));
    inner
}

/// Padding inside an [`error_banner`], in points.
const ERROR_BANNER_PADDING: i8 = 8;

/// Draw one line that says in which mode a pane is, on an `inverse_surface` as wide
/// as its content.
///
/// That surface stands out from the pane in every theme, and unlike a container
/// role it is not that of a tonal button, a selected row or an error.
///
/// # Arguments
///
/// * `ui` - the ui to draw in.
/// * `palette` - the colours.
/// * `icon` - drawn before the text.
/// * `text` - what the notice says, cut where the ui ends.
///
/// # Returns
///
/// The response of the surface.
pub fn notice(ui: &mut egui::Ui, palette: &Palette, icon: Icon, text: &str) -> Response {
    let ink = rgb(palette.m3.inverse_on_surface);
    Frame::new()
        .fill(rgb(palette.m3.inverse_surface))
        .corner_radius(CornerRadius::same(radius::SM))
        .inner_margin(Margin::symmetric(NOTICE_PADDING.0, NOTICE_PADDING.1))
        .show(ui, |ui| {
            ui.horizontal(|ui| {
                ui.label(icon_label(ui.ctx(), icon, text_size::LARGE, ink));
                line(ui, palette, text, text_size::BODY, ink, Weight::Strong);
            });
        })
        .response
}

/// Padding beside and above the content of a [`notice`], in points.
const NOTICE_PADDING: (i8, i8) = (12, 4);

/// Show a plain tooltip under `response` while it is hovered.
///
/// # Arguments
///
/// * `response` - the widget the tooltip describes.
/// * `palette` - the colours.
/// * `text` - the tooltip's text.
///
/// # Returns
///
/// `response`, for chaining.
pub fn plain_tooltip(response: Response, palette: &Palette, text: &str) -> Response {
    if response.hovered() {
        Area::new(response.id.with("material_tooltip"))
            .order(Order::Tooltip)
            .fixed_pos(response.rect.center_bottom() + Vec2::new(0.0, 4.0))
            .pivot(Align2::CENTER_TOP)
            .interactable(false)
            .show(&response.ctx, |ui| tooltip_surface(ui, palette, text));
    }
    response
}

/// Show a plain tooltip beside the pointer during a drag, inside the window even
/// while the pointer is outside.
///
/// # Arguments
///
/// * `ctx` - the window's context.
/// * `palette` - the colours.
/// * `id` - a stable id for the tooltip.
/// * `pointer` - where the pointer is.
/// * `text` - the tooltip's text.
pub fn drag_tooltip(ctx: &egui::Context, palette: &Palette, id: Id, pointer: Pos2, text: &str) {
    Area::new(id)
        .order(Order::Tooltip)
        .fixed_pos(pointer + DRAG_TOOLTIP_OFFSET)
        .constrain_to(ctx.content_rect().shrink(DRAG_TOOLTIP_MARGIN))
        .interactable(false)
        .show(ctx, |ui| tooltip_surface(ui, palette, text));
}

/// How far a [`drag_tooltip`] is from the pointer, in points.
const DRAG_TOOLTIP_OFFSET: Vec2 = Vec2::new(12.0, 16.0);

/// How far a [`drag_tooltip`] stays from the edges of the window, in points.
const DRAG_TOOLTIP_MARGIN: f32 = 8.0;

/// The surface of a plain tooltip with its text, on one line.
fn tooltip_surface(ui: &mut egui::Ui, palette: &Palette, text: &str) {
    let m3 = &palette.m3;
    Frame::new()
        .fill(rgb(m3.inverse_surface))
        .corner_radius(CornerRadius::same(radius::XS))
        .inner_margin(Margin::symmetric(8, 4))
        .show(ui, |ui| {
            ui.label(
                egui::RichText::new(text)
                    .size(text_size::SMALL)
                    .color(rgb(m3.inverse_on_surface)),
            );
        });
}

/// The colour a [`TipTone`] state line is drawn in: a working agent's cyan
/// (`palette.info`, as its turning indicator), a blocked one's warning, a
/// failed one's error, and a resting one's `on_surface_variant`.
///
/// # Arguments
///
/// * `tone` - how the state reads.
/// * `palette` - the colours.
///
/// # Returns
///
/// The state line's colour.
#[must_use]
pub fn tip_tone_colour(tone: TipTone, palette: &Palette) -> egui::Color32 {
    match tone {
        TipTone::Active => palette.info,
        TipTone::Waiting => palette.warning,
        TipTone::Alert => palette.error,
        TipTone::Resting => rgb(palette.m3.on_surface_variant),
    }
}

/// Diameter of the dot before a tooltip card's state line, in points.
const TIP_DOT: f32 = 6.0;

/// Space a rich tooltip card's frame puts beside its content, in points.
pub const CARD_MARGIN_X: f32 = 16.0;

/// How many characters a card's text may run to before it is wrapped onto more
/// lines instead of widening the card.
const TIP_WRAP_CHARS: usize = 40;

/// `text` laid out for a tooltip card, wrapped once it is longer than
/// [`TIP_WRAP_CHARS`] characters.
///
/// A card says things that can run on past its width: a session's title, a
/// branch name, a model id, the list of what is wrong with a request. A grid
/// cell lays its text out with `TextWrapMode::Extend`, and a plain `Wrap` label
/// wraps at the style's tooltip width - which such a value still fits on one
/// line - so the card grew sideways instead of the text wrapping.
///
/// The text is therefore laid out here, at the width its first
/// [`TIP_WRAP_CHARS`] characters take: anything longer is read in lines of about
/// forty characters, and the card keeps the width it opened at.
///
/// # Arguments
///
/// * `ui` - for the fonts.
/// * `text` - what the card draws.
/// * `font` - the font and size it is drawn in.
/// * `colour` - the ink the card draws it in.
/// * `italics` - whether it is set in italics.
/// * `max_width` - the widest the text may be laid out, in points. The caller
///   measures it once per card so every frame produces the same galley; reading
///   the room left over per line instead lets a grid cell's width chase the row
///   it just drew, and the card then repaints for ever without settling.
///
/// # Returns
///
/// The laid-out text, one line or several.
fn tip_galley(
    ui: &egui::Ui,
    text: &str,
    font: FontId,
    colour: Color32,
    italics: bool,
    max_width: f32,
) -> Arc<Galley> {
    let mut format = egui::text::TextFormat::simple(font.clone(), colour);
    format.italics = italics;
    let mut job = LayoutJob::simple_format(text.to_owned(), format);
    // The budget is measured once by `card_lines`, never read per line: a
    // grid cell's `ui.available_width()` shrinks as its neighbour takes room,
    // so clamping to it inside the cell makes the wrap width follow the width
    // the row just took. The galley then measures differently every frame,
    // `Grid::save` sees a changed state and requests another repaint, and the
    // card never settles (`grid.rs` "We need to always save state").
    job.wrap.max_width = max_width;
    if text.chars().count() > TIP_WRAP_CHARS {
        let head: String = text.chars().take(TIP_WRAP_CHARS).collect();
        job.wrap.max_width = ui
            .fonts_mut(|fonts| fonts.layout_no_wrap(head, font, colour).size().x)
            .min(max_width);
    }
    ui.fonts_mut(|fonts| fonts.layout_job(job))
}

/// Space a rich tooltip card's frame puts above and below its content, in
/// points.
pub const CARD_MARGIN_Y: f32 = 12.0;

/// The ink a rich tooltip card's text is drawn in.
///
/// A rich tooltip sits on `surface_container` ([`card_surface`]), one of the
/// Material surfaces, so its text takes the roles checked against the
/// surfaces: `on_surface` for what the reader came for and
/// `on_surface_variant` for the labels that point at it. The plain tooltip
/// keeps `inverse_on_surface` on `inverse_surface`.
#[derive(Debug, Clone, Copy)]
pub struct CardInk {
    /// The heading, a state word and a fact's value.
    pub content: egui::Color32,
    /// A fact's label and the hint under the facts.
    pub labels: egui::Color32,
}

impl CardInk {
    /// The card's own ink: `on_surface` for what the reader came for,
    /// `on_surface_variant` for the labels that point at it.
    ///
    /// # Arguments
    ///
    /// * `palette` - the colours.
    ///
    /// # Returns
    ///
    /// The ink of a card on `surface_container`.
    #[must_use]
    pub fn new(palette: &Palette) -> Self {
        Self {
            content: rgb(palette.m3.on_surface),
            labels: rgb(palette.m3.on_surface_variant),
        }
    }
}

/// The frame of a rich tooltip card: `surface_container`, elevation 2 and the
/// Material medium (12 point) corner radius, with [`CARD_MARGIN_X`] by
/// [`CARD_MARGIN_Y`] of padding and a one point `outline_variant` edge.
///
/// This is the M3 rich tooltip container. A plain tooltip stays on
/// `inverse_surface` with extra-small corners ([`plain_tooltip`]), because it
/// carries one short line; a card says several things and can be walked onto,
/// so it is a surface in its own right, raised off the window it covers.
///
/// # Arguments
///
/// * `palette` - the colours.
///
/// # Returns
///
/// The card's frame.
#[must_use]
pub fn card_frame(palette: &Palette) -> Frame {
    Frame::new()
        .fill(rgb(palette.m3.surface_container))
        .stroke(Stroke::new(1.0, rgb(palette.m3.outline_variant)))
        .corner_radius(CornerRadius::same(radius::MD))
        .shadow(elevation_shadow(2, palette))
        .inner_margin(Margin::symmetric(CARD_MARGIN_X as i8, CARD_MARGIN_Y as i8))
}

/// Show `tip` as a tooltip card beside `response` while it is hovered, its
/// top-left corner at the point the pointer meets the widget.
///
/// The card is [`card_surface`] with nothing under the facts, and it is drawn
/// only once the pointer has rested for
/// [`rested_for_tooltip`]'s delay: a card that ignored the delay appeared the
/// instant the pointer crossed a row, so sweeping down the pane flashed a card
/// off every row on the way.
///
/// # Arguments
///
/// * `ctx` - the window's context.
/// * `tip` - what the card says.
/// * `anchor` - where the card's top-left corner goes; the window's edge
///   moves it back into view.
/// * `palette` - the colours.
///
/// # Returns
///
/// Nothing. Until the pointer has rested, a repaint is scheduled for the
/// moment it has, and nothing is drawn.
pub fn card_tooltip(ctx: &egui::Context, tip: &RowTip, anchor: egui::Pos2, palette: &Palette) {
    if !rested_for_tooltip(ctx) {
        return;
    }
    // The card's rectangle and the content's value are the caller's when it
    // draws rows under the card; a plain tooltip has neither.
    card_surface(
        ctx,
        Id::unique("material_tooltip_card"),
        tip,
        anchor,
        palette,
        false,
        |_ui| (),
    );
}

/// The size a card's area starts from: the whole window.
///
/// An egui area sizes itself from what it drew last frame, so the first pass
/// needs room for a card holding a long list as well as a two-fact tooltip;
/// giving it less would cut the card's last rows off at the bottom. The card
/// still shrinks to what it draws.
///
/// # Arguments
///
/// * `ctx` - the window's context.
///
/// # Returns
///
/// The window's size.
fn card_default_size(ctx: &egui::Context) -> Vec2 {
    ctx.content_rect().size()
}

/// Draw `tip` as a card at `anchor`, then whatever `content` adds under it.
///
/// The card is the Material rich tooltip ([`card_frame`]): `surface_container`
/// filled, elevation 2, medium corners and 16 by 12 points of padding, with a
/// hierarchy a list of `Label: value` lines cannot give - the heading in
/// `on_surface` on the title-medium scale, the state line under it preceded by
/// a dot in its own tone, then one row per fact with its label in
/// `on_surface_variant` and its value in `on_surface`. A value longer than
/// `TIP_WRAP_CHARS` characters wraps onto the card's own width rather than
/// widening the card past it. A `divider` separates the facts from whatever
/// `content` puts under them.
///
/// The state word itself stays in `on_surface` rather than taking its tone
/// colour: the tone is carried by the dot, which repeats what the word already
/// says, so the line keeps its contrast whatever the theme.
///
/// The caller owns where the card's corner goes, whether a widget is hovered,
/// and whether the card may be interacted with. egui's own tooltip machinery
/// anchors a tooltip to its widget's bottom-left corner, which a widget filling
/// the width of a pane puts at the pane's own left edge; anchoring at the
/// pointer needs the pointer, so the anchor is the caller's. A card the reader
/// can click or scroll (`interactable`) must not be movable, or dragging one
/// of its rows would move the whole card.
///
/// This helper does not decide when the card opens: [`card_tooltip`] holds a
/// plain tooltip back until the pointer rests, and a card the reader can walk
/// onto stays open while it is on it, which a rest check in here would end.
///
/// # Arguments
///
/// * `ctx` - the window's context.
/// * `id` - the card's area id; one per open card.
/// * `tip` - what the card says.
/// * `anchor` - where the card's top-left corner goes; the window's edge
///   moves it back into view.
/// * `palette` - the colours.
/// * `interactable` - whether the pointer can reach the card's own widgets;
///   an interactive card is drawn on top of what it covers instead of letting
///   clicks through to it.
/// * `content` - draws whatever goes under the facts; its value is returned.
///
/// # Returns
///
/// The card's rectangle, and what `content` returned.
pub fn card_surface<R>(
    ctx: &egui::Context,
    id: Id,
    tip: &RowTip,
    anchor: egui::Pos2,
    palette: &Palette,
    interactable: bool,
    content: impl FnOnce(&mut egui::Ui) -> R,
) -> (Rect, R) {
    let ink = CardInk::new(palette);
    let shown = Area::new(id)
        .order(Order::Tooltip)
        .fixed_pos(anchor)
        .constrain(true)
        // An area sizes itself from what it drew last frame, so the first pass
        // must be roomy enough for the whole card: the default would cap its
        // height and cut its last rows off the bottom.
        .default_size(card_default_size(ctx))
        .movable(false)
        .interactable(interactable)
        .show(ctx, |ui| {
            ui.set_max_width(ui.spacing().tooltip_width);
            card_frame(palette)
                .show(ui, |ui| {
                    ui.spacing_mut().item_spacing.y = 4.0;
                    card_lines(ui, tip, palette, ink);
                    // `content` may widen the card past the tooltip's text
                    // column (a list of rows is wider than a fact), so the
                    // area gets the frame's new width as its own: an area sizes
                    // itself from the last frame, and a second child laid out
                    // in the first pass's narrower room would wrap.
                    let content = content(ui);
                    ui.set_width(ui.min_rect().width());
                    content
                })
                .inner
        });
    remember_tooltip_shown(ctx);
    (shown.response.rect, shown.inner)
}

/// A one point `outline_variant` rule across the card, separating the row's
/// facts from a list of rows drawn under them.
///
/// The rule is painted across the card's whole width rather than the text
/// column's, so it reads as the card's own edge instead of as an underline on
/// the last fact.
///
/// # Arguments
///
/// * `ui` - the card's ui; the rule takes its available width.
/// * `palette` - the colours.
pub fn card_divider(ui: &mut egui::Ui, palette: &Palette) {
    let (rect, _) = ui.allocate_exact_size(Vec2::new(ui.available_width(), 1.0), Sense::hover());
    if ui.is_rect_visible(rect) {
        ui.painter().hline(
            rect.x_range(),
            rect.center().y,
            Stroke::new(1.0, rgb(palette.m3.outline_variant)),
        );
    }
}

/// Draw what a card says about a row: its heading, its state and its facts.
///
/// # Arguments
///
/// * `ui` - the card's ui.
/// * `tip` - what the card says.
/// * `palette` - the colours (for the state dot's tone).
/// * `ink` - the card's text colours.
fn card_lines(ui: &mut egui::Ui, tip: &RowTip, palette: &Palette, ink: CardInk) {
    // Measured once, here, and handed to every line: `tip_galley` must not read
    // `ui.available_width()` itself, because inside a grid cell that shrinks as
    // the neighbour takes room, so the galley would measure differently every
    // frame and the card would never settle on one layout.
    let budget = ui.available_width();
    // Every line is laid out by `tip_galley`, so anything over forty characters
    // wraps onto the card's own width instead of widening it.
    ui.add(egui::Label::new(tip_galley(
        ui,
        &tip.heading,
        label_font(ui.ctx(), text_size::LARGE),
        ink.content,
        false,
        budget,
    )));
    // The state line sits beside the dot, so it gets what the dot leaves.
    let state_width = (budget - TIP_DOT - ui.spacing().item_spacing.x).max(0.0);
    ui.horizontal(|ui| {
        let (dot, _) = ui.allocate_exact_size(Vec2::splat(TIP_DOT), Sense::hover());
        ui.painter().circle_filled(
            dot.center(),
            TIP_DOT / 2.0,
            tip_tone_colour(tip.tone, palette),
        );
        ui.add(egui::Label::new(tip_galley(
            ui,
            &tip.state,
            FontId::proportional(text_size::SMALL),
            ink.content,
            false,
            state_width,
        )));
    });
    if tip.fields.is_empty() && tip.hint.is_none() {
        return;
    }
    ui.add_space(4.0);
    let field_column_width = ((budget - 8.0) / 2.0).max(0.0);
    egui::Grid::new("material_tooltip_card_fields")
        .num_columns(2)
        .spacing([12.0, 4.0])
        .show(ui, |ui| {
            for field in &tip.fields {
                ui.add(egui::Label::new(tip_galley(
                    ui,
                    field.label,
                    FontId::proportional(text_size::SMALL),
                    ink.labels,
                    false,
                    field_column_width,
                )));
                ui.add(egui::Label::new(tip_galley(
                    ui,
                    &field.value,
                    FontId::proportional(text_size::SMALL),
                    ink.content,
                    false,
                    field_column_width,
                )));
                ui.end_row();
            }
        });
    if let Some(hint) = tip.hint.as_deref() {
        ui.add_space(4.0);
        ui.add(egui::Label::new(tip_galley(
            ui,
            hint,
            FontId::proportional(text_size::SMALL),
            ink.labels,
            true,
            budget,
        )));
    }
}

/// Whether the pointer has rested long enough for a tooltip, or a tooltip was
/// showing so recently that the next one opens at once.
///
/// This is the rule egui's own tooltips follow: wait
/// [`tooltip_delay`](egui::style::Interaction::tooltip_delay) after the
/// pointer last moved, hold off while it is still travelling
/// ([`show_tooltips_only_when_still`](egui::style::Interaction::show_tooltips_only_when_still)),
/// and skip both once a tooltip
/// has been shown within [`tooltip_grace_time`](egui::style::Interaction::tooltip_grace_time),
/// so moving from one row to the next shows the next card straight away.
///
/// A frame in which the wait is not yet over schedules a repaint for the
/// moment it is, because a still pointer generates no frames of its own and
/// nothing else would ask for one.
///
/// # Arguments
///
/// * `ctx` - the window's context.
///
/// # Returns
///
/// `true` when the card should be drawn this frame.
#[must_use]
pub fn rested_for_tooltip(ctx: &egui::Context) -> bool {
    // A harness or the widget inspector holds the window still, so the pointer
    // is always considered rested there.
    if ctx.memory(|mem| mem.everything_is_visible()) {
        return true;
    }
    let (tooltip_grace_time, tooltip_delay, only_when_still) = {
        let interaction = &ctx.global_style().interaction;
        (
            interaction.tooltip_grace_time,
            interaction.tooltip_delay,
            interaction.show_tooltips_only_when_still,
        )
    };
    let since_tooltip = last_tooltip_age(ctx);
    if since_tooltip < tooltip_grace_time {
        return true;
    }
    let (moved_for, still, scrolling) = ctx.input(|i| {
        (
            i.pointer.time_since_last_movement(),
            i.pointer.is_still(),
            i.is_scrolling(),
        )
    });
    if only_when_still && (!still || scrolling) {
        // Wait for the pointer to stop; its own movement wakes the window.
        return false;
    }
    if moved_for < tooltip_delay {
        ctx.request_repaint_after(std::time::Duration::from_secs_f32(
            tooltip_delay - moved_for,
        ));
        return false;
    }
    true
}

/// How many seconds ago the last card was drawn, or
/// [`f32::INFINITY`] when none has been.
///
/// The card records its own showing time, because egui's record
/// (`Tooltip::seconds_since_last_tooltip`) belongs to its own tooltips and a
/// card drawn here never touches it.
///
/// # Arguments
///
/// * `ctx` - the window's context.
///
/// # Returns
///
/// The age of the last card, in seconds.
fn last_tooltip_age(ctx: &egui::Context) -> f32 {
    let shown_at = ctx.data(|data| data.get_temp::<f64>(card_shown_at_id()));
    let now = ctx.input(|i| i.time);
    shown_at.map_or(f32::INFINITY, |shown_at| (now - shown_at) as f32)
}

/// The id the last card's showing time is stored under.
fn card_shown_at_id() -> Id {
    Id::unique("material_tooltip_card_shown_at")
}

/// Remember that a card was drawn now, so the next one skips the delay.
///
/// # Arguments
///
/// * `ctx` - the window's context.
fn remember_tooltip_shown(ctx: &egui::Context) {
    let now = ctx.input(|i| i.time);
    ctx.data_mut(|data| data.insert_temp(card_shown_at_id(), now));
}

/// Show a snackbar at the bottom centre of the window.
///
/// # Arguments
///
/// * `ctx` - the window's context.
/// * `palette` - the colours.
/// * `id` - a stable id for this snackbar.
/// * `label` - the snackbar's accessible name; its message is read as a
///   `Role::Status` under it.
/// * `text` - the message.
/// * `action` - an optional action label, drawn as a text button.
///
/// # Returns
///
/// `true` when the action was clicked this frame.
pub fn snackbar(
    ctx: &egui::Context,
    palette: &Palette,
    id: Id,
    label: &str,
    text: &str,
    action: Option<&str>,
) -> bool {
    let bottom = ctx.content_rect().bottom() - SNACKBAR_MARGIN;
    let line = |ui: &mut egui::Ui| snackbar_line(ui, palette, text, action);
    let edge = (bottom, Align2::CENTER_BOTTOM);
    snackbar_surface(ctx, palette, id, label, edge, line)
}

/// Show a [`snackbar`] at the top centre of the window instead, for a notice that must
/// not be over what is at the bottom.
///
/// # Arguments
///
/// * `ctx` - the window's context.
/// * `palette` - the colours.
/// * `id` - a stable id for this snackbar.
/// * `label` - the snackbar's accessible name, as for [`snackbar`].
/// * `text` - the message.
/// * `action` - an optional action label, drawn as a text button.
/// * `top` - where its upper edge is, below what it must not cover.
///
/// # Returns
///
/// `true` when the action was clicked this frame.
pub fn snackbar_at_top(
    ctx: &egui::Context,
    palette: &Palette,
    id: Id,
    label: &str,
    text: &str,
    action: Option<&str>,
    top: f32,
) -> bool {
    let line = |ui: &mut egui::Ui| snackbar_line(ui, palette, text, action);
    snackbar_surface(ctx, palette, id, label, (top, Align2::CENTER_TOP), line)
}

/// Draw the message of a snackbar and its action in one row. Returns whether the
/// action was clicked.
fn snackbar_line(ui: &mut egui::Ui, palette: &Palette, text: &str, action: Option<&str>) -> bool {
    let m3 = &palette.m3;
    ui.horizontal(|ui| {
        ui.label(
            egui::RichText::new(text)
                .size(text_size::BODY)
                .color(rgb(m3.inverse_on_surface)),
        );
        action.is_some_and(|action| {
            ui.add_space(24.0);
            let label = egui::RichText::new(action)
                .font(label_large(ui.ctx()))
                .color(rgb(m3.inverse_primary));
            ui.add(egui::Button::new(label).frame(false)).clicked()
        })
    })
    .inner
}

/// Show a snackbar with a longer message and several actions, which are in a row of
/// their own below it. The message is wrapped, and what is too long even so is cut off
/// on screen but not in its accessible name.
///
/// # Arguments
///
/// * `ctx` - the window's context.
/// * `palette` - the colours.
/// * `id` - a stable id for this snackbar. With another one its buttons are new too.
/// * `label` - the snackbar's accessible name, as for [`snackbar`].
/// * `text` - the message.
/// * `bottom` - where its lower edge is, for one that must not cover what is there.
/// * `actions` - the label of each action, in the order of the Tab key, and whether
///   they can be pressed.
///
/// # Returns
///
/// The button of each action.
pub fn snackbar_with_actions(
    ctx: &egui::Context,
    palette: &Palette,
    id: Id,
    label: &str,
    text: &str,
    bottom: f32,
    (actions, is_enabled): (&[&str], bool),
) -> Vec<Response> {
    let window = ctx.content_rect().shrink(SNACKBAR_MARGIN);
    let width = window.width().min(SNACKBAR_MAX_WIDTH) - SNACKBAR_PADDING.sum().x;
    // The buttons are on the inverse surface.
    let mut inverse = *palette;
    inverse.m3.primary = palette.m3.inverse_primary;
    inverse.m3.secondary = palette.m3.inverse_primary;
    inverse.m3.on_surface = palette.m3.inverse_on_surface;
    let edge = (bottom, Align2::CENTER_BOTTOM);
    snackbar_surface(ctx, palette, id, label, edge, |ui| {
        ui.set_width(width);
        let colour = rgb(palette.m3.inverse_on_surface);
        let font = FontId::proportional(text_size::BODY);
        let mut job = LayoutJob::simple(text.to_string(), font, colour, width);
        job.wrap.max_rows = SNACKBAR_MAX_ROWS;
        ui.add(egui::Label::new(job).wrap());
        ui.horizontal(|ui| {
            let gaps = ui.spacing().item_spacing.x * actions.len() as f32;
            let row: f32 = actions.iter().map(|it| super::button::width(ui, it)).sum();
            // At the end of the row, and still drawn from the first to the last.
            ui.add_space((width - row - gaps).max(0.0));
            if !is_enabled {
                ui.disable();
            }
            let draw = |action: &&str| {
                let button = super::button::button(ui, &inverse, ButtonKind::Text, None, action);
                crate::panels::keyboard_owner::register(ui.ctx(), button.id);
                button
            };
            actions.iter().map(draw).collect()
        })
        .inner
    })
}

/// Draw `contents` on the surface of a snackbar called `label`, in the middle of the
/// window. `pivot` says which of its edges is at `edge`: the upper one with
/// `CENTER_TOP`, the lower one with `CENTER_BOTTOM`.
fn snackbar_surface<R>(
    ctx: &egui::Context,
    palette: &Palette,
    id: Id,
    label: &str,
    (edge, pivot): (f32, Align2),
    contents: impl FnOnce(&mut egui::Ui) -> R,
) -> R {
    Area::new(id)
        .order(Order::Foreground)
        .fixed_pos(Pos2::new(ctx.content_rect().center().x, edge))
        .pivot(pivot)
        .show(ctx, |ui| {
            let shown = Frame::new()
                .fill(rgb(palette.m3.inverse_surface))
                .corner_radius(CornerRadius::same(radius::XS))
                .inner_margin(SNACKBAR_PADDING)
                .shadow(super::elevation_shadow(3, palette))
                .show(ui, contents);
            shown
                .response
                .widget_info(|| WidgetInfo::labeled(Role::Status, true, label));
            shown.inner
        })
        .inner
}

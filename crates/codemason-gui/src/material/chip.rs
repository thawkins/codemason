//! Material Design 3 assist and filter chips.
//!
//! [`chip`] draws one: 32 points high with small (8 point) corners. An
//! assist chip and an unselected filter chip have an `outline_variant`
//! border; a selected filter chip is filled with `secondary_container` and
//! shows a check icon. A status chip shows a service's state: a green check
//! while it is on (filled like a selected filter chip, or with
//! `error_container` for a caution service) and a red cross while it is off,
//! so it keeps one width in both states.
//! [`chip_dense`] draws the same chip at the M3 density of
//! [`DENSE_HEIGHT`], for rows as tight as the status bar, and
//! [`focusable_chip_dense`] one that the keyboard reaches, for a dialog.
//!
//! Dependencies: `egui`, and this crate's palette and icons.

use egui::{CornerRadius, Response, Role, Sense, Stroke, StrokeKind, Vec2, WidgetInfo};

use super::{
    content_colour, elided_galley, icon_galley, label_large, paint_focus_ring, paint_state_layer,
    text_galley,
};
use crate::icons::Icon;
use crate::metrics::radius;
use crate::palette::{Palette, rgb};

/// Height of a chip, in points.
pub const HEIGHT: f32 = 32.0;

/// Height of a dense chip, in points: one row of a text line, so a status
/// bar row keeps its height.
pub const DENSE_HEIGHT: f32 = 20.0;

/// Padding beside the label, in points.
const PADDING: f32 = 16.0;

/// Padding beside the label of a dense chip, in points.
const DENSE_PADDING: f32 = 8.0;

/// Padding before a leading icon, in points.
const ICON_PADDING: f32 = 8.0;

/// Size of a leading icon, in points.
const ICON_SIZE: f32 = 18.0;

/// Gap between the icon and the label, in points.
const ICON_GAP: f32 = 8.0;

/// The kind of a chip.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ChipKind {
    /// A suggested action.
    Assist,
    /// A filter that is on or off.
    Filter {
        /// Whether the filter is on.
        selected: bool,
    },
    /// A service's on/off state: a green check while on, a red cross while
    /// off.
    Status {
        /// Whether the service is on.
        on: bool,
        /// Whether the on state carries risk (it lets the agent act without
        /// asking); such a chip is filled with `error_container` while on.
        caution: bool,
    },
}

/// Draw a chip.
///
/// # Arguments
///
/// * `ui` - the ui to draw in.
/// * `palette` - the colours.
/// * `kind` - assist, or filter with its state.
/// * `icon` - an optional leading icon; a selected filter chip shows a
///   check instead.
/// * `label` - the chip's text, also its accessible name.
///
/// # Returns
///
/// The chip's response; a filter chip's caller flips its state on a click.
pub fn chip(
    ui: &mut egui::Ui,
    palette: &Palette,
    kind: ChipKind,
    icon: Option<Icon>,
    label: &str,
) -> Response {
    draw(
        ui,
        palette,
        kind,
        icon,
        label,
        HEIGHT,
        PADDING,
        Sense::click(),
        None,
        None,
    )
}

/// Draw an assist chip that fits `max_width`, cutting its label with an
/// ellipsis when the label would make it wider. The accessible name stays the
/// whole label.
///
/// # Arguments
///
/// * `ui` - the ui to draw in.
/// * `palette` - the colours.
/// * `label` - the chip's text, also its accessible name.
/// * `max_width` - the widest the chip may be, in points.
///
/// # Returns
///
/// The chip's response.
pub fn chip_capped(ui: &mut egui::Ui, palette: &Palette, label: &str, max_width: f32) -> Response {
    draw(
        ui,
        palette,
        ChipKind::Assist,
        None,
        label,
        HEIGHT,
        PADDING,
        Sense::click(),
        Some(max_width),
        None,
    )
}

/// Draw a filter chip that fits `max_width`, cutting its label with an ellipsis
/// when the label would make it wider. The accessible name stays the whole label,
/// and the pointer shows it when it is cut.
///
/// # Arguments
///
/// * `ui` - the ui to draw in.
/// * `palette` - the colours.
/// * `selected` - whether the filter is on.
/// * `label` - the chip's text, also its accessible name.
/// * `max_width` - the widest the chip may be, in points.
///
/// # Returns
///
/// The chip's response; the caller flips the filter on a click.
pub fn filter_chip_capped(
    ui: &mut egui::Ui,
    palette: &Palette,
    selected: bool,
    label: &str,
    max_width: f32,
) -> Response {
    let kind = ChipKind::Filter { selected };
    let icon_room = geometry(kind, None, HEIGHT, PADDING);
    let icon_room = icon_room.leading + icon_room.icon_width - PADDING;
    let cut = capped_width(ui, label, f32::INFINITY) + icon_room > max_width;
    let response = draw(
        ui,
        palette,
        kind,
        None,
        label,
        HEIGHT,
        PADDING,
        Sense::click(),
        Some(max_width),
        None,
    );
    if cut {
        response.on_hover_text(label)
    } else {
        response
    }
}

/// The width [`chip_capped`] gives `label`, in points, for a row that has to
/// know whether the chip still fits.
#[must_use]
pub(crate) fn capped_width(ui: &egui::Ui, label: &str, max_width: f32) -> f32 {
    // Measuring only: no pixel is painted, so no colour is needed.
    let colour = egui::Color32::TRANSPARENT;
    let text = text_galley(ui, label, label_large(ui.ctx()), colour);
    (PADDING + text.size().x + PADDING).min(max_width)
}

/// Draw a dense chip: [`chip`] at [`DENSE_HEIGHT`] with tighter padding.
///
/// A dense chip is click-only: it never takes the keyboard focus, because
/// the rows it is made for (the status bar) sit beside the prompt, and a
/// focused control there would share Enter with the prompt, which sends the
/// draft.
///
/// # Arguments
///
/// * `ui` - the ui to draw in.
/// * `palette` - the colours.
/// * `kind` - assist, filter or status, with its state.
/// * `icon` - an optional leading icon; a selected filter chip shows a
///   check instead, and a status chip its check or cross.
/// * `label` - the chip's text, also its accessible name.
///
/// # Returns
///
/// The chip's response; the caller flips a filter's state on a click.
pub fn chip_dense(
    ui: &mut egui::Ui,
    palette: &Palette,
    kind: ChipKind,
    icon: Option<Icon>,
    label: &str,
) -> Response {
    draw(
        ui,
        palette,
        kind,
        icon,
        label,
        DENSE_HEIGHT,
        DENSE_PADDING,
        Sense::CLICK,
        None,
        None,
    )
}

/// Draw a dense chip whose label and icon are tinted `tint` instead of its
/// kind's own content colour.
///
/// A status cell of the `/tools list` table is such a chip (spec
/// `metatoolspec` FR-037): its label is the status word and its colour the
/// tool's status colour, so the colour is never the only signal (NFR-006).
///
/// # Arguments
///
/// * `ui` - the ui to draw in.
/// * `palette` - the colours.
/// * `kind` - assist, filter or status, with its state.
/// * `icon` - an optional leading icon.
/// * `label` - the chip's text, also its accessible name.
/// * `tint` - the colour of the label and icon.
///
/// # Returns
///
/// The chip's response; a filter chip's caller flips its state on a click.
pub fn chip_dense_tinted(
    ui: &mut egui::Ui,
    palette: &Palette,
    kind: ChipKind,
    icon: Option<Icon>,
    label: &str,
    tint: egui::Color32,
) -> Response {
    draw(
        ui,
        palette,
        kind,
        icon,
        label,
        DENSE_HEIGHT,
        DENSE_PADDING,
        Sense::CLICK,
        None,
        Some(tint),
    )
}

/// Draw a dense chip that fits `max_width`, cutting its label with an ellipsis
/// when the label would make the chip wider.
///
/// The chip is a dense chip in every other way: same height, same padding,
/// same role. It is capped for a row that must not reflow - the status bar,
/// whose items are laid out wrapped - where a label that quotes something
/// (a forge's own words about a failing check, say) can be any length. The
/// accessible name stays the whole label, so a screen reader reads what the
/// chip's width had to cut.
///
/// # Arguments
///
/// * `ui` - the ui to draw in.
/// * `palette` - the colours.
/// * `kind` - assist, filter or status, with its state.
/// * `icon` - an optional leading icon; a selected filter chip shows a
///   check instead, and a status chip its check or cross.
/// * `label` - the chip's text, also its accessible name, however much of it
///   the chip has room to draw.
/// * `max_width` - the widest the chip may be, in points.
///
/// # Returns
///
/// The chip's response; a filter chip's caller flips its state on a click.
pub fn chip_dense_capped(
    ui: &mut egui::Ui,
    palette: &Palette,
    kind: ChipKind,
    icon: Option<Icon>,
    label: &str,
    max_width: f32,
) -> Response {
    draw(
        ui,
        palette,
        kind,
        icon,
        label,
        DENSE_HEIGHT,
        DENSE_PADDING,
        Sense::CLICK,
        Some(max_width),
        None,
    )
}

/// Draw a dense chip that takes the keyboard focus, for a dialog: [`chip_dense`]
/// does not, because it is made for the rows beside the prompt. A label that would
/// make it wider than `max_width` is cut with an ellipsis, and the pointer then
/// shows the whole.
///
/// # Arguments
///
/// * `ui` - the ui to draw in.
/// * `palette` - the colours.
/// * `kind` - assist, filter or status, with its state.
/// * `label` - the chip's text, also its accessible name.
/// * `max_width` - the widest the chip may be, in points.
///
/// # Returns
///
/// The chip's response; a filter chip's caller flips its state on a click.
pub fn focusable_chip_dense(
    ui: &mut egui::Ui,
    palette: &Palette,
    kind: ChipKind,
    label: &str,
    max_width: f32,
) -> Response {
    let cut = chip_dense_width(ui, kind, None, label) > max_width;
    let response = draw(
        ui,
        palette,
        kind,
        None,
        label,
        DENSE_HEIGHT,
        DENSE_PADDING,
        Sense::click(),
        Some(max_width),
        None,
    );
    if cut {
        response.on_hover_text(label)
    } else {
        response
    }
}

/// The parts a chip's width is made of, beside its label.
#[derive(Debug, Clone, Copy)]
struct Geometry {
    /// The icon it draws, after its kind's own substitution.
    icon: Option<Icon>,
    /// The glyph's size, in points.
    icon_size: f32,
    /// The room before the icon (or before the label when it has none).
    leading: f32,
    /// The room the icon and the gap after it take.
    icon_width: f32,
}

/// Resolve the icon a chip of `kind` draws and the room beside its label.
///
/// [`draw`] and [`chip_dense_width`] both ask this, so the width a caller
/// reserves is the width the chip takes.
///
/// # Arguments
///
/// * `kind` - the chip's kind, whose own icons win over `icon`.
/// * `icon` - the icon the caller would like, for an assist or unselected
///   filter chip.
/// * `height` - the chip's height, in points.
/// * `padding` - the padding beside its label, in points.
///
/// # Returns
///
/// The room the chip's icon takes beside its label.
fn geometry(kind: ChipKind, icon: Option<Icon>, height: f32, padding: f32) -> Geometry {
    let icon = match kind {
        ChipKind::Status { on: true, .. } | ChipKind::Filter { selected: true } => {
            Some(Icon::Check)
        }
        ChipKind::Status { on: false, .. } => Some(Icon::Cross),
        ChipKind::Filter { selected: false } | ChipKind::Assist => icon,
    };
    let icon_size = ICON_SIZE.min(height - 6.0);
    let leading = if icon.is_some() {
        ICON_PADDING.min(padding)
    } else {
        padding
    };
    let icon_width = if icon.is_some() {
        icon_size + ICON_GAP.min(padding / 2.0)
    } else {
        0.0
    };
    Geometry {
        icon,
        icon_size,
        leading,
        icon_width,
    }
}

/// The width a dense chip needs to draw `label`: its padding, its icon and the
/// label itself, measured in the font the chip sets it in.
///
/// A caller that gives a chip a fixed slot ([`chip_dense_capped`]) measures
/// the slot with this, so the room it reserves is the room the widest label it
/// can carry takes, and a shorter one is not cut for nothing.
///
/// # Arguments
///
/// * `ui` - the ui the chip would be drawn in, for its fonts.
/// * `kind` - the chip's kind, whose own icons win over `icon`.
/// * `icon` - the icon the caller would like, for an assist chip.
/// * `label` - the chip's text.
///
/// # Returns
///
/// The chip's width, in points.
#[must_use]
pub fn chip_dense_width(ui: &egui::Ui, kind: ChipKind, icon: Option<Icon>, label: &str) -> f32 {
    let Geometry {
        leading,
        icon_width,
        ..
    } = geometry(kind, icon, DENSE_HEIGHT, DENSE_PADDING);
    // Measuring only: no pixel is painted, so no colour is needed.
    let text = text_galley(ui, label, label_large(ui.ctx()), egui::Color32::TRANSPARENT);
    leading + icon_width + text.size().x + DENSE_PADDING
}

/// Draw a chip `height` points high with `padding` beside its label,
/// responding to `sense`.
#[allow(clippy::too_many_arguments)] // The public wrappers fix the rest.
fn draw(
    ui: &mut egui::Ui,
    palette: &Palette,
    kind: ChipKind,
    icon: Option<Icon>,
    label: &str,
    height: f32,
    padding: f32,
    sense: Sense,
    max_width: Option<f32>,
    tint: Option<egui::Color32>,
) -> Response {
    let m3 = &palette.m3;
    let selected = matches!(
        kind,
        ChipKind::Filter { selected: true } | ChipKind::Status { on: true, .. }
    );
    let Geometry {
        icon,
        icon_size,
        leading,
        icon_width,
    } = geometry(kind, icon, height, padding);
    let default_content = match kind {
        ChipKind::Filter { selected: true }
        | ChipKind::Status {
            on: true,
            caution: false,
        } => rgb(m3.on_secondary_container),
        ChipKind::Status {
            on: true,
            caution: true,
        } => rgb(m3.on_error_container),
        ChipKind::Filter { selected: false } | ChipKind::Status { on: false, .. } => {
            rgb(m3.on_surface_variant)
        }
        ChipKind::Assist => rgb(m3.on_surface),
    };
    let content = content_colour(ui, palette, tint.unwrap_or(default_content));
    // A capped chip gives its label the room that is left once the padding and
    // the icon have theirs, and cuts the label there rather than growing past
    // the row it was given.
    let text = match max_width {
        Some(max) => elided_galley(
            ui,
            label,
            label_large(ui.ctx()),
            content,
            (max - leading - icon_width - padding).max(0.0),
        ),
        None => text_galley(ui, label, label_large(ui.ctx()), content),
    };
    let width =
        (leading + icon_width + text.size().x + padding).min(max_width.unwrap_or(f32::INFINITY));
    let (rect, response) = ui.allocate_exact_size(Vec2::new(width, height), sense);
    response.widget_info(|| match kind {
        ChipKind::Filter { selected } | ChipKind::Status { on: selected, .. } => {
            WidgetInfo::selected(Role::CheckBox, ui.is_enabled(), selected, label)
        }
        ChipKind::Assist => WidgetInfo::labeled(Role::Button, ui.is_enabled(), label),
    });
    if !ui.is_rect_visible(rect) {
        return response;
    }
    let corner = CornerRadius::same(radius::SM);
    if selected {
        let container = match kind {
            ChipKind::Status { caution: true, .. } => m3.error_container,
            ChipKind::Status { caution: false, .. }
            | ChipKind::Filter { .. }
            | ChipKind::Assist => m3.secondary_container,
        };
        ui.painter().rect_filled(rect, corner, rgb(container));
    } else {
        ui.painter().rect_stroke(
            rect,
            corner,
            Stroke::new(1.0, rgb(m3.outline_variant)),
            StrokeKind::Inside,
        );
    }
    paint_state_layer(ui, &response, corner, content);
    let mut x = rect.left() + leading;
    if let Some(icon) = icon {
        let tint = match kind {
            ChipKind::Status { on: true, .. } => content_colour(ui, palette, palette.success),
            ChipKind::Status { on: false, .. } => content_colour(ui, palette, palette.error),
            ChipKind::Filter { selected: true } => content,
            ChipKind::Filter { selected: false } | ChipKind::Assist => {
                content_colour(ui, palette, rgb(m3.primary))
            }
        };
        let glyph = icon_galley(ui, icon, icon_size, tint);
        let y = rect.center().y - glyph.size().y / 2.0;
        ui.painter().galley(egui::pos2(x, y), glyph, tint);
        x += icon_width;
    }
    let y = rect.center().y - text.size().y / 2.0;
    ui.painter().galley(egui::pos2(x, y), text, content);
    paint_focus_ring(ui, &response, corner, palette);
    response
}

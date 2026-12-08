//! The Material Design 3 exposed dropdown menu: one choice out of a fixed
//! list, drawn as an outlined field.
//!
//! [`dropdown`] draws the same 56-point box as the outlined text field
//! ([`HEIGHT`], the text field's border, floating label and supporting text via
//! `text_field::decorate`), holding the selected entry's text and a trailing
//! chevron. A click opens a Material menu surface ([`menu_frame`]) under the
//! box with one row per entry, the selected one carrying a checkmark, and
//! choosing a row sets the index and marks the response `changed()`.
//!
//! A choice from a list is a dropdown, not a field that takes typed text: the
//! caller's value is an index into the entries it passes, so nothing can be
//! entered that the list does not hold.
//!
//! Dependencies: `egui`, this crate's palette, metrics, icons, and the menu and
//! text-field components.

use egui::{Id, Response, Sense, Shape, Vec2};

use super::menu::{ITEM_HEIGHT, SURFACE_PADDING, menu_frame, menu_item};
use super::text_field::{self, Look, decorate, text_area};
use super::{content_colour, elided_galley, icon_galley};
use crate::icons::Icon;
use crate::palette::{Palette, rgb};

/// Height of the dropdown, in points: the outlined text field's, so a form of
/// fields and dropdowns lines up.
pub const HEIGHT: f32 = text_field::HEIGHT;

/// Size of the trailing chevron, in points.
const CHEVRON_SIZE: f32 = 24.0;

/// Space between the value and the trailing chevron, in points.
const CHEVRON_GAP: f32 = 12.0;

/// How many entries the menu shows before it scrolls.
///
/// A research project can hold more items than a menu has room for, and so can
/// a run of projects with names alike; past this the rows scroll inside the
/// menu instead of continuing off the window, where nothing could reach them.
const VISIBLE_ROWS: f32 = 8.0;

/// The widget id of the dropdown labelled `label`.
///
/// # Returns
///
/// A window-wide id derived from the label, so two dropdowns shown at once
/// need two labels; the popup's own id is derived from it.
#[must_use]
pub fn dropdown_id(label: &str) -> Id {
    Id::unique(("material_dropdown", label))
}

/// Draw a dropdown: one of `options`, with the selected entry shown in an
/// outlined field and the rest offered in a menu.
///
/// # Arguments
///
/// * `ui` - the ui to draw in; the dropdown fills its available width. The
///   floating label's border gap is filled with `ui`'s `panel_fill`, so a
///   dropdown on another surface sets that to the surface's colour.
/// * `palette` - the colours.
/// * `label` - the dropdown's label, also its accessible name.
/// * `options` - the entries to choose between.
/// * `selected` - the selected entry's index; set when another is chosen, and
///   clamped read-only when it names no entry.
/// * `supporting` - optional supporting (or error) text under the dropdown.
/// * `error` - whether the dropdown is in the error state.
///
/// # Returns
///
/// The dropdown's response: `changed()` when another entry was chosen,
/// `clicked()` when its box was clicked.
pub fn dropdown(
    ui: &mut egui::Ui,
    palette: &Palette,
    label: &str,
    options: &[&str],
    selected: &mut usize,
    supporting: Option<&str>,
    error: bool,
) -> Response {
    dropdown_with_id(
        ui,
        palette,
        dropdown_id(label),
        label,
        options,
        selected,
        supporting,
        error,
    )
}

/// [`dropdown`] at a caller-chosen widget id.
///
/// [`dropdown_id`] derives the id from the label, so two dropdowns shown at
/// once need two labels; a caller that draws several carrying the same label at
/// the same time passes a per-instance id instead.
///
/// The arguments and the returned response are those of [`dropdown`].
pub fn dropdown_with_id(
    ui: &mut egui::Ui,
    palette: &Palette,
    id: Id,
    label: &str,
    options: &[&str],
    selected: &mut usize,
    supporting: Option<&str>,
    error: bool,
) -> Response {
    let width = ui.available_width();
    // The box is laid out here and its interaction registered under the
    // caller's id, rather than taking the id the allocation would invent: a
    // dropdown's identity is `dropdown_id(label)`, which a caller uses to focus
    // it, so it must not shift when a widget is added above it.
    let (rect, _space) = ui.allocate_exact_size(Vec2::new(width, HEIGHT), Sense::hover());
    let mut response = ui.interact(rect, id, Sense::click());
    let value = options.get(*selected).copied().unwrap_or("");
    // The label always floats: a dropdown always shows an entry, so the box is
    // never empty.
    let look = Look {
        label,
        empty: false,
        focused: response.has_focus(),
        error,
        supporting,
    };
    let border_slot = ui.painter().add(Shape::Noop);
    // The value goes in beside the node's rect, role and label, so assistive
    // technology reads the entry the box shows.
    response.widget_info(|| egui::WidgetInfo {
        current_text_value: Some(value.to_owned()),
        ..egui::WidgetInfo::labeled(egui::accesskit::Role::ComboBox, ui.is_enabled(), label)
    });
    if ui.is_rect_visible(rect) {
        let area = text_area(rect);
        let content = content_colour(ui, palette, rgb(palette.m3.on_surface));
        // The chevron keeps its own room, so a long entry is cut with an
        // ellipsis rather than run under it.
        let chevron = icon_galley(
            ui,
            Icon::ChevronDown,
            CHEVRON_SIZE,
            content_colour(ui, palette, rgb(palette.m3.on_surface_variant)),
        );
        let value_width = (area.width() - CHEVRON_SIZE - CHEVRON_GAP).max(0.0);
        let text = elided_galley(
            ui,
            value,
            egui::FontId::proportional(text_field::INPUT_SIZE),
            content,
            value_width,
        );
        ui.painter().with_clip_rect(area).galley(
            egui::pos2(area.left(), rect.center().y - text.size().y / 2.0),
            text,
            content,
        );
        ui.painter().galley(
            egui::pos2(
                rect.right() - text_field::PADDING - CHEVRON_SIZE,
                rect.center().y - chevron.size().y / 2.0,
            ),
            chevron,
            content_colour(ui, palette, rgb(palette.m3.on_surface_variant)),
        );
    }
    if ui.is_enabled() && !options.is_empty() {
        let chosen = egui::Popup::menu(&response)
            .id(id.with("popup"))
            // The menu is as wide as the field it belongs to, as Material's
            // exposed dropdown menu is, so the list reads as that field's.
            .width(rect.width())
            .frame(menu_frame(palette))
            .show(|ui| {
                // A list with more entries than the window has room for scrolls
                // inside the menu. Without the cap the rows past the eighth are
                // drawn below the bottom of the screen, where neither a click
                // nor the keyboard can reach them.
                let padding = SURFACE_PADDING * 2.0;
                let room = (ui.ctx().content_rect().height() - padding).max(ITEM_HEIGHT);
                let max_height = (ITEM_HEIGHT * VISIBLE_ROWS).min(room);
                egui::ScrollArea::vertical()
                    .id_salt(id.with("rows"))
                    .max_height(max_height)
                    .auto_shrink([false, true])
                    .show(ui, |ui| {
                        let mut chosen = None;
                        for (index, option) in options.iter().enumerate() {
                            let icon = (index == *selected).then_some(Icon::Check);
                            if menu_item(ui, palette, icon, option, None).clicked() {
                                chosen = Some(index);
                            }
                        }
                        chosen
                    })
                    .inner
            })
            .and_then(|inner| inner.inner);
        if let Some(index) = chosen {
            *selected = index;
            response.mark_changed();
        }
    }
    decorate(ui, palette, rect, border_slot, &look);
    response
}

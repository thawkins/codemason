//! Editable value lists: a chip input and an inline-edit list.
//!
//! [`chip_input`] is a text field that turns each entry into a removable
//! chip: Enter, a comma or leaving the field commits what was typed, each
//! chip has a remove button, and Backspace in the empty field removes the
//! last chip. It suits short values such as tags and site names.
//!
//! [`editable_list`] is a list whose rows are text fields, each with a
//! remove button, and a last row that adds an entry. It suits longer values
//! that are edited in place, such as search queries and source URLs.
//! [`editable_lines`] is the same list over text with one entry per line,
//! for a caller that stores the list that way.
//!
//! What is being typed, and the list [`editable_lines`] edits, are kept in
//! egui's memory under the caller's id, so the caller keeps only the values.
//!
//! Dependencies: `egui`, and this module's sibling chip, icon button and text
//! field components.

use egui::{Id, Key, Layout, Vec2};

use super::chip::{capped_width, chip_capped};
use super::icon_button::{IconButtonKind, icon_button_inline};
use super::text_field::outlined_text_field_with_id;
use crate::icons::Icon;
use crate::metrics::space;
use crate::palette::Palette;

/// The room a row's remove or add button takes beside its field, in points.
const ROW_BUTTON_WIDTH: f32 = 36.0;

/// The accessible name of the button that removes `value`.
#[must_use]
pub fn remove_label(value: &str) -> String {
    format!("Remove {value}")
}

/// The accessible name of the button beside an [`editable_list`]'s add
/// field: `"Add <label>"`, lowercased, so it is not the field's own name.
#[must_use]
pub fn add_button_label(label: &str) -> String {
    format!("Add {}", label.to_lowercase())
}

/// The accessible name of row `index` (from 0) of an [`editable_list`]
/// labelled `label`.
#[must_use]
pub fn row_label(label: &str, index: usize) -> String {
    format!("{label} {}", index + 1)
}

/// Add each comma-separated part of `text` to `values`, trimmed, skipping
/// blanks and values already there.
///
/// # Returns
/// Whether a value was added.
fn commit(values: &mut Vec<String>, text: &str) -> bool {
    let mut added = false;
    for part in text.split(',').map(str::trim).filter(|p| !p.is_empty()) {
        if !values.iter().any(|v| v == part) {
            values.push(part.to_string());
            added = true;
        }
    }
    added
}

/// The egui memory slot of what is being typed into the chip input `id`.
fn draft_id(id: Id) -> Id {
    id.with("draft")
}

/// Forget what was being typed into the chip input `id`, for a form that opens
/// again.
pub fn clear_draft(ctx: &egui::Context, id: Id) {
    ctx.data_mut(|d| d.remove::<String>(draft_id(id)));
}

/// Add what is being typed into the chip input `id` to `values`, for a form
/// that is accepted while the field still holds the keyboard.
pub fn commit_draft(ctx: &egui::Context, id: Id, values: &mut Vec<String>) {
    let draft = ctx.data_mut(|d| d.remove_temp::<String>(draft_id(id)));
    commit(values, &draft.unwrap_or_default());
}

/// Draw a chip input: the values as removable chips over a text field that
/// adds more (see the module docs).
///
/// # Arguments
///
/// * `ui` - the ui to draw in; the field fills its available width.
/// * `palette` - the colours.
/// * `id` - the field's id, unique among the fields drawn at once.
/// * `label` - the field's label, also its accessible name.
/// * `values` - the values, edited in place.
/// * `supporting` - optional supporting text under the field.
///
/// # Returns
///
/// Whether `values` changed this frame.
pub fn chip_input(
    ui: &mut egui::Ui,
    palette: &Palette,
    id: Id,
    label: &str,
    values: &mut Vec<String>,
    supporting: Option<&str>,
) -> bool {
    chip_input_checked(ui, palette, id, label, values, supporting, false)
}

/// [`chip_input`] whose field can be in the error state, for values that are
/// refused together, such as too many of them.
///
/// The arguments and the returned value are those of [`chip_input`], with:
///
/// * `error` - whether the field is in the error state; `supporting` then says
///   why.
pub fn chip_input_checked(
    ui: &mut egui::Ui,
    palette: &Palette,
    id: Id,
    label: &str,
    values: &mut Vec<String>,
    supporting: Option<&str>,
    error: bool,
) -> bool {
    let mut changed = false;
    if !values.is_empty() {
        let mut remove = None;
        // A chip and its remove button never pass the edge of the row.
        let widest = ui.available_width() - ROW_BUTTON_WIDTH;
        ui.horizontal_wrapped(|ui| {
            for (index, value) in values.iter().enumerate() {
                // A nested row does not wrap by itself: its width is known only
                // once it is drawn.
                let needed = capped_width(ui, value, widest) + ROW_BUTTON_WIDTH;
                if index > 0 && ui.available_size_before_wrap().x < needed {
                    ui.end_row();
                }
                // One height for all, or each is centred lower than the last.
                let size = Vec2::new(needed, super::chip::HEIGHT);
                ui.allocate_ui_with_layout(
                    size,
                    Layout::left_to_right(egui::Align::Center),
                    |ui| {
                        ui.spacing_mut().item_spacing.x = 0.0;
                        chip_capped(ui, palette, value, widest);
                        let name = remove_label(value);
                        let kind = IconButtonKind::Standard;
                        if icon_button_inline(ui, palette, kind, Icon::Cross, &name, None).clicked()
                        {
                            remove = Some(index);
                        }
                    },
                );
            }
        });
        if let Some(index) = remove {
            values.remove(index);
            changed = true;
        }
        // The field's label sits on its border, so it needs room above it.
        ui.add_space(space::SM);
    }
    let draft_id = draft_id(id);
    let mut draft: String = ui.data_mut(|d| d.get_temp(draft_id)).unwrap_or_default();
    let was_empty = draft.is_empty();
    let response =
        outlined_text_field_with_id(ui, palette, id, label, &mut draft, supporting, error);
    let enter = ui.input(|i| i.key_pressed(Key::Enter));
    if response.lost_focus() {
        // Enter, Tab or a click elsewhere: what was typed becomes chips, so a
        // value typed just before the dialog's own button is not lost.
        changed |= commit(values, &draft);
        draft.clear();
        if enter {
            response.request_focus();
        }
    } else if let Some((done, rest)) = draft.rsplit_once(',') {
        // A comma ends a value; the text after the last one is still being
        // typed.
        changed |= commit(values, done);
        draft = rest.trim_start().to_string();
    } else if was_empty
        && response.has_focus()
        && ui.input(|i| i.key_pressed(Key::Backspace))
        && values.pop().is_some()
    {
        changed = true;
    }
    ui.data_mut(|d| d.insert_temp(draft_id, draft));
    changed
}

/// Lay `field` out in a row beside one button of [`ROW_BUTTON_WIDTH`].
fn row<R>(
    ui: &mut egui::Ui,
    field: impl FnOnce(&mut egui::Ui) -> R,
    button: impl FnOnce(&mut egui::Ui) -> bool,
) -> (R, bool) {
    ui.horizontal(|ui| {
        let width = (ui.available_width() - ROW_BUTTON_WIDTH - space::XS).max(0.0);
        let inner = ui
            .allocate_ui_with_layout(
                Vec2::new(width, 0.0),
                Layout::top_down(egui::Align::Min),
                field,
            )
            .inner;
        // The button sits level with the field's box, not its supporting line.
        ui.add_space(space::XS);
        let pressed = ui
            .vertical(|ui| {
                ui.add_space(space::SM);
                button(ui)
            })
            .inner;
        (inner, pressed)
    })
    .inner
}

/// Draw an inline-edit list: one text field per value with a remove button,
/// and a last field that adds a value (see the module docs).
///
/// A row emptied and left is removed. The list scrolls past `max_height`,
/// so a long list does not push a dialog's buttons out of the window.
///
/// # Arguments
///
/// * `ui` - the ui to draw in; the rows fill its available width.
/// * `palette` - the colours.
/// * `id` - the list's id, unique among the widgets drawn at once.
/// * `label` - names the rows: row `n` is labelled `"<label> n"`.
/// * `add_label` - the add field's label, also its accessible name.
/// * `values` - the values, edited in place.
/// * `max_height` - the tallest the rows may be before they scroll.
///
/// # Returns
///
/// Whether `values` changed this frame.
pub fn editable_list(
    ui: &mut egui::Ui,
    palette: &Palette,
    id: Id,
    label: &str,
    add_label: &str,
    values: &mut Vec<String>,
    max_height: f32,
) -> bool {
    let mut changed = false;
    let mut remove = None;
    egui::ScrollArea::vertical()
        .id_salt(id.with("scroll"))
        .max_height(max_height)
        .auto_shrink([false, true])
        .show(ui, |ui| {
            for (index, value) in values.iter_mut().enumerate() {
                let name = row_label(label, index);
                let remove_name = remove_label(value);
                let (response, pressed) = row(
                    ui,
                    |ui| {
                        outlined_text_field_with_id(
                            ui,
                            palette,
                            id.with(index),
                            &name,
                            value,
                            None,
                            false,
                        )
                    },
                    |ui| {
                        let kind = IconButtonKind::Standard;
                        icon_button_inline(ui, palette, kind, Icon::Cross, &remove_name, None)
                            .clicked()
                    },
                );
                changed |= response.changed();
                if pressed || (response.lost_focus() && value.trim().is_empty()) {
                    remove = Some(index);
                }
            }
        });
    if let Some(index) = remove {
        values.remove(index);
        changed = true;
    }
    let draft_id = id.with("draft");
    let mut draft: String = ui.data_mut(|d| d.get_temp(draft_id)).unwrap_or_default();
    let (response, pressed) = row(
        ui,
        |ui| outlined_text_field_with_id(ui, palette, draft_id, add_label, &mut draft, None, false),
        |ui| {
            let kind = IconButtonKind::Standard;
            let name = add_button_label(label);
            icon_button_inline(ui, palette, kind, Icon::Add, &name, None).clicked()
        },
    );
    if (pressed || response.lost_focus()) && !draft.trim().is_empty() {
        values.push(draft.trim().to_string());
        draft.clear();
        changed = true;
        if ui.input(|i| i.key_pressed(Key::Enter)) {
            response.request_focus();
        }
    }
    ui.data_mut(|d| d.insert_temp(draft_id, draft));
    changed
}

/// The list [`editable_lines`] keeps between frames, and the text it last
/// wrote, so a change made to the text elsewhere is picked up.
#[derive(Debug, Clone, Default)]
struct LinesState {
    /// The rows, blank ones included while one is being edited.
    values: Vec<String>,
    /// The text these rows were last written as.
    text: String,
}

/// [`editable_list`] over `text` with one value per line.
///
/// The rows are kept in egui's memory between frames, so a row emptied while
/// it is being edited stays until it is left rather than vanishing as soon
/// as its line is blank. When `text` was changed elsewhere since the last
/// frame, the rows are read from it again.
///
/// # Arguments
///
/// As [`editable_list`], with `text` holding the values one per line.
///
/// # Returns
///
/// Whether `text` changed this frame.
pub fn editable_lines(
    ui: &mut egui::Ui,
    palette: &Palette,
    id: Id,
    label: &str,
    add_label: &str,
    text: &mut String,
    max_height: f32,
) -> bool {
    let state_id = id.with("lines");
    let mut state: LinesState = ui
        .data_mut(|d| d.get_temp(state_id))
        .filter(|s: &LinesState| s.text == *text)
        .unwrap_or_else(|| LinesState {
            values: text
                .lines()
                .map(str::trim)
                .filter(|l| !l.is_empty())
                .map(str::to_string)
                .collect(),
            text: text.clone(),
        });
    let changed = editable_list(
        ui,
        palette,
        id,
        label,
        add_label,
        &mut state.values,
        max_height,
    );
    if changed {
        *text = state
            .values
            .iter()
            .map(|v| v.trim())
            .filter(|v| !v.is_empty())
            .collect::<Vec<_>>()
            .join("\n");
        state.text = text.clone();
    }
    ui.data_mut(|d| d.insert_temp(state_id, state));
    changed
}

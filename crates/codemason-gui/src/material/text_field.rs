//! The Material Design 3 outlined text field, single line.
//!
//! [`outlined_text_field`] draws a 56-point field with a 1-point `outline`
//! border (2 points of `primary` while focused, `error` in the error state)
//! and a label. The label sits inside the field while it is empty and
//! unfocused, and moves into a gap in the top border otherwise
//! ([`label_floats`]). Optional supporting text goes under the field.
//! [`outlined_bound_field`] is the same field over an app-core
//! [`InputField`], so a dialog
//! bound to app-core state gets egui's own editing: a mouse-placed caret,
//! drag and double-click selection, and Ctrl+A/C/X/V.
//! [`outlined_value`] draws the same field read-only, for a value another
//! component edits and nothing types into; [`outlined_editable_value`] draws
//! it so a click reports which character it landed on, for a caller that moves
//! that field's caret. [`outlined_dense_field`] is the compact variant for a
//! short value in a dense row (a hex colour beside its swatch): one line of
//! monospace text in a [`DENSE_HEIGHT`] outline, its label carried only as the
//! accessible name. [`outlined_text_area`] is the multi-line field: a box of a
//! caller-chosen height whose text wraps and scrolls inside it, its label
//! always floating.
//!
//! [`outlined_revealable_secret_field_with_id`] is the masked field with an eye
//! at its trailing edge, so the reader can look at what they pasted and mask it
//! again; [`outlined_secret_field`] is the plain masked field, which a spec that
//! forbids showing a credential in clear text keeps.
//! [`outlined_revealable_editable_value`] is the same eye on a value the App
//! owns and the key router edits (a provider API key), where the caller masks
//! the text it passes in.
//!
//! Every editable field also answers a right-click with the Cut, Copy, Paste and
//! Select all menu (`editor_context_menu` for an egui editor, and
//! `value_context_menu` for a value the App owns), and keeps the selection the
//! click landed on so Copy and Cut act on it.
//!
//! Dependencies: `egui`, `codemason-app-core` (the bound field's buffer), and
//! this crate's palette, metrics, icons and dialogs' key queue.

use codemason_app_core::input_field::InputField;
use egui::{
    Color32, CornerRadius, Frame, Id, Rect, Response, Role, Sense, Shape, Stroke, StrokeKind,
    TextEdit, Vec2, WidgetInfo,
};

use super::icon_button::{DENSE_ICON_SIZE, DENSE_SIZE};
use super::{content_colour, icon_galley, paint_focus_ring, paint_state_layer, text_galley};
use crate::icons::Icon;
use crate::metrics::{radius, text_size};
use crate::palette::{Palette, rgb};
use crate::window_slot::window_slot;

/// Height of the field, in points.
pub const HEIGHT: f32 = 56.0;

/// Height of the dense field ([`outlined_dense_field`]), in points: as tall
/// as egui's own single-line field (a monospace line and 2 points above and
/// below), so a list of such rows keeps the pitch it had with plain fields.
pub const DENSE_HEIGHT: f32 = 20.0;

/// Horizontal padding inside the dense field, in points.
const DENSE_PADDING: f32 = 8.0;

/// Horizontal padding inside the field, in points.
pub(super) const PADDING: f32 = 16.0;

/// Size of the input text and of the resting label, in points.
const INPUT_SIZE: f32 = 16.0;

/// Size of the floating label and of the supporting text, in points.
const SMALL_SIZE: f32 = 12.0;

/// Space around the floating label in the border gap, in points.
const LABEL_GAP: f32 = 4.0;

/// Whether the label floats in the top border.
///
/// # Returns
///
/// `true` when the field has focus or holds text.
#[must_use]
pub const fn label_floats(focused: bool, empty: bool) -> bool {
    focused || !empty
}

/// The widget id of the editor inside the field labelled `label`.
///
/// # Returns
///
/// A window-wide id derived from the label, so a caller can focus the
/// field or read its `TextEdit` state; two fields shown at once need two
/// labels.
#[must_use]
pub fn field_id(label: &str) -> Id {
    Id::unique(("material_text_field", label))
}

/// Width of a text field's context menu, in points.
const FIELD_MENU_WIDTH: f32 = 180.0;

/// The egui memory slot of the id of the open text field context menu, one for each
/// window: each can have a menu open, and Escape is for that of its own window.
fn open_menu_id(ctx: &egui::Context) -> Id {
    window_slot(ctx, Id::unique("codemason_text_field_context_menu"))
}

/// The egui memory slot of an editor's state saved before a right-click.
fn right_press_state_id(editor: Id) -> Id {
    editor.with("right_press_state")
}

/// Save editor `id`'s state when a right-click lands inside `rect`, before the
/// editor draws and moves its cursor to the pointer.
///
/// egui's `TextEdit` moves its cursor on any button press, so a right-click on a
/// selection would drop it before the context menu could copy it; the state is
/// put back by [`editor_context_menu`] while the button is held.
///
/// # Arguments
///
/// * `ctx` - the frame's context.
/// * `id` - the editor's id.
/// * `rect` - the box the click has to land in.
fn save_state_before_right_press(ctx: &egui::Context, id: Id, rect: Rect) {
    let pressed_over = ctx.input(|input| {
        input.pointer.button_pressed(egui::PointerButton::Secondary)
            && input
                .pointer
                .interact_pos()
                .is_some_and(|pos| rect.contains(pos))
    });
    if pressed_over && let Some(state) = TextEdit::load_state(ctx, id) {
        ctx.data_mut(|data| data.insert_temp(right_press_state_id(id), state));
    }
}

/// Put back the state saved before a right-click while the button is held, and
/// forget it once the button is released.
///
/// # Arguments
///
/// * `ctx` - the frame's context.
/// * `id` - the editor's id.
fn restore_state_after_right_press(ctx: &egui::Context, id: Id) {
    let slot = right_press_state_id(id);
    let Some(saved) = ctx.data(|data| data.get_temp::<egui::text_edit::TextEditState>(slot)) else {
        return;
    };
    if !ctx.input(|input| input.pointer.button_down(egui::PointerButton::Secondary)) {
        ctx.data_mut(|data| data.remove::<egui::text_edit::TextEditState>(slot));
    }
    saved.store(ctx, id);
}

/// The selected character range `(start, end)` of editor `id`, when it has a
/// non-empty selection.
///
/// # Arguments
///
/// * `ctx` - the frame's context.
/// * `id` - the editor's id.
fn editor_selection_range(ctx: &egui::Context, id: Id) -> Option<(usize, usize)> {
    let range = TextEdit::load_state(ctx, id)?.cursor.char_range()?;
    let start = range.primary.index.0.min(range.secondary.index.0);
    let end = range.primary.index.0.max(range.secondary.index.0);
    (start < end).then_some((start, end))
}

/// Set editor `id`'s stored cursor to `range`, or collapse it at `at`.
///
/// # Arguments
///
/// * `ctx` - the frame's context.
/// * `id` - the editor's id.
/// * `range` - the character range to select, or `None` to collapse the caret.
/// * `at` - the character position to collapse the caret at when `range` is
///   `None`.
fn set_editor_range(ctx: &egui::Context, id: Id, range: Option<(usize, usize)>, at: usize) {
    let mut state = TextEdit::load_state(ctx, id).unwrap_or_default();
    let cursors = match range {
        Some((start, end)) => egui::text::CCursorRange::two(
            egui::text::CCursor::new(start),
            egui::text::CCursor::new(end),
        ),
        None => egui::text::CCursorRange::one(egui::text::CCursor::new(at)),
    };
    state.cursor.set_char_range(Some(cursors));
    state.store(ctx, id);
}

/// The characters `start..end` of `text`.
///
/// # Arguments
///
/// * `text` - the text to slice.
/// * `start` - first selected character.
/// * `end` - one past the last selected character.
fn char_slice(text: &str, start: usize, end: usize) -> String {
    text.chars()
        .skip(start)
        .take(end.saturating_sub(start))
        .collect()
}

/// Remove the characters `start..end` from `text`.
///
/// # Arguments
///
/// * `text` - the text to edit.
/// * `start` - first character to remove.
/// * `end` - one past the last character to remove.
fn remove_char_range(text: &mut String, start: usize, end: usize) {
    *text = text
        .chars()
        .enumerate()
        .filter(|(index, _)| *index < start || *index >= end)
        .map(|(_, c)| c)
        .collect();
}

/// Draw one enabled-or-disabled Material menu item and say whether it was
/// chosen.
///
/// # Arguments
///
/// * `ui` - the ui to draw the item in.
/// * `palette` - the colours.
/// * `icon` - an optional leading icon.
/// * `label` - the item's text, also its accessible name.
/// * `enabled` - whether the item can be chosen.
fn menu_option(
    ui: &mut egui::Ui,
    palette: &Palette,
    icon: Option<Icon>,
    label: &str,
    enabled: bool,
) -> bool {
    ui.add_enabled_ui(enabled, |ui| {
        crate::material::menu::menu_item(ui, palette, icon, label, None).clicked()
    })
    .inner
}

/// Give an editor the Cut / Copy / Paste / Select all context menu.
///
/// Right-clicking the field gives it the keyboard, as a click into it does. The
/// items act on this field: Cut and Copy take the editor's selection (disabled
/// while masked or with none), Paste asks the window for a paste chord so the
/// editor inserts the clipboard's text at its caret, and Select all selects the
/// field's text.
///
/// A menu opened while a dialog owns the keyboard is closed by
/// [`close_menu_on_escape`], which takes the Esc so the dialog behind the menu
/// stays open.
///
/// # Arguments
///
/// * `palette` - the colours.
/// * `response` - the editor's response.
/// * `id` - the editor's id, whose state holds its caret and selection.
/// * `text` - the text the editor shows; Cut modifies it.
/// * `masked` - whether the field masks its value, which refuses Cut and Copy.
///
/// # Returns
///
/// `true` when Cut removed text from `text`.
fn editor_context_menu(
    palette: &Palette,
    response: &Response,
    id: Id,
    text: &mut String,
    masked: bool,
) -> bool {
    restore_state_after_right_press(&response.ctx, id);
    let popup_id = egui::Popup::default_response_id(response);
    if response.secondary_clicked() {
        response.ctx.memory_mut(|memory| memory.request_focus(id));
        let slot = open_menu_id(&response.ctx);
        response
            .ctx
            .data_mut(|data| data.insert_temp(slot, popup_id));
    }
    let mut cut = false;
    // INTENTIONAL: the popup's shown/closed value is UI state; each item acts when chosen.
    let _ = egui::Popup::context_menu(response)
        .frame(crate::material::menu::menu_frame(palette))
        .width(FIELD_MENU_WIDTH)
        .show(|ui| {
            ui.spacing_mut().item_spacing.y = 0.0;
            let selection = if masked {
                None
            } else {
                editor_selection_range(ui.ctx(), id)
            };
            let has_selection = selection.is_some();
            if menu_option(ui, palette, Some(Icon::Cut), "Cut", has_selection) {
                if let Some((start, end)) = selection {
                    ui.ctx().copy_text(char_slice(text, start, end));
                    remove_char_range(text, start, end);
                    set_editor_range(ui.ctx(), id, None, start);
                    ui.memory_mut(|memory| memory.request_focus(id));
                    cut = true;
                }
                ui.close();
            }
            if menu_option(ui, palette, Some(Icon::Copy), "Copy", has_selection) {
                if let Some((start, end)) = selection {
                    ui.ctx().copy_text(char_slice(text, start, end));
                    ui.memory_mut(|memory| memory.request_focus(id));
                }
                ui.close();
            }
            if menu_option(ui, palette, Some(Icon::Paste), "Paste", true) {
                ui.memory_mut(|memory| memory.request_focus(id));
                ui.ctx()
                    .send_viewport_cmd(egui::ViewportCommand::RequestPaste);
                ui.close();
            }
            if menu_option(ui, palette, None, "Select all", !text.is_empty()) {
                let end = text.chars().count();
                set_editor_range(ui.ctx(), id, Some((0, end)), end);
                ui.memory_mut(|memory| memory.request_focus(id));
                ui.close();
            }
        });
    cut
}

/// Close the open text field context menu when Esc is pressed, taking the Esc so
/// the dialog behind the menu stays open.
///
/// # Arguments
///
/// * `ctx` - the frame's context, before the key router reads input.
///
/// # Returns
///
/// `true` when an open menu took the Esc.
pub(crate) fn close_menu_on_escape(ctx: &egui::Context) -> bool {
    let slot = open_menu_id(ctx);
    let Some(popup_id) = ctx.data(|data| data.get_temp::<Id>(slot)) else {
        return false;
    };
    if !egui::Popup::is_id_open(ctx, popup_id) {
        return false;
    }
    if !ctx.input(|input| input.key_pressed(egui::Key::Escape)) {
        return false;
    }
    egui::Popup::close_id(ctx, popup_id);
    ctx.input_mut(|input| {
        input.events.retain(|event| {
            !matches!(
                event,
                egui::Event::Key {
                    key: egui::Key::Escape,
                    pressed: true,
                    ..
                }
            )
        });
    });
    true
}

/// Give an App-edited value field the Cut / Copy / Paste context menu.
///
/// The value's owner is the App, so Cut and Copy send it the Ctrl chords its
/// `InputField` handles, and Paste asks the window for a paste (which the
/// dialog's prepare step hands to the App, or which the key router delivers as
/// characters).
///
/// # Arguments
///
/// * `ui` - the ui the field was drawn in.
/// * `palette` - the colours.
/// * `response` - the field's response.
/// * `label` - the field's label, which names its menu.
/// * `cursor` - the field's caret and selection, as the caller reports them.
fn value_context_menu(
    ui: &egui::Ui,
    palette: &Palette,
    response: &Response,
    label: &str,
    cursor: Option<ValueCursor>,
) {
    let popup_id = Id::unique(("material_value_field_menu", label));
    if response.secondary_clicked() {
        let slot = open_menu_id(ui.ctx());
        ui.ctx().data_mut(|data| data.insert_temp(slot, popup_id));
    }
    let has_selection = cursor.and_then(|cursor| cursor.selection).is_some();
    // INTENTIONAL: the popup's shown/closed value is UI state; each item acts when chosen.
    let _ = egui::Popup::context_menu(response)
        .id(popup_id)
        .frame(crate::material::menu::menu_frame(palette))
        .width(FIELD_MENU_WIDTH)
        .show(|ui| {
            ui.spacing_mut().item_spacing.y = 0.0;
            if menu_option(ui, palette, Some(Icon::Cut), "Cut", has_selection) {
                crate::dialogs::send_key(ui.ctx(), ctrl_chord('x'));
                ui.close();
            }
            if menu_option(ui, palette, Some(Icon::Copy), "Copy", has_selection) {
                crate::dialogs::send_key(ui.ctx(), ctrl_chord('c'));
                ui.close();
            }
            if menu_option(ui, palette, Some(Icon::Paste), "Paste", true) {
                ui.ctx()
                    .send_viewport_cmd(egui::ViewportCommand::RequestPaste);
                ui.close();
            }
        });
}

/// The TUI key press for Ctrl+`c`.
///
/// # Arguments
///
/// * `c` - the character key the chord carries.
fn ctrl_chord(c: char) -> codemason_app_core::input_event::KeyInput {
    use codemason_app_core::input_event::{Key, KeyInput, Modifiers};
    KeyInput {
        key: Key::Char(c),
        mods: Modifiers::CTRL,
    }
}

/// Draw an outlined text field.
///
/// # Arguments
///
/// * `ui` - the ui to draw in; the field fills its available width. The
///   floating label's border gap is filled with `ui`'s `panel_fill`, so a
///   field on another surface sets that to the surface's colour.
/// * `palette` - the colours.
/// * `label` - the field's label, also its accessible name.
/// * `text` - the text being edited.
/// * `supporting` - optional supporting (or error) text under the field.
/// * `error` - whether the field is in the error state.
///
/// # Returns
///
/// The response of the text edit inside the field ([`field_id`]):
/// `changed()` when the text changed, `has_focus()` while it is being
/// edited.
pub fn outlined_text_field(
    ui: &mut egui::Ui,
    palette: &Palette,
    label: &str,
    text: &mut String,
    supporting: Option<&str>,
    error: bool,
) -> Response {
    field(
        ui,
        palette,
        field_id(label),
        label,
        text,
        false,
        None,
        supporting,
        error,
    )
}

/// [`outlined_text_field`] at a caller-chosen editor id.
///
/// [`field_id`] derives the editor's id from its label, so two fields shown at
/// once need two labels. A caller that draws several fields carrying the same
/// label at the same time (one answer field per pending question, say) passes a
/// per-instance id instead, so each keeps its own editor, cursor and focus.
///
/// # Arguments
///
/// * `ui` - the ui to draw in; the field fills its available width.
/// * `palette` - the colours.
/// * `id` - the editor's id, unique among the fields drawn at once.
/// * `label` - the field's label, also its accessible name.
/// * `text` - the text being edited.
/// * `supporting` - optional supporting (or error) text under the field.
/// * `error` - whether the field is in the error state.
///
/// # Returns
///
/// The response of the text edit inside the field (`id`).
pub fn outlined_text_field_with_id(
    ui: &mut egui::Ui,
    palette: &Palette,
    id: Id,
    label: &str,
    text: &mut String,
    supporting: Option<&str>,
    error: bool,
) -> Response {
    field(ui, palette, id, label, text, false, None, supporting, error)
}

/// [`outlined_text_field_with_id`] that takes no more than `char_limit`
/// characters.
///
/// # Arguments
///
/// * `ui` - the ui to draw in; the field fills its available width.
/// * `palette` - the colours.
/// * `id` - the editor's id, unique among the fields drawn at once.
/// * `label` - the field's label, also its accessible name.
/// * `text` - the text being edited.
/// * `supporting` - optional supporting (or error) text under the field.
/// * `char_limit` - the most characters the field may hold.
///
/// # Returns
///
/// The response of the text edit inside the field (`id`).
pub fn outlined_text_field_limited(
    ui: &mut egui::Ui,
    palette: &Palette,
    id: Id,
    label: &str,
    text: &mut String,
    supporting: Option<&str>,
    char_limit: usize,
) -> Response {
    let limit = Some(char_limit);
    field_with_placeholder(
        ui, palette, id, label, text, false, None, supporting, false, None, limit,
    )
}

/// [`outlined_text_field_with_id`] with placeholder text: what the field
/// means when left blank (R-36), drawn in the empty editor while it has the
/// focus.
///
/// # Arguments
///
/// * `ui` - the ui to draw in; the field fills its available width.
/// * `palette` - the colours.
/// * `id` - the editor's id.
/// * `label` - the field's label, also its accessible name.
/// * `text` - the text being edited.
/// * `placeholder` - the text shown while the field is empty and focused.
/// * `supporting` - optional supporting (or error) text under the field.
/// * `error` - whether the field is in the error state.
///
/// # Returns
///
/// The response of the text edit inside the field.
#[allow(clippy::too_many_arguments)]
pub fn outlined_text_field_placeholder(
    ui: &mut egui::Ui,
    palette: &Palette,
    id: Id,
    label: &str,
    text: &mut String,
    placeholder: &str,
    supporting: Option<&str>,
    error: bool,
) -> Response {
    field_with_placeholder(
        ui,
        palette,
        id,
        label,
        text,
        false,
        None,
        supporting,
        error,
        Some(placeholder),
        None,
    )
}

/// [`outlined_text_field`] for a field whose text is a secret: the editor
/// masks what is typed and what it holds, and refuses to copy it
/// (`egui`'s password mode), while the field keeps the same look and the
/// same [`field_id`].
///
/// # Arguments
///
/// * `ui` - the ui to draw in; the field fills its available width.
/// * `palette` - the colours.
/// * `label` - the field's label, also its accessible name.
/// * `text` - the text being edited.
/// * `supporting` - optional supporting (or error) text under the field.
/// * `error` - whether the field is in the error state.
///
/// # Returns
///
/// The response of the text edit inside the field ([`field_id`]).
pub fn outlined_secret_field(
    ui: &mut egui::Ui,
    palette: &Palette,
    label: &str,
    text: &mut String,
    supporting: Option<&str>,
    error: bool,
) -> Response {
    field(
        ui,
        palette,
        field_id(label),
        label,
        text,
        true,
        None,
        supporting,
        error,
    )
}

/// [`outlined_secret_field`] at a caller-chosen editor id, for several masked
/// fields drawn at once; see [`outlined_text_field_with_id`].
///
/// # Arguments
///
/// * `ui` - the ui to draw in; the field fills its available width.
/// * `palette` - the colours.
/// * `id` - the editor's id, unique among the fields drawn at once.
/// * `label` - the field's label, also its accessible name.
/// * `text` - the text being edited.
/// * `supporting` - optional supporting (or error) text under the field.
/// * `error` - whether the field is in the error state.
///
/// # Returns
///
/// The response of the text edit inside the field (`id`).
pub fn outlined_secret_field_with_id(
    ui: &mut egui::Ui,
    palette: &Palette,
    id: Id,
    label: &str,
    text: &mut String,
    supporting: Option<&str>,
    error: bool,
) -> Response {
    field(ui, palette, id, label, text, true, None, supporting, error)
}

/// [`outlined_secret_field_with_id`] with an eye at the field's trailing edge
/// that unmasks what it holds, and masks it again on a second press, so a key
/// pasted from a password manager can be checked against what the engine needs.
///
/// The toggle is drawn inside the field's own `rect` rather than allocated
/// after it, so the field keeps its full width in the layout and a click on the
/// eye never moves the caret. Its accessible name names the field it belongs to
/// (`Show Tavily API key`), because a dialog may hold several masked fields at
/// once.
///
/// # Arguments
///
/// * `ui` - the ui to draw in; the field fills its available width.
/// * `palette` - the colours.
/// * `id` - the editor's id, unique among the fields drawn at once.
/// * `label` - the field's label, also its accessible name.
/// * `text` - the text being edited.
/// * `supporting` - optional supporting (or error) text under the field.
/// * `error` - whether the field is in the error state.
/// * `revealed` - whether the value is drawn in clear text; a press on the eye
///   flips it, and the caller keeps it (egui memory, not app state).
///
/// # Returns
///
/// The response of the text edit inside the field (`id`).
pub fn outlined_revealable_secret_field_with_id(
    ui: &mut egui::Ui,
    palette: &Palette,
    id: Id,
    label: &str,
    text: &mut String,
    supporting: Option<&str>,
    error: bool,
    revealed: &mut bool,
) -> Response {
    field(
        ui,
        palette,
        id,
        label,
        text,
        true,
        Some(revealed),
        supporting,
        error,
    )
}

/// The accessible name (and hover text) of the reveal toggle beside the masked
/// field labelled `label`, while the value is masked.
///
/// # Arguments
///
/// * `label` - the field's label.
///
/// # Returns
///
/// The toggle's name.
#[must_use]
pub fn show_secret_label(label: &str) -> String {
    format!("Show {label}")
}

/// The accessible name (and hover text) of the reveal toggle beside the field
/// labelled `label`, while the value is shown in clear text.
///
/// # Arguments
///
/// * `label` - the field's label.
///
/// # Returns
///
/// The toggle's name.
#[must_use]
pub fn hide_secret_label(label: &str) -> String {
    format!("Hide {label}")
}

/// Draw an outlined multi-line text area (`height` points tall) with a label
/// that always floats in a gap in its top border, as a multi-line Material
/// field's does.
///
/// The text wraps to the area's width and scrolls inside it once it is longer
/// than the box, so a long value stays in a dialog of a bounded height. The
/// editor is egui's own, so a click places the caret, drag and double-click
/// select, and `Ctrl+A` / `Ctrl+C` / `Ctrl+X` / `Ctrl+V` and the arrow keys
/// work as in any other text field. A click on the area's padding edits it
/// too.
///
/// # Arguments
///
/// * `ui` - the ui to draw in; the area fills its available width. As with
///   [`outlined_text_field`], the floating label's border gap is filled with
///   `ui`'s `panel_fill`, so a field on another surface sets that to the
///   surface's colour.
/// * `palette` - the colours.
/// * `id` - the editor's id, unique among the fields drawn at once.
/// * `label` - the area's label, also its accessible name.
/// * `text` - the text being edited.
/// * `height` - the area's height in points, its border included.
/// * `supporting` - optional supporting (or error) text under the area.
/// * `error` - whether the area is in the error state.
///
/// # Returns
///
/// The response of the text edit inside the area (`id`): `changed()` when the
/// text changed, `has_focus()` while it is being edited.
pub fn outlined_text_area(
    ui: &mut egui::Ui,
    palette: &Palette,
    id: Id,
    label: &str,
    text: &mut String,
    height: f32,
    supporting: Option<&str>,
    error: bool,
) -> Response {
    let m3 = &palette.m3;
    let width = ui.available_width();
    // The whole area takes clicks, as the single-line field's box does, so a
    // click on its padding edits it too rather than doing nothing.
    let (rect, area) = ui.allocate_exact_size(Vec2::new(width, height), Sense::CLICK);
    // The border is drawn once the edit's focus is known; reserve its place
    // under the edit now.
    let border_slot = ui.painter().add(Shape::Noop);
    let line = line_height(ui);
    let input = area_rect(rect, line);
    // The editor covers the area, so that a click below the text still places
    // the caret, and no more than it, so that a short text does not scroll.
    let rows = (input.height() / line + 0.01).floor().max(1.0) as usize;
    let on_surface = content_colour(ui, palette, rgb(m3.on_surface));
    save_state_before_right_press(ui.ctx(), id, input);
    let response = ui
        .scope_builder(egui::UiBuilder::new().max_rect(input), |ui| {
            // The area is a fixed box: past its height the text scrolls
            // rather than growing the dialog, so the buttons stay in view.
            egui::ScrollArea::vertical()
                .id_salt(id.with("scroll"))
                .max_height(input.height())
                .show(ui, |ui| {
                    let edit = ui.add(
                        TextEdit::multiline(text)
                            .id(id)
                            .frame(Frame::NONE)
                            .font(egui::FontId::proportional(INPUT_SIZE))
                            .text_color(on_surface)
                            .desired_width(ui.available_width())
                            .desired_rows(rows),
                    );
                    editor_context_menu(palette, &edit, id, text, false);
                    edit
                })
                .inner
        })
        .inner;
    if area.clicked() {
        ui.memory_mut(|m| m.request_focus(response.id));
    }
    area.on_hover_cursor(egui::CursorIcon::Text);
    // The scope laid its editor out inside `rect` and, as every scope does,
    // moved the cursor to that editor's own bottom - which is inside the
    // border, so whatever is drawn next would be laid over the area. Claiming
    // the area's own box puts the cursor under it again.
    ui.allocate_rect(rect, Sense::hover());
    ui.ctx()
        .accesskit_node_builder(response.id, |node| node.set_label(label));
    // A multi-line field's label always floats: the text starts below it, so
    // the resting position would sit on top of the first line.
    let look = Look {
        label,
        empty: false,
        focused: response.has_focus(),
        error,
        supporting,
    };
    decorate(ui, palette, rect, border_slot, &look);
    response
}

/// Draw an outlined field bound to an app-core [`InputField`], so egui's own
/// editor does the editing: a click or drag places the caret and selects,
/// a double click selects a word, and `Ctrl+A` / `Ctrl+C` / `Ctrl+X` /
/// `Ctrl+V` (or the platform's own chords) act on the field.
///
/// The buffer is app-core's, so the dialog keeps one copy of the text and the
/// App's key handling sees the same value. On return the field's text, caret
/// and selection are written back into `field`, so a caller never has to
/// mirror egui's editor state; a field nothing typed into is left exactly as
/// it was.
///
/// [`outlined_value`] stays for a value no one edits (a chosen backend or
/// model label), and for text the App edits through its own key handler.
///
/// # Arguments
///
/// * `ui` - the ui to draw in; the field fills its available width.
/// * `palette` - the colours.
/// * `label` - the field's label, also its accessible name.
/// * `field` - the buffer being edited, and the caret and selection to keep.
/// * `supporting` - optional supporting (or error) text under the field.
/// * `error` - whether the field is in the error state.
/// * `char_limit` - the most characters the field may hold; `0` for no limit.
///
/// # Returns
///
/// The field's response ([`field_id`]): `has_focus()` while it is being
/// edited, `changed()` when this frame's edit changed the text.
pub fn outlined_bound_field(
    ui: &mut egui::Ui,
    palette: &Palette,
    label: &str,
    field: &mut InputField,
    supporting: Option<&str>,
    error: bool,
    char_limit: usize,
) -> Response {
    outlined_bound_field_with_id(
        ui,
        palette,
        field_id(label),
        label,
        field,
        supporting,
        error,
        char_limit,
    )
}

/// [`outlined_bound_field`] at a caller-chosen editor id, for two dialogs
/// whose fields share a label: the id keys egui's editor state (caret and
/// undo history), so a shared one lets `Ctrl+Z` in one dialog restore text
/// typed in the other (audit GU-15).
///
/// # Arguments
///
/// * `ui` - the ui to draw in; the field fills its available width.
/// * `palette` - the colours.
/// * `id` - the editor's id, unique to this field.
/// * `label` - the field's label, also its accessible name.
/// * `field` - the buffer being edited, and the caret and selection to keep.
/// * `supporting` - optional supporting (or error) text under the field.
/// * `error` - whether the field is in the error state.
/// * `char_limit` - the most characters the field may hold; `0` for no limit.
///
/// # Returns
///
/// The field's response (`id`).
#[allow(clippy::too_many_arguments)]
pub fn outlined_bound_field_with_id(
    ui: &mut egui::Ui,
    palette: &Palette,
    id: Id,
    label: &str,
    field: &mut InputField,
    supporting: Option<&str>,
    error: bool,
    char_limit: usize,
) -> Response {
    let mut text = field.text().to_string();
    let mut state = FieldSelection {
        anchor: field.selection_anchor().unwrap_or(field.cursor()),
        cursor: field.cursor(),
    };
    let response = bound_text(
        ui, palette, id, label, &mut text, &mut state, supporting, error, char_limit,
    );
    if text != field.text() {
        field.set_text(text, state.cursor);
    }
    if response.has_focus() {
        field.set_selection(state.anchor, state.cursor);
    }
    response
}

/// Whether a bound field's editor should decide which field its dialog has
/// active, given whether the App already holds that field active.
///
/// Two things move a dialog's active field. A click into an editor makes `egui`
/// give it the keyboard, so the editor leads; the App's own `Tab`/`Shift+Tab`
/// (and `Up`/`Down` where a dialog uses them) make the App lead. Only a *gain*
/// of the keyboard is evidence of the first: an editor that merely still holds
/// the keyboard it was given says nothing about where the reader wants to be
/// now, and letting it speak would undo the App's move - the assignment would
/// write the old field back, leaving typing and paste in the field the reader
/// navigated away from. So a dialog takes the active field only from a gained
/// editor, and an editor that still holds the keyboard while the App's active
/// field is elsewhere is asked to surrender it.
///
/// # Arguments
///
/// * `editor` - a bound field's response.
/// * `is_app_active` - whether the App already holds this field active.
///
/// # Returns
///
/// `true` when this editor's field should become the dialog's active field.
#[must_use]
pub fn focus_led_by(editor: &Response, is_app_active: bool) -> bool {
    if editor.gained_focus() {
        return true;
    }
    if editor.has_focus() && !is_app_active {
        editor.surrender_focus();
    }
    false
}

/// A text field's caret and selection anchor, in characters.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
struct FieldSelection {
    anchor: usize,
    cursor: usize,
}

/// Draw the outlined field over `text` and write the editor's caret and
/// selection back into `state`.
fn bound_text(
    ui: &mut egui::Ui,
    palette: &Palette,
    id: Id,
    label: &str,
    text: &mut String,
    state: &mut FieldSelection,
    supporting: Option<&str>,
    error: bool,
    char_limit: usize,
) -> Response {
    let m3 = &palette.m3;
    let width = ui.available_width();
    let (rect, area) = ui.allocate_exact_size(Vec2::new(width, HEIGHT), Sense::CLICK);
    let border_slot = ui.painter().add(Shape::Noop);
    let input = input_rect(rect);
    let on_surface = content_colour(ui, palette, rgb(m3.on_surface));
    let mut edit = TextEdit::singleline(&mut *text)
        .id(id)
        .frame(Frame::NONE)
        .font(egui::FontId::proportional(INPUT_SIZE))
        .text_color(on_surface)
        .align(egui::Align2::LEFT_CENTER)
        .desired_width(input.width());
    if char_limit > 0 {
        edit = edit.char_limit(char_limit);
    }
    // The editor's stored caret is only the truth while the editor holds the
    // focus. Otherwise the binding owns it - the App's arrow keys, a `/loop`
    // field reset, a rename dialog reopened with its name selected all move it -
    // so the stored caret is synchronised from the binding. A field's editor id
    // is derived from its label and therefore outlives the dialog that drew it,
    // so seeding a fresh state on the first draw is not enough: a later visit
    // would restore the caret the last one left behind, and a click on the
    // field's padding (which focuses it without placing a caret) would then read
    // that stale selection back into the binding.
    seed_editor_caret(ui.ctx(), id, state);
    save_state_before_right_press(ui.ctx(), id, input);
    let response = ui.place(input, edit);
    let cut = editor_context_menu(palette, &response, id, text, false);
    if cut && let Some((anchor, cursor)) = editor_selection(ui.ctx(), id) {
        state.anchor = anchor;
        state.cursor = cursor;
    }
    if area.clicked() {
        ui.memory_mut(|m| m.request_focus(response.id));
    }
    area.on_hover_cursor(egui::CursorIcon::Text);
    ui.ctx()
        .accesskit_node_builder(response.id, |node| node.set_label(label));
    // Only the focused editor owns the caret and selection. While it is not
    // being edited, typing reaches the App through the key router, so the
    // caller's caret is the truth and the editor's own (which stays where it
    // was seeded) must not overwrite it.
    if response.has_focus()
        && let Some((anchor, cursor)) = editor_selection(ui.ctx(), response.id)
    {
        state.anchor = anchor;
        state.cursor = cursor;
    }
    // The editor stores its own caret at the end of its draw, even while it is
    // not being edited, so the seeding above is undone by the very frame it is
    // meant for. Seed it again afterwards for an unfocused field, so the state a
    // later visit loads - and a padding click that focuses without placing a
    // caret - is the binding's, never the caret left behind by the last visit.
    if !response.has_focus() {
        seed_editor_caret(ui.ctx(), response.id, state);
    }
    let look = Look {
        label,
        empty: text.is_empty(),
        focused: response.has_focus(),
        error,
        supporting,
    };
    decorate(ui, palette, rect, border_slot, &look);
    record_bound_geometry(ui, label, rect, text, on_surface);
    response
}

/// Draw a dense outlined field over `text`: [`DENSE_HEIGHT`] points high and
/// `width` wide, one line of monospace text, with the outline of the full
/// field (`outline`, 2 points of `primary` while focused, `error` in the
/// error state) and no visible label.
///
/// For a short value in a row that already names it, where the 56-point
/// field's floating label would only repeat the row's own text.
///
/// # Arguments
///
/// * `ui` - the ui to draw in.
/// * `palette` - the colours.
/// * `id` - the editor's widget id; it keeps the editor's state across
///   frames.
/// * `label` - the field's accessible name.
/// * `text` - the text being edited.
/// * `width` - the field's width, in points.
/// * `error` - whether the field is in the error state.
///
/// # Returns
///
/// The editor's response: `changed()` when this frame's edit changed the
/// text, `has_focus()` while it is being edited.
pub fn outlined_dense_field(
    ui: &mut egui::Ui,
    palette: &Palette,
    id: Id,
    label: &str,
    text: &mut String,
    width: f32,
    error: bool,
) -> Response {
    let m3 = &palette.m3;
    let (rect, area) = ui.allocate_exact_size(Vec2::new(width, DENSE_HEIGHT), Sense::CLICK);
    let border_slot = ui.painter().add(Shape::Noop);
    let font = egui::TextStyle::Monospace.resolve(ui.style());
    let input = Rect::from_center_size(
        rect.center(),
        Vec2::new(
            DENSE_PADDING.mul_add(-2.0, rect.width()).max(0.0),
            DENSE_HEIGHT,
        ),
    );
    let on_surface = content_colour(ui, palette, rgb(m3.on_surface));
    let edit = TextEdit::singleline(text)
        .id(id)
        .frame(Frame::NONE)
        .font(font)
        .text_color(on_surface)
        .align(egui::Align2::LEFT_CENTER)
        .desired_width(input.width());
    save_state_before_right_press(ui.ctx(), id, input);
    let response = ui.place(input, edit);
    editor_context_menu(palette, &response, id, text, false);
    if area.clicked() {
        ui.memory_mut(|m| m.request_focus(response.id));
    }
    area.on_hover_cursor(egui::CursorIcon::Text);
    ui.ctx()
        .accesskit_node_builder(response.id, |node| node.set_label(label));
    let focused = response.has_focus();
    let accent = if error {
        rgb(m3.error)
    } else if focused {
        rgb(m3.primary)
    } else {
        rgb(m3.outline)
    };
    ui.painter().set(
        border_slot,
        Shape::rect_stroke(
            rect,
            CornerRadius::same(radius::XS),
            Stroke::new(
                if focused { 2.0 } else { 1.0 },
                content_colour(ui, palette, accent),
            ),
            StrokeKind::Inside,
        ),
    );
    response
}

/// Record where a bound field's characters sit, for the next frame's presses.
///
/// The frame's keys are routed *before* the dialog is drawn, so a press and the
/// typing beside it in one frame cannot be ordered by the editor: the press is
/// resolved against the box recorded here last frame
/// ([`crate::dialogs::prepare`] and [`value_presses`]). Recording it is what
/// lets the App move its own caret first, and the editor then seed itself from
/// it when it draws.
///
/// The stops are laid out exactly as the editor shows the text - the same font -
/// so a press reports a character of the value the App holds.
///
/// # Arguments
///
/// * `ui` - the ui the field was drawn in.
/// * `label` - the field's label, which names the value the caller edits.
/// * `rect` - the field's box.
/// * `text` - the text the field shows.
/// * `colour` - the colour the editor draws the text in, which is what makes the
///   caret stops the ones the editor itself laid out.
fn record_bound_geometry(ui: &egui::Ui, label: &str, rect: Rect, text: &str, colour: Color32) {
    let input = input_rect(rect);
    let chars = text.chars().count();
    let mut caret_xs = Vec::with_capacity(chars + 1);
    if text.is_empty() {
        caret_xs.push(input.left());
    } else {
        let galley = text_galley(ui, text, egui::FontId::proportional(INPUT_SIZE), colour);
        for at in 0..=chars {
            caret_xs
                .push(galley.pos_from_cursor(egui::text::CCursor::new(at)).left() + input.left());
        }
    }
    record_geometry(ui, label, rect, caret_xs, false);
}

/// Store `state` as editor `id`'s caret and selection, keeping the rest of its
/// stored state (scroll, undoer).
///
/// This is only for an editor that does not hold the focus: while it does, the
/// editor is the truth and the binding follows it.
///
/// # Arguments
///
/// * `ctx` - the frame's context, where the editor's state is kept.
/// * `id` - the editor's id.
/// * `state` - the caret and selection the field's binding holds.
fn seed_editor_caret(ctx: &egui::Context, id: Id, state: &FieldSelection) {
    if ctx.memory(|m| m.focused()) == Some(id) {
        return;
    }
    let mut editor = TextEdit::load_state(ctx, id).unwrap_or_default();
    editor
        .cursor
        .set_char_range(Some(egui::text::CCursorRange::two(
            egui::text::CCursor::new(state.anchor),
            egui::text::CCursor::new(state.cursor),
        )));
    editor.store(ctx, id);
}

/// The selection an editor with id `id` holds, as `(anchor, caret)`
/// character positions, or `None` before it has been drawn once.
fn editor_selection(ctx: &egui::Context, id: Id) -> Option<(usize, usize)> {
    egui::TextEdit::load_state(ctx, id)
        .and_then(|state| state.cursor.char_range())
        .map(|range| (range.secondary.index.0, range.primary.index.0))
}

/// Draw the outlined field, masking its text when `password` is set and drawing
/// a reveal toggle at its trailing edge when `reveal` is given.
///
/// `reveal` holds the caller's own flag: the value is masked while it is
/// `false`, and a press on the toggle flips it, so the next frame draws the
/// text in clear. A `reveal` of `Some` reserves the toggle's width out of the
/// edit, which is why it has to be known here rather than drawn afterwards.
fn field(
    ui: &mut egui::Ui,
    palette: &Palette,
    id: Id,
    label: &str,
    text: &mut String,
    password: bool,
    reveal: Option<&mut bool>,
    supporting: Option<&str>,
    error: bool,
) -> Response {
    field_with_placeholder(
        ui, palette, id, label, text, password, reveal, supporting, error, None, None,
    )
}

/// [`field`] with an optional limit in characters, and placeholder text, drawn in
/// the empty editor while it has the focus (M3: the label sits in the box while
/// the field is empty and idle, so a placeholder there would be drawn over it).
#[allow(clippy::too_many_arguments)]
fn field_with_placeholder(
    ui: &mut egui::Ui,
    palette: &Palette,
    id: Id,
    label: &str,
    text: &mut String,
    password: bool,
    reveal: Option<&mut bool>,
    supporting: Option<&str>,
    error: bool,
    placeholder: Option<&str>,
    char_limit: Option<usize>,
) -> Response {
    let m3 = &palette.m3;
    let focused = ui.memory(|m| m.has_focus(id));
    let width = ui.available_width();
    // The whole field takes clicks (not keyboard focus: Tab goes straight to
    // the editor), so a click on its padding edits it too.
    let (rect, field) = ui.allocate_exact_size(Vec2::new(width, HEIGHT), Sense::CLICK);
    // The border is drawn once the edit's focus is known; reserve its place
    // under the edit now.
    let border_slot = ui.painter().add(Shape::Noop);
    let input = input_rect(rect);
    // A revealed value is a value in clear text: the mask is off and so is the
    // editor's password mode, which is what a reader's screen reader reports.
    let revealed = reveal.as_deref().copied().unwrap_or(false);
    let edit_area = if reveal.is_some() {
        let right = (input.right() - DENSE_SIZE).max(input.left());
        Rect::from_min_max(input.min, egui::pos2(right, input.max.y))
    } else {
        input
    };
    let on_surface = content_colour(ui, palette, rgb(m3.on_surface));
    let mut edit = TextEdit::singleline(text)
        .id(id)
        .frame(Frame::NONE)
        .font(egui::FontId::proportional(INPUT_SIZE))
        .password(password && !revealed)
        .text_color(on_surface)
        .align(egui::Align2::LEFT_CENTER)
        .desired_width(edit_area.width());
    if focused && let Some(placeholder) = placeholder {
        edit = edit.hint_text(egui::RichText::new(placeholder).color(rgb(m3.on_surface_variant)));
    }
    if let Some(limit) = char_limit {
        edit = edit.char_limit(limit);
    }
    save_state_before_right_press(ui.ctx(), id, edit_area);
    let response = ui.place(edit_area, edit);
    editor_context_menu(palette, &response, id, text, password && !revealed);
    if field.clicked() {
        ui.memory_mut(|m| m.request_focus(response.id));
    }
    field.on_hover_cursor(egui::CursorIcon::Text);
    ui.ctx()
        .accesskit_node_builder(response.id, |node| node.set_label(label));
    let look = Look {
        label,
        empty: text.is_empty(),
        focused: response.has_focus(),
        error,
        supporting,
    };
    decorate(ui, palette, rect, border_slot, &look);
    if let Some(flag) = reveal {
        if reveal_toggle(ui, palette, rect, id.with("reveal"), label, revealed).clicked() {
            *flag = !*flag;
        }
    }
    response
}

/// The room of a field that holds more than its editor, from the field's
/// top-left corner.
pub(super) struct Room {
    /// The field's height, in points.
    pub height: f32,
    /// Where the editor goes.
    pub editor: Rect,
    /// Whether the field holds anything beside the editor, which keeps its
    /// label on the border.
    pub filled: bool,
}

/// [`outlined_text_field_with_id`] with room for other widgets inside its
/// border, which `inside` draws given the field's top-left corner. They come
/// before the editor in the order of the Tab key.
///
/// # Returns
///
/// The response of the text edit inside the field (`id`).
#[allow(clippy::too_many_arguments)]
pub(super) fn outlined_field_holding(
    ui: &mut egui::Ui,
    palette: &Palette,
    id: Id,
    label: &str,
    text: &mut String,
    room: &Room,
    supporting: Option<&str>,
    error: bool,
    inside: impl FnOnce(&mut egui::Ui, egui::Pos2),
) -> Response {
    let size = Vec2::new(ui.available_width(), room.height);
    // As in a plain field: a click on the padding edits it, and the border's
    // place is under what it holds.
    let (rect, field) = ui.allocate_exact_size(size, Sense::CLICK);
    let field = field.on_hover_cursor(egui::CursorIcon::Text);
    let border_slot = ui.painter().add(Shape::Noop);
    inside(ui, rect.min);
    let editor = room.editor.translate(rect.min.to_vec2());
    let on_surface = content_colour(ui, palette, rgb(palette.m3.on_surface));
    let edit = TextEdit::singleline(text)
        .id(id)
        .frame(Frame::NONE)
        .font(egui::FontId::proportional(INPUT_SIZE))
        .text_color(on_surface)
        .align(egui::Align2::LEFT_CENTER)
        .desired_width(editor.width());
    save_state_before_right_press(ui.ctx(), id, editor);
    let response = ui.place(editor, edit);
    editor_context_menu(palette, &response, id, text, false);
    if field.clicked() {
        ui.memory_mut(|m| m.request_focus(response.id));
    }
    ui.ctx()
        .accesskit_node_builder(response.id, |node| node.set_label(label));
    let look = Look {
        label,
        empty: text.is_empty() && !room.filled,
        focused: response.has_focus(),
        error,
        supporting,
    };
    decorate(ui, palette, rect, border_slot, &look);
    response
}

/// Draw the reveal toggle at the trailing edge of the field `rect`.
///
/// The toggle is a Material icon button drawn inside the field rather than
/// allocated after it, so the field keeps its full width in the layout; it is
/// registered after the field, so a press on the eye is the eye's and never the
/// field's (which would move the caret).
///
/// # Arguments
///
/// * `ui` - the ui the field is drawn in.
/// * `palette` - the colours.
/// * `rect` - the field's rect; the toggle sits inside its trailing padding.
/// * `id` - the toggle's own id, unique among the fields drawn at once.
/// * `label` - the field's label, which names the toggle.
/// * `shown` - whether the value is currently in clear text, which decides the
///   icon and the toggle's name.
///
/// # Returns
///
/// The toggle's response: `clicked()` when the reader asked for the other
/// state, and its hover text; `Tab` reaches it and `Enter` or `Space` presses
/// it, so the eye is usable without a mouse.
fn reveal_toggle(
    ui: &egui::Ui,
    palette: &Palette,
    rect: Rect,
    id: Id,
    label: &str,
    shown: bool,
) -> Response {
    let (name, icon) = if shown {
        (hide_secret_label(label), Icon::EyeOff)
    } else {
        (show_secret_label(label), Icon::Eye)
    };
    let target = Rect::from_center_size(
        egui::pos2(rect.right() - PADDING - DENSE_SIZE / 2.0, rect.center().y),
        Vec2::splat(DENSE_SIZE),
    );
    let response = ui.interact(target, id, Sense::click());
    response.widget_info(|| WidgetInfo::labeled(Role::Button, ui.is_enabled(), &name));
    if ui.is_rect_visible(target) {
        let content = content_colour(ui, palette, rgb(palette.m3.on_surface_variant));
        let radius = CornerRadius::same((DENSE_SIZE / 2.0) as u8);
        paint_state_layer(ui, &response, radius, content);
        let glyph = icon_galley(ui, icon, DENSE_ICON_SIZE, content);
        ui.painter()
            .galley(target.center() - glyph.size() / 2.0, glyph, content);
        paint_focus_ring(ui, &response, radius, palette);
    }
    response.on_hover_text(name)
}

/// Where the caret and selection sit in the value an [`outlined_value`] field
/// shows.
///
/// [`outlined_value`] does not edit its text - typing reaches the App's own
/// `InputField` through the key router - so its drawn caret has to be told
/// where that field's caret is. Without one the field draws its caret after
/// all the text and no selection, which reads as "typing appends here" even
/// when the value is selected and typing would replace it.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub struct ValueCursor {
    /// Caret position, in characters from the start of the value.
    pub cursor: usize,
    /// The selected character range `(start, end)`, when one is active.
    pub selection: Option<(usize, usize)>,
}

impl ValueCursor {
    /// The caret and selection of an `InputField` the App edits.
    ///
    /// # Arguments
    ///
    /// * `field` - the field whose caret is drawn.
    ///
    /// # Returns
    ///
    /// The position and selection [`outlined_value`] draws for it.
    #[must_use]
    pub fn of(field: &codemason_app_core::input_field::InputField) -> Self {
        Self {
            cursor: field.cursor(),
            selection: field.selection_range(),
        }
    }
}

/// Where a press on an [`outlined_editable_value`] landed.
///
/// The field does not edit its own text, so it cannot move a caret itself: it
/// reports the character a press hit and the caller moves the caret of the
/// field it edits (an `InputField`, or a plain `String` plus an index).
///
/// Presses are reported by [`value_presses`], before the frame's keys are
/// routed, rather than from the field's own response: the keys are routed
/// before the frame is drawn, so a press reported at draw time would arrive
/// after the typing or paste beside it in the same frame and be undone by the
/// caret move.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct ValuePress {
    /// The accessible name of the field the press hit, which is how the caller
    /// finds the value it edits.
    pub label: String,
    /// The character the press landed on, in characters from the start of the
    /// value: `0` before the first character and the value's character count
    /// past the last.
    pub index: usize,
    /// Whether a key press or an edit precedes this press in the frame.
    ///
    /// The keys of a frame are routed in one batch, so a press in the middle of
    /// them cannot be applied in its own place. `true` means the typing before
    /// it must land where the caret already was, so the caller applies this
    /// press *after* the router has run; `false` means it arrived first and must
    /// be applied before, so the typing that follows lands where the press put
    /// the caret.
    pub after_key: bool,
    /// Whether the press was a right-click.
    ///
    /// A right-click on an App-edited value field only makes that field the
    /// active one (a right-click on the field already active keeps its
    /// selection, which the field's context menu copies); a right-click
    /// anywhere else moves no caret.
    pub secondary: bool,
}

/// What one editable value looked like where it was last drawn.
///
/// A press is resolved against this rather than against the field being drawn,
/// because the frame's keys are routed *before* the frame is drawn
/// ([`crate::dialogs::prepare`] runs first): a click and the typing or paste
/// that follows it in one frame would otherwise reach the old field, or the old
/// caret, and then be undone by the caret move. The geometry is what the user
/// clicked - last frame's - which is also the box they saw.
#[derive(Debug, Clone)]
struct ValueGeometry {
    /// The field's label, which names the value the caller edits.
    label: String,
    /// The box a press has to land in.
    rect: Rect,
    /// Where a caret sits before each character and after the last, in
    /// absolute x: the nearest one to a press is the character it hit.
    caret_xs: Vec<f32>,
    /// Whether the App edits this value through its own `InputField` (a
    /// painted value field) rather than an egui editor bound to it.
    app_edited: bool,
}

/// The id [`ValueGeometry`] is stored under.
fn geometry_id() -> Id {
    Id::unique("material_value_field_geometry")
}

/// Forget the editable values drawn last frame.
///
/// [`crate::dialogs::show`] calls this once per frame, before any dialog draws,
/// so the record holds exactly the frame before: [`value_presses`] reads it
/// while routing that frame's keys, and the draw that follows replaces it.
///
/// # Arguments
///
/// * `ctx` - the frame's context.
pub fn begin_value_frame(ctx: &egui::Context) {
    ctx.data_mut(|d| d.remove::<Vec<ValueGeometry>>(geometry_id()));
}

/// Record where an editable value was drawn, for the next frame's presses.
fn record_geometry(ui: &egui::Ui, label: &str, rect: Rect, caret_xs: Vec<f32>, app_edited: bool) {
    ui.ctx().data_mut(|d| {
        let mut drawn = d
            .get_temp::<Vec<ValueGeometry>>(geometry_id())
            .unwrap_or_default();
        drawn.push(ValueGeometry {
            label: label.to_owned(),
            rect,
            caret_xs,
            app_edited,
        });
        d.insert_temp(geometry_id(), drawn);
    });
}

/// The presses that landed on an editable value this frame, in the order they
/// arrived, each saying whether a key press or an edit precedes it.
///
/// A press on no editable value reports nothing, so a click on a dialog's
/// buttons, padding or a choice field moves no caret. The returned label names
/// the field the press hit; the caller maps it to the value it edits.
///
/// This must be read *before* the frame's keys are routed, which is the whole
/// point of it: a click and the typing or paste that follows it in one frame
/// arrive together, and only the pointer's own place among the frame's events
/// makes the text land in the field the pointer chose, at the caret it chose.
/// A press that arrives *after* typing must not move the caret first, or the
/// typing would be edited at the caret the pointer chose instead of the one it
/// was typed at; [`ValuePress::after_key`] says which of the two it is, so the
/// caller can apply that press once the router has run
/// ([`crate::dialogs::apply_deferred_caret_presses`]).
///
/// # Arguments
///
/// * `ctx` - the frame's context, before the router reads input.
///
/// # Returns
///
/// One [`ValuePress`] per press that landed on an editable value.
#[must_use]
pub fn value_presses(ctx: &egui::Context) -> Vec<ValuePress> {
    let presses: Vec<(egui::Pos2, bool, bool)> = ctx.input(|input| {
        let mut key_before = false;
        input
            .events
            .iter()
            .filter_map(|event| match event {
                egui::Event::PointerButton {
                    pos,
                    button: button
                        @ (egui::PointerButton::Primary | egui::PointerButton::Secondary),
                    pressed: true,
                    ..
                } => Some((*pos, key_before, *button == egui::PointerButton::Secondary)),
                // Anything the router turns into a key press or an edit of the
                // field is what the press has to wait behind.
                other => {
                    key_before = key_before || routes_to_the_app(other);
                    None
                }
            })
            .collect()
    });
    if presses.is_empty() {
        return Vec::new();
    }
    let drawn = ctx
        .data(|d| d.get_temp::<Vec<ValueGeometry>>(geometry_id()))
        .unwrap_or_default();
    presses
        .into_iter()
        .filter_map(|(pos, after_key, secondary)| {
            // A right-click only lands on a value the App edits through its own
            // `InputField`: a bound field is edited by egui's editor, whose
            // selection the right-click must not move.
            let field = drawn
                .iter()
                .rev()
                .find(|f| f.rect.contains(pos) && (!secondary || f.app_edited))?;
            // The caret stop nearest the press is the character it hit, the way
            // a single-line editor reads a click.
            let index = field
                .caret_xs
                .iter()
                .enumerate()
                .min_by(|(_, a), (_, b)| (*a - pos.x).abs().total_cmp(&(*b - pos.x).abs()))
                .map_or(0, |(i, _)| i);
            Some(ValuePress {
                label: field.label.clone(),
                index,
                after_key,
                secondary,
            })
        })
        .collect()
}

/// Whether `event` is one the key router turns into a key press or an edit of a
/// text field.
///
/// These are the events a mouse press has to keep its place behind: a `Text`, a
/// paste or an IME commit the field applies, and any key egui reports as a press
/// (which is also how `Left`/`Backspace` and the clipboard chords reach the App).
///
/// # Arguments
///
/// * `event` - one of the frame's input events.
#[must_use]
fn routes_to_the_app(event: &egui::Event) -> bool {
    crate::keys::to_key_input(event).is_some()
        || matches!(
            event,
            egui::Event::Text(_)
                | egui::Event::Paste(_)
                | egui::Event::Copy
                | egui::Event::Cut
                | egui::Event::Ime(_)
        )
}

/// Draw a read-only outlined field showing `value`: the look of
/// [`outlined_text_field`] for text another component edits (the App's
/// key-driven fields, which typing reaches through the key router).
///
/// # Arguments
///
/// * `ui` - the ui to draw in; the field fills its available width.
/// * `palette` - the colours.
/// * `label` - the field's label, also its accessible name.
/// * `value` - the text shown, as given (mask secrets before).
/// * `active` - whether typing goes to this field; drawn as focused.
/// * `supporting` - optional supporting (or error) text under the field.
/// * `error` - whether the field is in the error state.
/// * `cursor` - where the editing caret and selection sit, when the caller
///   edits this value elsewhere; `None` draws the caret after the text with no
///   selection, for a value nothing edits.
///
/// # Returns
///
/// The field's response, labelled `label` with `value` as its value.
pub fn outlined_value(
    ui: &mut egui::Ui,
    palette: &Palette,
    label: &str,
    value: &str,
    active: bool,
    supporting: Option<&str>,
    error: bool,
    cursor: Option<ValueCursor>,
) -> Response {
    field_value(
        ui, palette, label, value, active, supporting, error, cursor, false, None,
    )
}

/// [`outlined_value`] for a value the App edits, so a click on it can move that
/// value's caret to the character it hit.
///
/// The field takes clicks but not keyboard focus, so it never steals the
/// keyboard from the prompt behind it; it moves no caret itself, because the
/// caret belongs to the value's owner (the App's `InputField`, or a plain
/// `String` with its own index). Instead it records where it was drawn, and
/// [`value_presses`] - which the caller runs before the frame's keys are
/// routed - reports the character each press landed on.
///
/// # Arguments
///
/// * `ui` - the ui to draw in; the field fills its available width.
/// * `palette` - the colours.
/// * `label` - the field's label, also its accessible name and the name a press
///   reports.
/// * `value` - the text shown, as given (mask secrets before); masking that
///   keeps the character count (see `codemason_types::sanitize::mask_edges`)
///   makes [`ValuePress::index`] a position in the unmasked value too.
/// * `active` - whether typing goes to this field; drawn as focused.
/// * `supporting` - optional supporting (or error) text under the field.
/// * `error` - whether the field is in the error state.
/// * `cursor` - where the editing caret and selection sit; see
///   [`outlined_value`].
///
/// # Returns
///
/// The field's response, labelled `label` with `value` as its value.
pub fn outlined_editable_value(
    ui: &mut egui::Ui,
    palette: &Palette,
    label: &str,
    value: &str,
    active: bool,
    supporting: Option<&str>,
    error: bool,
    cursor: Option<ValueCursor>,
) -> Response {
    field_value(
        ui, palette, label, value, active, supporting, error, cursor, true, None,
    )
    .on_hover_cursor(egui::CursorIcon::Text)
}

/// [`outlined_editable_value`] with an eye at the field's trailing edge that
/// unmasks the value it shows, and masks it again on a second press.
///
/// This is the read-only field for a value the App owns - a provider API key the
/// key router edits - so the mask is the caller's too: it draws `value` with
/// `revealed` set, and draws it masked (see
/// `codemason_app_core::text_utils::mask_secret`, which keeps the character
/// count so a press still names a position in the real value) when it is not.
/// The toggle's press is the toggle's: the eye's strip is cut out of the box
/// [`value_presses`] reports, so opening the value never moves its caret.
///
/// # Arguments
///
/// As [`outlined_editable_value`], and:
///
/// * `revealed` - whether the value is drawn in clear text; a press on the eye
///   flips it, and the caller keeps it (egui memory, not app state).
///
/// # Returns
///
/// The field's response, labelled `label` with `value` as its value.
pub fn outlined_revealable_editable_value(
    ui: &mut egui::Ui,
    palette: &Palette,
    label: &str,
    value: &str,
    active: bool,
    supporting: Option<&str>,
    error: bool,
    cursor: Option<ValueCursor>,
    revealed: &mut bool,
) -> Response {
    field_value(
        ui,
        palette,
        label,
        value,
        active,
        supporting,
        error,
        cursor,
        true,
        Some(revealed),
    )
    .on_hover_cursor(egui::CursorIcon::Text)
}

/// Draw the read-only field.
///
/// `editable` says the caller edits this value, so the field records where it
/// sits for [`value_presses`] (and says "the caret goes here"). A field nothing
/// edits records nothing: a press on it moves no caret. `reveal` draws the eye
/// toggle at the field's trailing edge ([`reveal_toggle`]) and reserves its width
/// out of the text area.
#[allow(clippy::too_many_arguments)]
fn field_value(
    ui: &mut egui::Ui,
    palette: &Palette,
    label: &str,
    value: &str,
    active: bool,
    supporting: Option<&str>,
    error: bool,
    cursor: Option<ValueCursor>,
    editable: bool,
    reveal: Option<&mut bool>,
) -> Response {
    let width = ui.available_width();
    // A click anywhere on the field reaches the value's owner; it does not take
    // keyboard focus, so the prompt behind the dialog keeps the keyboard and
    // the key router keeps routing to this field.
    let (rect, response) = ui.allocate_exact_size(Vec2::new(width, HEIGHT), Sense::CLICK);
    // `widget_info` gives the node its rect, role and label; the value goes in
    // beside them, so assistive technology reads the text the field shows.
    response.widget_info(|| egui::WidgetInfo {
        current_text_value: Some(value.to_owned()),
        ..egui::WidgetInfo::labeled(egui::accesskit::Role::TextInput, ui.is_enabled(), label)
    });
    let border_slot = ui.painter().add(Shape::Noop);
    let input = input_rect(rect);
    // A revealed value is a value in clear text: the eye's strip is still cut out
    // of the text area, so the toggle keeps its place whether the value is shown
    // or not.
    let revealed = reveal.as_deref().copied().unwrap_or(false);
    let edit_area = if reveal.is_some() {
        let right = (input.right() - DENSE_SIZE).max(input.left());
        Rect::from_min_max(input.min, egui::pos2(right, input.max.y))
    } else {
        input
    };
    // The value laid out once and where it is drawn: the selection, the caret
    // and a click all read the same galley.
    let laid_out = (!value.is_empty()).then(|| {
        let colour = content_colour(ui, palette, rgb(palette.m3.on_surface));
        let text = text_galley(ui, value, egui::FontId::proportional(INPUT_SIZE), colour);
        let pos = egui::pos2(edit_area.left(), rect.center().y - text.size().y / 2.0);
        (text, pos, colour)
    });
    let chars = value.chars().count();
    let caret_chars = cursor.map_or(chars, |c| c.cursor).min(chars);
    let mut caret_x = 0.0;
    if let Some((text, pos, colour)) = &laid_out {
        let clip = edit_area.expand2(Vec2::new(0.0, 4.0));
        // The selection sits under the glyphs, so it never hides them.
        if let Some((start, end)) = cursor.and_then(|c| c.selection) {
            let fill = content_colour(ui, palette, rgb(palette.m3.secondary_container));
            let selection = caret_span(text, *pos, edit_area, start, end);
            ui.painter()
                .with_clip_rect(clip)
                .rect_filled(selection, 1.0, fill);
        }
        ui.painter()
            .with_clip_rect(clip)
            .galley(*pos, text.clone(), *colour);
        // The caret follows the caller's position, not the end of the text: a
        // selected title, or a caret moved left, is drawn where typing lands.
        caret_x = text
            .pos_from_cursor(egui::text::CCursor::new(caret_chars))
            .left();
    }
    if active {
        // Typing reaches this field through the key router, so it has no
        // egui text cursor of its own: draw one where the caller says the
        // caret is, so an active field reads as the place typing goes.
        let caret = value_caret(edit_area, caret_x);
        let colour = content_colour(ui, palette, rgb(palette.m3.primary));
        ui.painter().rect_filled(caret, 0.0, colour);
    }
    let look = Look {
        label,
        empty: value.is_empty(),
        focused: active,
        error,
        supporting,
    };
    decorate(ui, palette, rect, border_slot, &look);
    // Where this value sits, for this frame's presses: the keys are routed
    // before the frame is drawn, so [`value_presses`] resolved them against the
    // box recorded last frame - the box the user actually clicked. Recording it
    // here is what makes the next frame's press land on the right character.
    //
    // A press-and-release in one frame needs no special case: the geometry is a
    // rect and a caret-stop list, so a press reported by `Event::PointerButton`
    // is resolved whatever egui decided to call the interaction afterwards.
    if editable {
        let mut caret_xs = Vec::with_capacity(chars + 1);
        for at in 0..=chars {
            caret_xs.push(laid_out.as_ref().map_or(0.0, |(text, pos, _)| {
                text.pos_from_cursor(egui::text::CCursor::new(at)).left() + pos.x
            }));
        }
        // The eye is not part of the value: the box a press resolves against
        // stops before it, so opening the value leaves the caret where it was.
        let box_right = if reveal.is_some() {
            edit_area.right()
        } else {
            rect.right()
        };
        let hit = Rect::from_min_max(rect.min, egui::pos2(box_right, rect.max.y));
        record_geometry(ui, label, hit, caret_xs, true);
    }
    if editable {
        value_context_menu(ui, palette, &response, label, cursor);
    }
    if let Some(flag) = reveal
        && reveal_toggle(
            ui,
            palette,
            rect,
            field_id(label).with("reveal"),
            label,
            revealed,
        )
        .clicked()
    {
        *flag = !*flag;
    }
    response
}

/// The rect of the characters `start..end` of `galley`, drawn at `pos` and kept
/// inside `input`.
///
/// One rect spans the run, so a selected value reads as a single highlight;
/// the left edge is where the selection starts and the right where it ends.
///
/// # Arguments
///
/// * `galley` - the laid-out value.
/// * `pos` - where the galley is drawn.
/// * `input` - the field's text area, which clips the highlight.
/// * `start` - first selected character.
/// * `end` - one past the last selected character.
///
/// # Returns
///
/// The highlight's rect, empty when the range selects nothing.
#[must_use]
fn caret_span(
    galley: &egui::Galley,
    pos: egui::Pos2,
    input: Rect,
    start: usize,
    end: usize,
) -> Rect {
    let left = galley
        .pos_from_cursor(egui::text::CCursor::new(start))
        .left()
        + pos.x;
    let right = galley.pos_from_cursor(egui::text::CCursor::new(end)).left() + pos.x;
    let left = left.max(input.left());
    let right = right.min(input.right()).max(left);
    Rect::from_min_max(
        egui::pos2(left, input.top()),
        egui::pos2(right, input.bottom()),
    )
}

/// Width of the text cursor an active [`outlined_value`] draws, in points.
pub const CARET_WIDTH: f32 = 2.0;

/// The text cursor of an active [`outlined_value`]: a [`CARET_WIDTH`] bar
/// the input text's height, just after `text_width` points of text, kept
/// inside `input` (the text area) when the text overflows it.
///
/// # Arguments
///
/// * `input` - the field's text area.
/// * `text_width` - the shown text's width; `0` for an empty field.
///
/// # Returns
///
/// The caret's rect.
#[must_use]
pub fn value_caret(input: Rect, text_width: f32) -> Rect {
    let left = (input.left() + text_width + 1.0).min(input.right() - CARET_WIDTH);
    Rect::from_min_size(
        egui::pos2(
            left.max(input.left()),
            input.center().y - INPUT_SIZE / 2.0 - 1.0,
        ),
        Vec2::new(CARET_WIDTH, INPUT_SIZE + 2.0),
    )
}

/// Whether `text` can be read in full in a single-line field as wide as `ui`.
///
/// # Arguments
///
/// * `ui` - the ui that the field would be drawn in.
/// * `text` - what the field would hold.
#[must_use]
pub fn fits_in_field(ui: &egui::Ui, text: &str) -> bool {
    let font = egui::FontId::proportional(INPUT_SIZE);
    let galley = ui
        .painter()
        .layout_no_wrap(text.to_string(), font, egui::Color32::TRANSPARENT);
    galley.rows.len() == 1
        && galley.size().x <= PADDING.mul_add(-2.0, ui.available_width()) - CARET_WIDTH
}

/// Where the input text sits inside a field's `rect`.
fn input_rect(rect: Rect) -> Rect {
    Rect::from_center_size(
        rect.center(),
        Vec2::new(
            PADDING.mul_add(-2.0, rect.width()).max(0.0),
            INPUT_SIZE + 8.0,
        ),
    )
}

/// The height an [`outlined_text_area`] over the available width needs to show
/// `text`, up to `max_lines` lines; [`HEIGHT`] with one line.
///
/// # Arguments
///
/// * `ui` - the ui the area is drawn in.
/// * `text` - the area's text.
/// * `max_lines` - the most lines to make room for; a longer text scrolls.
///
/// # Returns
///
/// The height, in points.
#[must_use]
pub fn text_area_height(ui: &egui::Ui, text: &str, max_lines: usize) -> f32 {
    let width = PADDING.mul_add(-2.0, ui.available_width()).max(1.0);
    let font = egui::FontId::proportional(INPUT_SIZE);
    let laid_out = ui
        .painter()
        .layout(text.to_string(), font, Color32::TRANSPARENT, width);
    let more = laid_out.rows.len().clamp(1, max_lines.max(1)) - 1;
    line_height(ui).mul_add(more as f32, HEIGHT)
}

/// The height of one line of a field's text.
fn line_height(ui: &egui::Ui) -> f32 {
    ui.ctx()
        .fonts_mut(|fonts| fonts.row_height(&egui::FontId::proportional(INPUT_SIZE)))
}

/// The inner editing rect of a text area whose lines are `line` points high:
/// its first line sits where the text of a single-line field does, so an area
/// of [`HEIGHT`] with one line looks like such a field.
fn area_rect(rect: Rect, line: f32) -> Rect {
    rect.shrink2(Vec2::new(PADDING, (HEIGHT - line) / 2.0))
}

/// The state a field is drawn in.
struct Look<'a> {
    label: &'a str,
    empty: bool,
    focused: bool,
    error: bool,
    supporting: Option<&'a str>,
}

/// Paint a field's border (into `border_slot`), its label (resting or
/// floating) and its supporting text.
fn decorate(
    ui: &mut egui::Ui,
    palette: &Palette,
    rect: Rect,
    border_slot: egui::layers::ShapeIdx,
    look: &Look<'_>,
) {
    let m3 = &palette.m3;
    let accent = if look.error {
        rgb(m3.error)
    } else if look.focused {
        rgb(m3.primary)
    } else {
        rgb(m3.outline)
    };
    let accent = content_colour(ui, palette, accent);
    let corner = CornerRadius::same(radius::XS);
    let border_width = if look.focused { 2.0 } else { 1.0 };
    ui.painter().set(
        border_slot,
        Shape::rect_stroke(
            rect,
            corner,
            Stroke::new(border_width, accent),
            StrokeKind::Inside,
        ),
    );
    let label_colour = if look.error || look.focused {
        accent
    } else {
        content_colour(ui, palette, rgb(m3.on_surface_variant))
    };
    if label_floats(look.focused, look.empty) {
        let small = text_galley(
            ui,
            look.label,
            egui::FontId::proportional(SMALL_SIZE),
            label_colour,
        );
        let pos = egui::pos2(rect.left() + PADDING, rect.top() - small.size().y / 2.0);
        // At a scale such as 150 % the border covers part of one more row of pixels.
        let pixel = 1.0 / ui.ctx().pixels_per_point();
        let gap = Rect::from_min_size(
            egui::pos2(pos.x - LABEL_GAP, rect.top() - border_width),
            Vec2::new(
                LABEL_GAP.mul_add(2.0, small.size().x),
                2.0_f32.mul_add(border_width, pixel),
            ),
        );
        ui.painter().rect_filled(gap, 0.0, ui.visuals().panel_fill);
        ui.painter().galley(pos, small, label_colour);
    } else {
        let resting = text_galley(
            ui,
            look.label,
            egui::FontId::proportional(INPUT_SIZE),
            label_colour,
        );
        let input = input_rect(rect);
        let pos = egui::pos2(input.left(), rect.center().y - resting.size().y / 2.0);
        ui.painter().galley(pos, resting, label_colour);
    }
    if let Some(supporting) = look.supporting {
        let colour = if look.error {
            accent
        } else {
            content_colour(ui, palette, rgb(m3.on_surface_variant))
        };
        ui.horizontal(|ui| {
            ui.add_space(PADDING);
            let text = egui::RichText::new(supporting).size(text_size::SMALL);
            // A row does not wrap by itself.
            ui.add(egui::Label::new(text.color(colour)).wrap());
        });
    }
}

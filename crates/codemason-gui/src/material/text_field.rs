//! The Material Design 3 outlined text field, single line.
//!
//! [`outlined_text_field`] draws a 56-point field with a 1-point `outline`
//! border (2 points of `primary` while focused, `error` in the error state)
//! and a label. The label sits inside the field while it is empty and
//! unfocused, and moves into a gap in the top border otherwise
//! ([`label_floats`]). Optional supporting text goes under the field.
//! [`outlined_bound_field`] is the same field over an app-core
//! [`InputField`](codemason_app_core::input_field::InputField), so a dialog
//! bound to app-core state gets egui's own editing: a mouse-placed caret,
//! drag and double-click selection, and Ctrl+A/C/X/V.
//! [`outlined_value`] draws the same field read-only, for a value another
//! component edits and nothing types into.
//!
//! Dependencies: `egui`, `codemason-app-core` (the bound field's buffer), and
//! this crate's palette and metrics.

use codemason_app_core::input_field::InputField;
use egui::{
    CornerRadius, Frame, Id, Rect, Response, Sense, Shape, Stroke, StrokeKind, TextEdit, Vec2,
};

use super::{content_colour, text_galley};
use crate::metrics::{radius, text_size};
use crate::palette::{Palette, rgb};

/// Height of the field, in points.
pub const HEIGHT: f32 = 56.0;

/// Horizontal padding inside the field, in points.
const PADDING: f32 = 16.0;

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
    field(ui, palette, id, label, text, false, supporting, error)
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
    field(ui, palette, id, label, text, true, supporting, error)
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
    bound_field(
        ui,
        palette,
        field_id(label),
        label,
        field,
        false,
        supporting,
        error,
        char_limit,
    )
}

/// [`outlined_bound_field`] at a caller-chosen editor id, for several bound
/// fields drawn at once.
///
/// # Arguments
///
/// * `ui` - the ui to draw in; the field fills its available width.
/// * `palette` - the colours.
/// * `id` - the editor's id, unique among the fields drawn at once.
/// * `label` - the field's label, also its accessible name.
/// * `field` - the buffer being edited, and the caret and selection to keep.
/// * `supporting` - optional supporting (or error) text under the field.
/// * `error` - whether the field is in the error state.
/// * `char_limit` - the most characters the field may hold; `0` for no limit.
///
/// # Returns
///
/// The field's response (`id`).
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
    bound_field(
        ui, palette, id, label, field, false, supporting, error, char_limit,
    )
}

/// [`outlined_bound_field`] for a field whose text is a secret: the editor
/// masks what is typed and refuses to copy it, as [`outlined_secret_field`].
///
/// # Arguments
///
/// * `ui` - the ui to draw in; the field fills its available width.
/// * `palette` - the colours.
/// * `label` - the field's label, also its accessible name.
/// * `field` - the buffer being edited.
/// * `supporting` - optional supporting (or error) text under the field.
/// * `error` - whether the field is in the error state.
/// * `char_limit` - the most characters the field may hold; `0` for no limit.
///
/// # Returns
///
/// The field's response ([`field_id`]).
pub fn outlined_bound_secret_field(
    ui: &mut egui::Ui,
    palette: &Palette,
    label: &str,
    field: &mut InputField,
    supporting: Option<&str>,
    error: bool,
    char_limit: usize,
) -> Response {
    bound_field(
        ui,
        palette,
        field_id(label),
        label,
        field,
        true,
        supporting,
        error,
        char_limit,
    )
}

/// Draw the outlined field over `field`, masking its text when `password` is
/// set, and write the editor's result back into it.
fn bound_field(
    ui: &mut egui::Ui,
    palette: &Palette,
    id: Id,
    label: &str,
    field: &mut InputField,
    password: bool,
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
        ui, palette, id, label, &mut text, &mut state, password, supporting, error, char_limit,
    );
    if text != field.text() {
        field.set_text(text, state.cursor);
    }
    if response.has_focus() {
        field.set_selection(state.anchor, state.cursor);
    }
    response
}

/// Draw an outlined field over a `String` another component edits, with the
/// caret and selection that component keeps.
///
/// This is [`outlined_bound_field`] for a value that is not an app-core
/// [`InputField`]: a project description, a GitLab instance URL or an API key
/// held as a `String` with its own caret and selection. egui does the editing,
/// and this call writes the text, caret and selection back into the caller's
/// variables, so the two stay in step.
///
/// # Arguments
///
/// * `ui` - the ui to draw in; the field fills its available width.
/// * `palette` - the colours.
/// * `label` - the field's label, also its accessible name.
/// * `text` - the text being edited.
/// * `caret` - the caret position, in characters.
/// * `selection` - the selected `(start, end)` character range, when one is
///   active.
/// * `style` - the field's optional supporting (or error) text, whether it is
///   in the error state, and whether it masks its text as a secret.
/// * `char_limit` - the most characters the field may hold; `0` for no limit.
///
/// # Returns
///
/// The field's response ([`field_id`]).
#[allow(clippy::too_many_arguments)] // one field's whole look and binding
pub fn outlined_bound_text_field(
    ui: &mut egui::Ui,
    palette: &Palette,
    label: &str,
    text: &mut String,
    caret: &mut usize,
    selection: &mut Option<(usize, usize)>,
    style: BoundStyle<'_>,
    char_limit: usize,
) -> Response {
    let mut state = FieldSelection {
        anchor: selection.map_or(*caret, |(start, _)| start),
        cursor: *caret,
    };
    let response = bound_text(
        ui,
        palette,
        field_id(label),
        label,
        text,
        &mut state,
        style.password,
        style.supporting,
        style.error,
        char_limit,
    );
    *caret = state.cursor;
    *selection = (state.anchor != state.cursor).then_some((state.anchor, state.cursor));
    response
}

/// How a bound field is drawn: its supporting text, its error state, and
/// whether it masks what it holds.
#[derive(Debug, Clone, Copy, Default)]
pub struct BoundStyle<'a> {
    /// Supporting (or error) text under the field.
    pub supporting: Option<&'a str>,
    /// Whether the field is in the error state.
    pub error: bool,
    /// Whether the field masks its text and refuses to copy it.
    pub password: bool,
}

impl<'a> BoundStyle<'a> {
    /// A plain field with no supporting text and no error.
    #[must_use]
    pub const fn plain() -> Self {
        Self {
            supporting: None,
            error: false,
            password: false,
        }
    }

    /// This style with `supporting` shown under the field.
    #[must_use]
    pub const fn supporting(mut self, supporting: &'a str) -> Self {
        self.supporting = Some(supporting);
        self
    }

    /// This style in the error state, showing `supporting` as its reason.
    #[must_use]
    pub const fn error(mut self, supporting: &'a str) -> Self {
        self.supporting = Some(supporting);
        self.error = true;
        self
    }

    /// This style masking what the field holds.
    #[must_use]
    pub const fn password(mut self) -> Self {
        self.password = true;
        self
    }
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

/// Draw the outlined field over `text`, masking it when `password` is set, and
/// write the editor's caret and selection back into `state`.
#[allow(clippy::too_many_arguments)] // one field's whole look and binding
fn bound_text(
    ui: &mut egui::Ui,
    palette: &Palette,
    id: Id,
    label: &str,
    text: &mut String,
    state: &mut FieldSelection,
    password: bool,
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
        .password(password)
        .text_color(on_surface)
        .desired_width(input.width());
    if char_limit > 0 {
        edit = edit.char_limit(char_limit);
    }
    // The editor's stored caret is only the truth while the editor holds the
    // focus. Otherwise the binding owns it - the App's arrow keys, a `/loop`
    // field reset, a rename dialog reopened with its name selected all move it -
    // so the stored caret is synchronised from the binding before drawing. A
    // field's editor id is derived from its label and therefore outlives the
    // dialog that drew it, so seeding a fresh state on the first draw is not
    // enough: a later visit would restore the caret the last one left behind
    // (and a click on the field's padding, which focuses it without placing a
    // caret, would then read that stale selection back into the binding). The
    // rest of the editor state - scroll, undoer - is kept.
    let mut editor = TextEdit::load_state(ui.ctx(), id).unwrap_or_default();
    if ui.ctx().memory(|m| m.focused()) != Some(id) {
        editor
            .cursor
            .set_char_range(Some(egui::text::CCursorRange::two(
                egui::text::CCursor::new(state.anchor),
                egui::text::CCursor::new(state.cursor),
            )));
        editor.store(ui.ctx(), id);
    }
    let response = ui.place(input, edit);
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
    let look = Look {
        label,
        empty: text.is_empty(),
        focused: response.has_focus(),
        error,
        supporting,
    };
    decorate(ui, palette, rect, border_slot, &look);
    response
}

/// The selection an editor with id `id` holds, as `(anchor, caret)`
/// character positions, or `None` before it has been drawn once.
fn editor_selection(ctx: &egui::Context, id: Id) -> Option<(usize, usize)> {
    egui::TextEdit::load_state(ctx, id)
        .and_then(|state| state.cursor.char_range())
        .map(|range| (range.secondary.index.0, range.primary.index.0))
}

/// Draw the outlined field, masking its text when `password` is set.
fn field(
    ui: &mut egui::Ui,
    palette: &Palette,
    id: Id,
    label: &str,
    text: &mut String,
    password: bool,
    supporting: Option<&str>,
    error: bool,
) -> Response {
    let m3 = &palette.m3;
    let width = ui.available_width();
    // The whole field takes clicks (not keyboard focus: Tab goes straight to
    // the editor), so a click on its padding edits it too.
    let (rect, field) = ui.allocate_exact_size(Vec2::new(width, HEIGHT), Sense::CLICK);
    // The border is drawn once the edit's focus is known; reserve its place
    // under the edit now.
    let border_slot = ui.painter().add(Shape::Noop);
    let input = input_rect(rect);
    let on_surface = content_colour(ui, palette, rgb(m3.on_surface));
    let edit = TextEdit::singleline(text)
        .id(id)
        .frame(Frame::NONE)
        .font(egui::FontId::proportional(INPUT_SIZE))
        .password(password)
        .text_color(on_surface)
        .desired_width(input.width());
    let response = ui.place(input, edit);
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
    response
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
    let width = ui.available_width();
    let (rect, response) = ui.allocate_exact_size(Vec2::new(width, HEIGHT), Sense::hover());
    ui.ctx().accesskit_node_builder(response.id, |node| {
        node.set_role(egui::accesskit::Role::TextInput);
        node.set_label(label);
        node.set_value(value);
    });
    let border_slot = ui.painter().add(Shape::Noop);
    let input = input_rect(rect);
    let mut caret_x = 0.0;
    if !value.is_empty() {
        let colour = content_colour(ui, palette, rgb(palette.m3.on_surface));
        let text = text_galley(ui, value, egui::FontId::proportional(INPUT_SIZE), colour);
        let pos = egui::pos2(input.left(), rect.center().y - text.size().y / 2.0);
        let clip = input.expand2(Vec2::new(0.0, 4.0));
        // The selection sits under the glyphs, so it never hides them.
        if let Some((start, end)) = cursor.and_then(|c| c.selection) {
            let fill = content_colour(ui, palette, rgb(palette.m3.secondary_container));
            let selection = caret_span(&text, pos, input, start, end);
            ui.painter()
                .with_clip_rect(clip)
                .rect_filled(selection, 1.0, fill);
        }
        ui.painter()
            .with_clip_rect(clip)
            .galley(pos, text.clone(), colour);
        // The caret follows the caller's position, not the end of the text: a
        // selected title, or a caret moved left, is drawn where typing lands.
        let chars = cursor.map_or_else(|| value.chars().count(), |c| c.cursor);
        caret_x = text.pos_from_cursor(egui::text::CCursor::new(chars)).left();
    }
    if active {
        // Typing reaches this field through the key router, so it has no
        // egui text cursor of its own: draw one where the caller says the
        // caret is, so an active field reads as the place typing goes.
        let caret = value_caret(input, caret_x);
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
        let gap = Rect::from_min_size(
            egui::pos2(pos.x - LABEL_GAP, rect.top() - border_width),
            Vec2::new(LABEL_GAP.mul_add(2.0, small.size().x), 2.0 * border_width),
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
            ui.label(
                egui::RichText::new(supporting)
                    .size(text_size::SMALL)
                    .color(colour),
            );
        });
    }
}

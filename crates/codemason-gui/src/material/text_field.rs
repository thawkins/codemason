//! The Material Design 3 outlined text field, single line.
//!
//! [`outlined_text_field`] draws a 56-point field with a 1-point `outline`
//! border (2 points of `primary` while focused, `error` in the error state)
//! and a label. The label sits inside the field while it is empty and
//! unfocused, and moves into a gap in the top border otherwise
//! ([`label_floats`]). Optional supporting text goes under the field.
//! [`outlined_value`] draws the same field read-only, for text another
//! component edits; [`outlined_editable_value`] draws it so a click reports
//! which character it landed on, for a caller that moves that field's caret.
//!
//! Dependencies: `egui`, and this crate's palette and metrics.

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
fn record_geometry(ui: &egui::Ui, label: &str, rect: Rect, caret_xs: Vec<f32>) {
    ui.ctx().data_mut(|d| {
        let mut drawn = d
            .get_temp::<Vec<ValueGeometry>>(geometry_id())
            .unwrap_or_default();
        drawn.push(ValueGeometry {
            label: label.to_owned(),
            rect,
            caret_xs,
        });
        d.insert_temp(geometry_id(), drawn);
    });
}

/// The character each primary press this frame landed on, in the order the
/// presses arrived.
///
/// A press on no editable value reports nothing, so a click on a dialog's
/// buttons, padding or a choice field moves no caret. The returned label names
/// the field the press hit; the caller maps it to the value it edits.
///
/// This must be read *before* the frame's keys are routed, which is the whole
/// point of it: a click and the typing or paste that follows it in one frame
/// arrive together, and only the pointer's own place among the frame's events
/// makes the text land in the field the pointer chose, at the caret it chose.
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
    let positions: Vec<egui::Pos2> = ctx.input(|input| {
        input
            .events
            .iter()
            .filter_map(|event| match event {
                egui::Event::PointerButton {
                    pos,
                    button: egui::PointerButton::Primary,
                    pressed: true,
                    ..
                } => Some(*pos),
                _ => None,
            })
            .collect()
    });
    if positions.is_empty() {
        return Vec::new();
    }
    let drawn = ctx
        .data(|d| d.get_temp::<Vec<ValueGeometry>>(geometry_id()))
        .unwrap_or_default();
    positions
        .into_iter()
        .filter_map(|pos| {
            let field = drawn.iter().rev().find(|f| f.rect.contains(pos))?;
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
            })
        })
        .collect()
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
        ui, palette, label, value, active, supporting, error, cursor, false,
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
        ui, palette, label, value, active, supporting, error, cursor, true,
    )
    .on_hover_cursor(egui::CursorIcon::Text)
}

/// Draw the read-only field.
///
/// `editable` says the caller edits this value, so the field records where it
/// sits for [`value_presses`] (and says "the caret goes here"). A field nothing
/// edits records nothing: a press on it moves no caret.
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
    // The value laid out once and where it is drawn: the selection, the caret
    // and a click all read the same galley.
    let laid_out = (!value.is_empty()).then(|| {
        let colour = content_colour(ui, palette, rgb(palette.m3.on_surface));
        let text = text_galley(ui, value, egui::FontId::proportional(INPUT_SIZE), colour);
        let pos = egui::pos2(input.left(), rect.center().y - text.size().y / 2.0);
        (text, pos, colour)
    });
    let chars = value.chars().count();
    let caret_chars = cursor.map_or(chars, |c| c.cursor).min(chars);
    let mut caret_x = 0.0;
    if let Some((text, pos, colour)) = &laid_out {
        let clip = input.expand2(Vec2::new(0.0, 4.0));
        // The selection sits under the glyphs, so it never hides them.
        if let Some((start, end)) = cursor.and_then(|c| c.selection) {
            let fill = content_colour(ui, palette, rgb(palette.m3.secondary_container));
            let selection = caret_span(text, *pos, input, start, end);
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
        record_geometry(ui, label, rect, caret_xs);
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

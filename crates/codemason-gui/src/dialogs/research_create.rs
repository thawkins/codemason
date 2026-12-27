//! The Research menu's Create dialog: one short screen that starts a run.
//!
//! The Research tab's **Create** (and the native menu's **Research > Create**)
//! opens it ([`open`]). [`show`] draws a Material dialog with what a run is
//! about, top to bottom: the research type as a row of choice cards, the topic,
//! the depth with what the run can cost, the time span with the date it reaches
//! back to, and under **Options** the names to compare or record, the project's
//! files and the item's name (suggested from the topic until the reader types
//! one, [`suggest_research_name`]).
//!
//! Every other option of `/research create` works when it is typed. The dialog
//! neither shows nor sends them, so what the configuration sets for them
//! applies; the cost line is made from the same configuration
//! ([`CreateContext::cost_line`]).
//!
//! Words in the topic can hint at another type ([`suggest_kind`]). The hint is
//! a line with a button; the type changes only when the reader changes it. A
//! field that a type does not show keeps what was typed and is not sent.
//!
//! Start (or Ctrl+Enter) closes the dialog and hands the shell the values.
//! Enter alone starts nothing (R-38): a run can take many minutes and cost real
//! money. The shell passes the values ([`ResearchCreate`]) to
//! [`App::research_create_from_menu`](codemason_app_core::app::App::research_create_from_menu),
//! the same backend `/research create` reaches, as values rather than as
//! command text. Start stays disabled until there is a topic and a well-formed
//! name and no field holds what the run would refuse or cut; the footer says
//! what to do and its button leads to the field.
//!
//! Cancel, Esc or a click outside closes it and runs nothing. While it is open
//! the shell sends no keys or menu commands to the App ([`is_open`]), so
//! typing goes to the fields.
//!
//! What has been typed is GUI state (egui memory), not App state: no other
//! frontend draws this dialog.
//!
//! Dependencies: `egui`, `chrono` (the clock of the time span),
//! `codemason-app-core` (the values, the hint and the lines' texts), and this
//! crate's Material components and palette.

use std::sync::{Arc, Mutex, PoisonError};

use chrono::{DateTime, Utc};
use codemason_app_core::app::research_menu::{
    Choice, CreateContext, ResearchCreate, ResearchKind, cutoff_line, suggest_kind,
    suggest_research_name, valid_research_name,
};
use egui::{Align, Align2, Id, Layout, Vec2};

use crate::dialogs::{Headline, material_modal_framed};
use crate::material::FOCUS_RING_ROOM;
use crate::material::button::{self, ButtonKind, button, focusable_small_button};
use crate::material::checkbox::{self, checkbox};
use crate::material::choice_card::choice_cards;
use crate::material::dialog::dialog_error;
use crate::material::editable::{chip_input_checked, clear_draft, commit_draft};
use crate::material::list::{Disclosure, dense_item};
use crate::material::segmented::segmented_field;
use crate::material::select::select_sized;
use crate::material::text_field::{
    self, outlined_text_area, outlined_text_field_placeholder, outlined_text_field_with_id,
    text_area_height,
};
use crate::metrics::{space, text_size};
use crate::palette::{Palette, rgb};

/// Title of the dialog, also its accessible name.
pub const RESEARCH_CREATE_TITLE: &str = "Create research";

/// Accessible name of the row of type cards.
pub const TYPE_LABEL: &str = "Research type";

/// The types with their cards' texts, left to right.
pub const TYPE_CARDS: [(ResearchKind, &str, &str); 3] = [
    (
        ResearchKind::Report,
        "Report",
        "What is known about a topic?",
    ),
    (
        ResearchKind::Compare,
        "Comparison",
        "Which option should I choose?",
    ),
    (
        ResearchKind::Track,
        "Tracker",
        "What changed since last run?",
    ),
];

/// Label of the topic field, also its accessible name.
pub const TOPIC_LABEL: &str = "Topic";

/// Supporting text under the topic field, where the type hint goes too.
const TOPIC_HINT: &str = "What to research, in your own words";

/// Label of the depth segments.
pub const DEPTH_LABEL: &str = "Depth";

/// The depth segments, in the order of [`Choice::Depth`]'s values.
const DEPTHS: [&str; 3] = ["Shallow", "Standard", "Deep"];

/// Label of the time span dropdown, also its accessible name.
pub const PUBLISHED_LABEL: &str = "Published";

/// The time spans on offer: what each reads and the `--age` it sends.
const SPANS: [(&str, &str); 6] = [
    ("Any time", ""),
    ("Last 7 days", "7d"),
    ("Last 30 days", "30d"),
    ("Last 3 months", "3m"),
    ("Last 6 months", "6m"),
    ("Last year", "1y"),
];

/// The last entry of the time span dropdown, which opens a field for one.
const CUSTOM_SPAN: &str = "Custom";

/// Label of the custom time span's field, also its accessible name.
pub const CUSTOM_SPAN_LABEL: &str = "Time span";

/// Placeholder of the custom time span's field.
const CUSTOM_SPAN_EXAMPLE: &str = "45d";

/// What the custom time span's field asks for while it is empty.
const CUSTOM_SPAN_ASK: &str = "Enter a time span, such as 45d";

/// The disclosure over the fields most runs leave alone.
pub const OPTIONS_LABEL: &str = "Options";

/// Label of a comparison's options, also the field's accessible name.
pub const ALTERNATIVES_LABEL: &str = "Alternatives";

/// Label of what a comparison compares on, also the field's accessible name.
pub const PROPERTIES_LABEL: &str = "Properties";

/// Label of what a tracker records, also the field's accessible name.
pub const DETAILS_LABEL: &str = "Details to record";

/// Label of the switch that adds the project's files to a report's sources.
pub const PROJECT_FILES_LABEL: &str = "Also search this project's files";

/// Label of the checkbox that turns the rules of sites off for the run.
pub const SITE_RULES_LABEL: &str = "Ignore sites' robots.txt and agents.txt";

/// Label of the name field, also its accessible name.
pub const NAME_LABEL: &str = "Name";

/// Supporting text beside the name field.
const NAME_HINT: &str =
    "Folder of the results.\n3 to 64 lowercase letters, digits and hyphens, letter first.";

/// The button that starts the run. It is not just "Create": the ribbon's
/// Research tab keeps its own Create button behind the dialog, and two buttons
/// with one accessible name are ambiguous to a screen reader as well as to a
/// test.
pub const OK_CREATE: &str = "Start research";

/// The button beside the footer's message that leads to the field it is about.
pub const SHOW_PROBLEM: &str = "Show";

/// The button that closes the dialog without starting anything.
pub const CANCEL_CREATE: &str = "Cancel";

/// The dialog's keyboard hint: the keys it answers.
const HINT: &str = "Ctrl+Enter start  Esc cancel";

/// Width of the dialog, in points.
const WIDTH: f32 = 720.0;

/// Height of a window that is too low for the cards' texts, in points.
const LOW_WINDOW: f32 = 560.0;

/// The most lines the topic area grows to; longer text scrolls inside it.
const TOPIC_LINES: usize = 3;

/// Height kept for the line under the topic, with the hint's button or without.
const HINT_ROW: f32 = 24.0;

/// Width of the time span dropdown, in points; its line or its custom field
/// has the rest of the row.
const PUBLISHED_WIDTH: f32 = 240.0;

/// Room of the scroll bar in the padding beside the fields, in points.
const BAR_ROOM: f32 = 16.0;

/// Opacity of a scroll bar that nobody points at: it says that there is more.
pub(super) const DORMANT_BAR: f32 = 0.6;

/// Indent of a supporting line, in points: that of a field's supporting text.
const SUPPORTING_INDENT: f32 = 16.0;

/// The scroll area of the fields.
const FIELDS: &str = "codemason_research_create_fields";

/// The dialog while it is open.
#[derive(Default)]
struct Form {
    /// The values typed so far.
    create: ResearchCreate,
    /// The configuration the cost line is made from.
    context: CreateContext,
    /// Whether the reader typed a name, which ends the suggestion.
    named: bool,
    /// Whether the time span is typed rather than picked.
    custom_span: bool,
    /// Whether the Options are folded away.
    options_closed: bool,
    /// The field to put the keyboard on, and in view, at the next chance.
    focus: Option<Field>,
}

/// The form, shared so that a frame borrows it rather than copying every field
/// out of egui memory and back (R-28).
type SharedForm = Arc<Mutex<Form>>;

/// The fields a problem can lead to.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Field {
    Topic,
    Span,
    Alternatives,
    Properties,
    Name,
}

impl Field {
    /// The field's editor id. It does not come from the label, which another
    /// dialog's field can share ("Name").
    fn id(self) -> Id {
        let name = match self {
            Self::Topic => "topic",
            Self::Span => "span",
            Self::Alternatives => "alternatives",
            Self::Properties => "properties",
            Self::Name => "name",
        };
        Id::unique("codemason_research_create_field").with(name)
    }

    /// Whether the field is one of the Options.
    fn is_option(self) -> bool {
        match self {
            Self::Topic | Self::Span => false,
            Self::Alternatives | Self::Properties | Self::Name => true,
        }
    }
}

/// What keeps Start disabled, for the footer.
struct Problem {
    /// The field it is about.
    field: Field,
    /// What to do about it.
    text: String,
    /// Whether something is wrong rather than not filled in yet.
    wrong: bool,
}

impl Problem {
    fn new(field: Field, text: &str, wrong: bool) -> Self {
        Self {
            field,
            text: text.to_string(),
            wrong,
        }
    }
}

impl Form {
    /// What keeps Start disabled.
    fn problem(&self) -> Option<Problem> {
        let create = &self.create;
        let wrong = |field, text: &str| Some(Problem::new(field, text, true));
        // What is not filled in yet is not a mistake.
        let missing = |field, text: &str| Some(Problem::new(field, text, false));
        let span = create.text("--age");
        if self.custom_span && span.trim().is_empty() {
            return missing(Field::Span, "Enter a time span.");
        }
        if self.custom_span && cutoff_line(span, Utc::now()).is_err() {
            return wrong(Field::Span, "Check the time span.");
        }
        if let Some(over) = create.alternatives_over() {
            let plural = if over == 1 { "" } else { "s" };
            let text = format!("Remove {over} alternative{plural}.");
            return wrong(Field::Alternatives, &text);
        }
        if let Some(over) = create.details_over() {
            let plural = if over == 1 { "" } else { "s" };
            return wrong(Field::Properties, &format!("Remove {over} detail{plural}."));
        }
        if self.has_bad_name() {
            return wrong(Field::Name, "Check the name.");
        }
        // Nothing is said about a blank form.
        match (
            create.topic.trim().is_empty(),
            create.name.trim().is_empty(),
        ) {
            (true, false) => missing(Field::Topic, "Enter a topic."),
            (false, true) => missing(Field::Name, "Enter a name."),
            (true, true) | (false, false) => None,
        }
    }

    /// Whether a name is typed that no item can have.
    fn has_bad_name(&self) -> bool {
        !self.create.name.trim().is_empty() && !valid_research_name(&self.create.name)
    }

    /// Whether the run can start.
    fn is_ready(&self) -> bool {
        self.problem().is_none() && !self.create.topic.trim().is_empty()
    }

    /// Put the keyboard on `field` at the next chance.
    fn lead_to(&mut self, field: Field) {
        self.focus = Some(field);
        self.options_closed &= !field.is_option();
    }
}

/// The egui memory slot of the form; present while the dialog is open.
fn form_id() -> Id {
    Id::unique("codemason_research_create_dialog")
}

/// Open the Create dialog with every field empty and the topic focused.
///
/// # Arguments
///
/// * `ctx` - the window's context.
/// * `context` - the configuration the run will use
///   ([`App::research_create_context`](codemason_app_core::app::App::research_create_context)).
pub fn open(ctx: &egui::Context, context: CreateContext) {
    for field in [Field::Alternatives, Field::Properties] {
        clear_draft(ctx, field.id());
    }
    let form = Form {
        context,
        focus: Some(Field::Topic),
        ..Form::default()
    };
    ctx.data_mut(|d| d.insert_temp(form_id(), Arc::new(Mutex::new(form))));
}

/// Whether the Create dialog is open.
///
/// # Arguments
///
/// * `ctx` - the window's context.
#[must_use]
pub fn is_open(ctx: &egui::Context) -> bool {
    ctx.data(|d| d.get_temp::<SharedForm>(form_id())).is_some()
}

/// Close the dialog without doing anything, as Escape does.
pub(super) fn close(ctx: &egui::Context) {
    ctx.data_mut(|d| d.remove::<SharedForm>(form_id()));
}

/// Draw the dialog while it is open.
///
/// # Arguments
///
/// * `ctx` - the frame's context.
/// * `palette` - the colours.
///
/// # Returns
///
/// The values to start a run with when Start was chosen this frame (the dialog
/// is then closed), else `None`.
#[must_use = "the values must be run"]
pub fn show(ctx: &egui::Context, palette: &Palette) -> Option<ResearchCreate> {
    show_at(ctx, palette, Utc::now())
}

/// [`show`] at the time `now`, which the time span is counted back from, so
/// that a test or a picture does not depend on the day it is made.
#[doc(hidden)]
#[must_use = "the values must be run"]
pub fn show_at(
    ctx: &egui::Context,
    palette: &Palette,
    now: DateTime<Utc>,
) -> Option<ResearchCreate> {
    let shared = ctx.data(|d| d.get_temp::<SharedForm>(form_id()))?;
    let mut guard = shared.lock().unwrap_or_else(PoisonError::into_inner);
    let mut frame = Frame {
        form: &mut guard,
        ok: false,
        cancel: false,
    };
    // A fixed headline and footer around a body that scrolls in the room
    // between them (R-43): Start and Cancel stay on screen at any window size.
    let (modal, _) = material_modal_framed(
        ctx,
        palette,
        "codemason_research_create_modal",
        RESEARCH_CREATE_TITLE,
        WIDTH,
        Headline::Plain,
        &mut frame,
        |ui, frame| {
            scrolled(ui, FIELDS, |ui| body(ui, palette, frame.form, now));
        },
        |ui, frame| footer(ui, palette, frame),
    );
    let Frame { form, ok, cancel } = frame;
    let start = ok && {
        // Ctrl+Enter leaves the name being typed in its field.
        if form.create.kind == ResearchKind::Compare {
            commit_draft(ctx, Field::Alternatives.id(), &mut form.create.alternatives);
        }
        if form.create.kind != ResearchKind::Report {
            commit_draft(ctx, Field::Properties.id(), &mut form.create.properties);
        }
        form.is_ready()
    };
    // Esc or a click outside cancels too.
    if !(start || cancel || modal.should_close()) {
        return None;
    }
    let chosen = start.then(|| std::mem::take(&mut form.create));
    drop(guard);
    self::close(ctx);
    chosen
}

/// Draw `add` in a scroll area whose bar has the dialog's padding for itself, so
/// that the fields end where the footer's buttons do, with a bar or without.
/// `id_salt` keeps the place scrolled to. The bar shows whenever there is more
/// than fits, and a widget that the keyboard moves to scrolls into view.
pub(super) fn scrolled(ui: &mut egui::Ui, id_salt: &str, add: impl FnOnce(&mut egui::Ui)) {
    let width = ui.available_width();
    let mut rect = ui.available_rect_before_wrap();
    rect.max.x += BAR_ROOM;
    let mut wide = ui.new_child(egui::UiBuilder::new().max_rect(rect));
    let mut clip = wide.clip_rect();
    clip.max.x = clip.max.x.max(rect.right());
    wide.set_clip_rect(clip);
    let scroll = &mut wide.spacing_mut().scroll;
    scroll.floating_allocated_width = 0.0;
    scroll.dormant_handle_opacity = DORMANT_BAR;
    egui::ScrollArea::vertical()
        .id_salt(id_salt)
        .max_height(rect.height())
        // Else the area is as narrow as the fields, and its bar over their end.
        .auto_shrink([false, true])
        .show(&mut wide, |ui| {
            ui.set_max_width(width);
            follow_focus(ui, add);
        });
    let drawn = Vec2::new(width, wide.min_rect().height());
    ui.allocate_exact_size(drawn, egui::Sense::hover());
}

/// Draw `add`, and when the keyboard has moved to one of its widgets, scroll
/// that into view. One that the pointer went to is in view already, and one on
/// another layer, such as an open menu, is not in this list.
fn follow_focus(ui: &mut egui::Ui, add: impl FnOnce(&mut egui::Ui)) {
    let ctx = ui.ctx().clone();
    let layer = ui.layer_id();
    let drawn = |id| {
        ctx.viewport(|v| {
            let widget = v.this_pass.widgets.get(id);
            widget.filter(|w| w.layer_id == layer).map(|w| w.rect)
        })
    };
    let focused = || ctx.memory(egui::Memory::focused);
    // The headline's button is drawn before these widgets, the footer's after.
    let headline = focused().filter(|id| drawn(*id).is_some());
    add(ui);
    let now = focused();
    let last = ui.scope_id().with("last_focus");
    let before = ctx.data_mut(|d| {
        let before = d.get_temp::<Option<egui::Id>>(last).flatten();
        d.insert_temp(last, now);
        before
    });
    let by_pointer = ctx.input(|i| i.pointer.any_down() || i.pointer.any_released());
    if now != before
        && now != headline
        && !by_pointer
        && let Some(rect) = now.and_then(drawn)
    {
        ui.scroll_to_rect(rect.expand(space::MD), None);
    }
}

/// What the dialog's body and footer both change in a frame.
struct Frame<'a> {
    form: &'a mut Form,
    /// Whether Start was pressed (or Ctrl+Enter) with the values usable.
    ok: bool,
    /// Whether Cancel was pressed.
    cancel: bool,
}

/// Draw the fields, from the type down to the Options.
fn body(ui: &mut egui::Ui, palette: &Palette, form: &mut Form, now: DateTime<Utc>) {
    // A supporting line belongs to the field right above it.
    ui.spacing_mut().item_spacing.y = space::XS;
    // The focus ring of a card is drawn outside it.
    ui.add_space(FOCUS_RING_ROOM);
    let mut chosen = TYPE_CARDS
        .iter()
        .position(|(kind, ..)| *kind == form.create.kind)
        .unwrap_or(0);
    let cards = TYPE_CARDS.map(|(_, title, body)| (title, body));
    let id = Id::unique("codemason_research_create_type");
    let low = ui.ctx().content_rect().height() < LOW_WINDOW;
    choice_cards(ui, palette, id, TYPE_LABEL, &cards, low, &mut chosen);
    form.create.kind = TYPE_CARDS[chosen].0;
    ui.add_space(space::MD);

    let height = text_area_height(ui, &form.create.topic, TOPIC_LINES);
    let topic = outlined_text_area(
        ui,
        palette,
        Field::Topic.id(),
        TOPIC_LABEL,
        &mut form.create.topic,
        height,
        None,
        false,
    );
    ui.ctx()
        .accesskit_node_builder(topic.id, |node| node.set_description(TOPIC_HINT));
    reveal(form, Field::Topic, &topic);
    if !form.named {
        form.create.name = suggest_research_name(&form.create.topic);
    }
    topic_line(ui, palette, form, low);

    depth(ui, palette, form);
    ui.add_space(space::SM);
    published(ui, palette, form, now);

    let disclosure = if form.options_closed {
        Disclosure::Collapsed
    } else {
        Disclosure::Expanded
    };
    let width = ui.available_width();
    // The box is beside the heading, because an empty comparison has no row to
    // spare in the normal window.
    let heading = if form.options_closed {
        width
    } else {
        PUBLISHED_WIDTH
    };
    let row = ui.scope(|ui| {
        ui.set_max_width(heading);
        dense_item(ui, palette, 0.0, disclosure, None, OPTIONS_LABEL, &[])
    });
    if !form.options_closed {
        site_rules(
            ui,
            palette,
            form,
            row.response.rect,
            width - heading - space::MD,
        );
    }
    if row.inner.clicked() {
        form.options_closed = !form.options_closed;
    }
    if !form.options_closed {
        ui.add_space(space::XS);
        options(ui, palette, form);
    }
}

/// Draw the box that turns the rules of sites off, `width` wide, to the right of
/// `heading`. It takes no room below the heading.
fn site_rules(
    ui: &mut egui::Ui,
    palette: &Palette,
    form: &mut Form,
    heading: egui::Rect,
    width: f32,
) {
    let size = Vec2::new(width, checkbox::HEIGHT);
    let left = egui::pos2(heading.right() + space::MD, heading.center().y);
    let place = Align2::LEFT_CENTER.anchor_size(left, size);
    let mut ui = ui.new_child(egui::UiBuilder::new().max_rect(place));
    let on = form.create.is_on("--ignore-site-rules");
    if checkbox(&mut ui, palette, on, SITE_RULES_LABEL).clicked() {
        form.create.set_on("--ignore-site-rules", !on);
    }
}

/// Give `drawn`, the editor of `field`, the keyboard and bring it into view
/// when the form asks for it.
fn reveal(form: &mut Form, field: Field, drawn: &egui::Response) {
    if form.focus == Some(field) {
        form.focus = None;
        drawn.request_focus();
        // The first focus, on the topic, must not scroll the cards away.
        if field != Field::Topic {
            drawn.scroll_to_me(Some(Align::Center));
        }
    }
}

/// [`reveal`] for a field of names, whose component keeps its response.
fn reveal_names(ui: &egui::Ui, form: &mut Form, field: Field) {
    if let Some(drawn) = ui.ctx().read_response(field.id()) {
        reveal(form, field, &drawn);
    }
}

/// Draw the line under the topic: the type its words hint at, or what the
/// field is for. Both take the same room, so nothing below moves; in a `low`
/// window the room goes to the depth and its cost until there is a hint.
fn topic_line(ui: &mut egui::Ui, palette: &Palette, form: &mut Form, low: bool) {
    let hinted = suggest_kind(&form.create.topic).filter(|kind| *kind != form.create.kind);
    if low && hinted.is_none() {
        return;
    }
    let size = Vec2::new(ui.available_width(), HINT_ROW);
    ui.allocate_ui_with_layout(size, Layout::left_to_right(Align::Center), |ui| {
        ui.set_min_size(size);
        ui.spacing_mut().item_spacing.x = space::SM;
        ui.add_space(SUPPORTING_INDENT);
        let (text, switch) = match hinted {
            None | Some(ResearchKind::Report) => {
                line(ui, palette, TOPIC_HINT);
                return;
            }
            Some(ResearchKind::Compare) => ("Looks like a comparison.", "Switch to Comparison"),
            Some(ResearchKind::Track) => ("Looks like a tracker.", "Switch to Tracker"),
        };
        ui.label(
            egui::RichText::new(text)
                .size(text_size::BODY)
                .color(rgb(palette.m3.on_surface)),
        );
        if focusable_small_button(ui, palette, switch, None).clicked() {
            form.create.kind = hinted.unwrap_or_default();
            // The button goes away with the hint; the keyboard must not.
            form.focus = Some(Field::Topic);
            ui.ctx().request_repaint();
        }
    });
}

/// Supporting text, in the error colour when `error`.
fn small(palette: &Palette, text: &str, error: bool) -> egui::RichText {
    let colour = if error {
        palette.m3.error
    } else {
        palette.m3.on_surface_variant
    };
    let text = egui::RichText::new(text).size(text_size::SMALL);
    text.color(rgb(colour))
}

/// Draw one line of supporting text, cut at the end of the row.
pub(super) fn line(ui: &mut egui::Ui, palette: &Palette, text: &str) {
    ui.add(egui::Label::new(small(palette, text, false)).truncate());
}

/// Draw supporting text that can take up to three lines in a narrow window. Any
/// more, as an error that quotes a long value has, is cut.
pub(super) fn wrapped(ui: &mut egui::Ui, palette: &Palette, text: &str, error: bool) {
    let mut job = egui::text::LayoutJob::default();
    let valign = Align::Center;
    let font = egui::FontSelection::Default;
    small(palette, text, error).append_to(&mut job, ui.style(), font, valign);
    job.wrap.max_rows = 3;
    ui.add(egui::Label::new(job).wrap());
}

/// Draw supporting text beside a field, level with it, which takes less height
/// than under it.
fn beside(ui: &mut egui::Ui, palette: &Palette, text: &str, error: bool) {
    let size = Vec2::new(ui.available_width(), text_field::HEIGHT);
    ui.allocate_ui_with_layout(size, Layout::left_to_right(Align::Center), |ui| {
        ui.set_min_size(size);
        wrapped(ui, palette, text, error);
    });
}

/// Draw the depth segments over the line that says what the run can cost.
fn depth(ui: &mut egui::Ui, palette: &Palette, form: &mut Form) {
    let values = Choice::Depth.values();
    let default = Choice::Depth.default_value();
    let typed = form.create.text("--depth");
    let current = if typed.is_empty() { default } else { typed };
    let mut index = values.iter().position(|v| *v == current).unwrap_or(0);
    // The segments move in the frame of the click and the line in the next.
    let cost = form.context.cost_line(&form.create);
    if segmented_field(ui, palette, DEPTH_LABEL, &DEPTHS, &mut index, Some(&cost)).changed() {
        let value = values.get(index).copied().unwrap_or(default);
        // The depth a run has anyway is the flag left out, as when it is typed.
        *form.create.text_mut("--depth") = if value == default { "" } else { value }.to_string();
        ui.ctx().request_repaint();
    }
}

/// Draw the time span: the dropdown and, beside it, the date it reaches back to
/// or the field of a custom one with that date under it.
fn published(ui: &mut egui::Ui, palette: &Palette, form: &mut Form, now: DateTime<Utc>) {
    let mut names = SPANS.map(|(name, _)| name).to_vec();
    names.push(CUSTOM_SPAN);
    let custom = SPANS.len();
    let age = form.create.text("--age");
    let mut index = if form.custom_span {
        custom
    } else {
        SPANS.iter().position(|(_, span)| *span == age).unwrap_or(0)
    };
    // Half a label's height of its border label sits above the dropdown.
    ui.add_space(space::XS);
    ui.horizontal_top(|ui| {
        ui.spacing_mut().item_spacing.x = space::MD;
        let width = PUBLISHED_WIDTH;
        let id = Id::unique("codemason_research_create_published");
        if select_sized(ui, palette, id, PUBLISHED_LABEL, width, &names, &mut index).changed() {
            form.custom_span = index == custom;
            if let Some((_, span)) = SPANS.get(index) {
                *form.create.text_mut("--age") = (*span).to_string();
            } else {
                form.focus = Some(Field::Span);
            }
        }
        if form.custom_span {
            ui.vertical(|ui| custom_span(ui, palette, form, now));
        } else if let Ok(text) = cutoff_line(form.create.text("--age"), now) {
            beside(ui, palette, &text, false);
            repaint_at_midnight(ui.ctx(), now);
        }
    });
}

/// Draw the field of a custom time span over its date, or over what is wrong
/// with it.
fn custom_span(ui: &mut egui::Ui, palette: &Palette, form: &mut Form, now: DateTime<Utc>) {
    let text = form.create.text_mut("--age");
    let line_of = |text: &str| {
        if text.trim().is_empty() {
            // Nothing typed yet is not a mistake.
            (CUSTOM_SPAN_ASK.to_string(), false)
        } else {
            let line = cutoff_line(text, now);
            let error = line.is_err();
            (line.unwrap_or_else(|error| error), error)
        }
    };
    let (_, error) = line_of(text);
    let response = outlined_text_field_placeholder(
        ui,
        palette,
        Field::Span.id(),
        CUSTOM_SPAN_LABEL,
        text,
        CUSTOM_SPAN_EXAMPLE,
        None,
        error,
    );
    let (line, error) = line_of(text);
    reveal(form, Field::Span, &response);
    ui.ctx()
        .accesskit_node_builder(response.id, |node| node.set_description(line.as_str()));
    ui.horizontal(|ui| {
        ui.spacing_mut().item_spacing.x = 0.0;
        ui.add_space(SUPPORTING_INDENT);
        ui.vertical(|ui| wrapped(ui, palette, &line, error));
    });
    repaint_at_midnight(ui.ctx(), now);
}

/// Ask for a frame when the date changes, for a dialog left open: the run
/// counts days in UTC, and so does the line.
fn repaint_at_midnight(ctx: &egui::Context, now: DateTime<Utc>) {
    let midnight = now
        .date_naive()
        .succ_opt()
        .and_then(|day| day.and_hms_opt(0, 0, 0));
    let wait = midnight.and_then(|midnight| (midnight - now.naive_utc()).to_std().ok());
    if let Some(wait) = wait {
        ctx.request_repaint_after(wait);
    }
}

/// Draw the fields under **Options**: those the type takes, and the name.
fn options(ui: &mut egui::Ui, palette: &Palette, form: &mut Form) {
    let kind = form.create.kind;
    if kind == ResearchKind::Compare {
        names(
            ui,
            palette,
            Field::Alternatives,
            ALTERNATIVES_LABEL,
            form.create.alternatives_problem(),
            "Names to compare, Enter after each.",
            "Leave empty and the run finds them.",
            &mut form.create.alternatives,
        );
        reveal_names(ui, form, Field::Alternatives);
    }
    let properties = match kind {
        ResearchKind::Report => None,
        ResearchKind::Compare => {
            Some((PROPERTIES_LABEL, "What to compare them on, such as price."))
        }
        ResearchKind::Track => Some((
            DETAILS_LABEL,
            "Facts to record for each item, such as price.",
        )),
    };
    match properties {
        None => {
            let on = form.create.is_on("--use-local");
            if checkbox(ui, palette, on, PROJECT_FILES_LABEL).clicked() {
                form.create.set_on("--use-local", !on);
            }
            ui.add_space(space::SM);
        }
        Some((label, hint)) => {
            let problem = form.create.properties_problem();
            let values = &mut form.create.properties;
            let empty = "Leave empty and the run chooses them.";
            let field = Field::Properties;
            names(ui, palette, field, label, problem, hint, empty, values);
            reveal_names(ui, form, Field::Properties);
        }
    }

    ui.horizontal_top(|ui| {
        ui.spacing_mut().item_spacing.x = space::MD;
        let size = Vec2::new((ui.available_width() - space::MD) / 2.0, text_field::HEIGHT);
        let column = Layout::top_down(Align::Min);
        ui.allocate_ui_with_layout(size, column, |ui| name(ui, palette, form));
        let bad = form.has_bad_name();
        beside(ui, palette, NAME_HINT, bad);
    });
}

/// Draw the field of the item's name.
fn name(ui: &mut egui::Ui, palette: &Palette, form: &mut Form) {
    let bad = form.has_bad_name();
    let name = outlined_text_field_with_id(
        ui,
        palette,
        Field::Name.id(),
        NAME_LABEL,
        &mut form.create.name,
        None,
        bad,
    );
    ui.ctx()
        .accesskit_node_builder(name.id, |node| node.set_description(NAME_HINT));
    reveal(form, Field::Name, &name);
    // A name typed by the reader is theirs: the topic no longer rewrites it.
    form.named |= name.changed();
}

/// Draw a field of names as chips, over its hint (and what leaving it empty
/// means) or what is wrong with them.
#[allow(clippy::too_many_arguments)]
fn names(
    ui: &mut egui::Ui,
    palette: &Palette,
    field: Field,
    label: &str,
    problem: Option<String>,
    hint: &str,
    when_empty: &str,
    values: &mut Vec<String>,
) {
    let supporting = problem.as_deref().unwrap_or(hint);
    let error = problem.is_some();
    if chip_input_checked(
        ui,
        palette,
        field.id(),
        label,
        values,
        Some(supporting),
        Some(when_empty),
        error,
    ) {
        // The cost line above and the problem count the new names.
        ui.ctx().request_repaint();
    }
    ui.add_space(space::SM);
}

/// Draw the footer: what keeps Start disabled, or the keys, and the buttons.
///
/// The message shares the buttons' row, so it takes no room of its own when it
/// comes and goes.
fn footer(ui: &mut egui::Ui, palette: &Palette, frame: &mut Frame<'_>) {
    let problem = frame.form.problem();
    let ready = frame.form.is_ready();
    ui.add_space(space::SM);
    ui.horizontal(|ui| {
        ui.spacing_mut().item_spacing.x = space::SM;
        let buttons = [CANCEL_CREATE, OK_CREATE].map(|label| button::width(ui, label));
        let room = ui.available_width() - buttons.iter().sum::<f32>() - space::SM - space::SM;
        let size = Vec2::new(room.max(0.0), button::HEIGHT);
        ui.allocate_ui_with_layout(size, Layout::left_to_right(Align::Center), |ui| {
            ui.set_min_size(size);
            match problem {
                None => line(ui, palette, HINT),
                Some(problem) => {
                    if problem.wrong {
                        dialog_error(ui, palette, &problem.text);
                    } else {
                        line(ui, palette, &problem.text);
                    }
                    if focusable_small_button(ui, palette, SHOW_PROBLEM, None).clicked() {
                        frame.form.lead_to(problem.field);
                        ui.ctx().request_repaint();
                    }
                }
            }
        });
        // In reading order, which is also the order of the Tab key.
        frame.cancel = button(ui, palette, ButtonKind::Text, None, CANCEL_CREATE).clicked();
        let start = ui
            .add_enabled_ui(ready, |ui| {
                button(ui, palette, ButtonKind::Filled, None, OK_CREATE)
            })
            .inner;
        // Ctrl+Enter starts the run; Enter alone does not (R-38).
        let keys = ui.input(|i| i.key_pressed(egui::Key::Enter) && i.modifiers.command);
        frame.ok = (start.clicked() || keys) && ready;
    });
}

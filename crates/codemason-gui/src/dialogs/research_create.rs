//! The Research menu's Create dialog: the options `/research create` takes,
//! asked for instead of typed.
//!
//! The Research tab's **Create** (and the native menu's **Research > Create**)
//! opens it ([`open`]). [`show`] draws a Material dialog whose first screen is
//! what most runs set (R-36): **Topic** (multi-line), **Name** (suggested from
//! the topic until the reader types one, [`suggest_research_name`]), and the
//! four [`PRIMARY_OPTIONS`] - Depth, Tier, Mode, Format - whose hints say what
//! each value does. Every other option is under **Advanced**: one Material tab
//! per option group ([`GROUPS`]), so the dialog is still the command's whole
//! option list: an option added to [`CREATE_OPTIONS`] appears here without the
//! dialog being edited. A tab carries a badge (R-37): an error badge when one
//! of its fields holds a value the command would refuse, otherwise how many of
//! its fields hold a value. The error line under the fields is a link: it opens
//! the tab of the field it is about and focuses that field.
//!
//! A model option is a dropdown over the configured models, and a blank field
//! shows the value the configuration gives it as placeholder text while it is
//! focused ([`CreateContext`], read when the dialog opens).
//!
//! Start (or Ctrl+Enter) closes it and hands the shell the values. Enter alone
//! starts nothing (R-38): a run can take many minutes and cost real money, and
//! Enter in one of thirty fields is too easy a way to start one. Topic and
//! Brief are multi-line, so Enter there is a new line. The shell passes the
//! values ([`ResearchCreate`]) to
//! [`App::research_create_from_menu`](codemason_app_core::app::App::research_create_from_menu) -
//! the same backend `/research create`
//! reaches, with every option as a value rather than as command text, so a
//! topic that carries quotes or a leading `--` is exactly the topic it names.
//! The command's own check decides each value: a number field must hold an
//! integer of the width its flag's field takes and a choice must name one of
//! its values, and the dialog marks the field that does not. Ok stays disabled
//! until the name is a well-formed research name and every field - on every
//! tab, not only the one showing - is usable.
//!
//! A blank field is the option left out, never a default filled in here: the
//! run's configured value applies exactly as it does when the flag is omitted,
//! which is what makes the dialog agree with the command line it stands for. An
//! enumerated option ([`Kind::Choice`]) is drawn as a dropdown over exactly the
//! values the command accepts, opened on [`Choice::default_value_in`] - the value
//! the run uses when the flag is not given, which for `--format` is the mode's,
//! because `--mode competitive` produces a comparison table unless a format is
//! named - so the field says what will happen rather than that something will.
//! That value writes nothing: the option stays out of the command while the field
//! holds it, and picking it again after another value is how a pick is taken back.
//! A value the mode's default makes explicit (`report` under competitive mode) is
//! written, because omitting the flag there produces the comparison table instead.
//!
//! A repeatable option (`--from-url`, `--from-file`) takes several values in
//! one field, separated by commas: the dialog shows one field per flag, so a
//! second URL is written beside the first rather than in a field of its own.
//!
//! Cancel, Esc or a click outside closes it and runs nothing. While it is open
//! the shell sends no keys or menu commands to the App ([`is_open`]), so
//! typing goes to the fields.
//!
//! Whether it is open, what has been typed and which tab is showing are GUI
//! state (egui memory), not App state: no other frontend draws this dialog.
//!
//! Dependencies: `egui`, `codemason-app-core` (the option list and the name
//! rule), and this crate's Material components and palette.

use std::sync::Arc;

use codemason_app_core::app::research_menu::{
    CREATE_OPTIONS, Choice, CreateContext, GROUPS, Kind, OptionSpec, PRIMARY_OPTIONS,
    ResearchCreate, suggest_research_name, valid_research_name,
};
use egui::Id;

use crate::dialogs::material_modal_framed;
use crate::material::badge::BadgeTone;
use crate::material::button::{ButtonKind, button};
use crate::material::checkbox::checkbox_row;
use crate::material::dialog::dialog_actions;
use crate::material::editable::chip_input;
use crate::material::list::{Disclosure, dense_item};
use crate::material::segmented::segmented_field;
use crate::material::select::select;
use crate::material::tabs::{TabBadge, primary_tabs_badged};
use crate::material::text_field::{
    outlined_text_area, outlined_text_field_placeholder, outlined_text_field_with_id,
};
use crate::metrics::space;
use crate::palette::Palette;

/// Title of the dialog, also its accessible name.
pub const RESEARCH_CREATE_TITLE: &str = "Create research";

/// Label of the name field, also its accessible name.
pub const NAME_LABEL: &str = "Name";

/// Label of the topic field, also its accessible name.
pub const TOPIC_LABEL: &str = "Topic";

/// Supporting text under the name field.
const NAME_HINT: &str = "The run's directory name, suggested from the topic: 3-64 lowercase \
                         letters, digits and -, starting with a letter";

/// The disclosure that opens every option beyond the first screen (R-36).
pub const ADVANCED_LABEL: &str = "Advanced options";

/// The first entry of a model dropdown: the option left blank.
const DEFAULT_MODEL: &str = "Default";

/// Height of the Topic and Brief areas, in points.
const AREA_HEIGHT: f32 = 76.0;

/// Supporting text under the topic field.
const TOPIC_HINT: &str = "What to research; may be left blank for a run seeded from URLs or files";

/// The open-access option's three segments, in the order `Some(true)`,
/// `Some(false)` and unset are read back.
const TRI_LABELS: [&str; 3] = ["Default", "On", "Off"];

/// The button that starts the run. It is not just "Create": the ribbon's
/// Research tab keeps its own Create button behind the dialog, and two buttons
/// with one accessible name are ambiguous to a screen reader as well as to a
/// test.
pub const OK_CREATE: &str = "Start research";

/// The button that closes the dialog without starting anything.
pub const CANCEL_CREATE: &str = "Cancel";

/// The dialog's keyboard hint: the keys it answers.
const HINT: &str = "Ctrl+Enter start  Esc cancel";

/// Width of the dialog, in points.
const WIDTH: f32 = 620.0;

/// The dialog's values, shared so a frame borrows them rather than copying
/// every field out of egui memory and back (R-28).
type SharedCreate = std::sync::Arc<std::sync::Mutex<ResearchCreate>>;

/// The egui memory slot of the dialog's values; present while it is open.
fn state_id() -> Id {
    Id::unique("codemason_research_create_dialog")
}

/// The egui memory slot set by [`open`] until [`show`] focuses the name field.
fn focus_id() -> Id {
    Id::unique("codemason_research_create_dialog_focus")
}

/// The egui memory slot of what the dialog shows beside its fields.
fn context_id() -> Id {
    Id::unique("codemason_research_create_dialog_context")
}

/// The egui memory slot set once the reader has typed a name of their own,
/// which ends the suggestion from the topic.
fn named_id() -> Id {
    Id::unique("codemason_research_create_dialog_named")
}

/// The egui memory slot of whether Advanced is open.
fn advanced_id() -> Id {
    Id::unique("codemason_research_create_dialog_advanced")
}

/// The egui memory slot of the option group the dialog is showing.
fn tab_id() -> Id {
    Id::unique("codemason_research_create_dialog_tab")
}

/// The editor id of the field that holds `flag`.
///
/// The label alone would be enough while one dialog is open, but a field id
/// derived from the flag cannot collide with another dialog's field that
/// happens to share a label ("Name", "Template").
fn field_id(flag: &str) -> Id {
    Id::unique("codemason_research_create_field").with(flag)
}

/// Open the Create dialog with every field empty, Advanced closed, the topic
/// focused.
///
/// # Arguments
///
/// * `ctx` - the window's context.
/// * `context` - the configured models and blank-field defaults
///   ([`App::research_create_context`](codemason_app_core::app::App::research_create_context)).
pub fn open(ctx: &egui::Context, context: CreateContext) {
    ctx.data_mut(|d| {
        d.insert_temp(state_id(), SharedCreate::default());
        d.insert_temp(context_id(), Arc::new(context));
        d.insert_temp(tab_id(), 0_usize);
        d.insert_temp(focus_id(), true);
        d.insert_temp(named_id(), false);
        d.insert_temp(advanced_id(), false);
    });
}

/// Whether the Create dialog is open.
///
/// # Arguments
///
/// * `ctx` - the window's context.
#[must_use]
pub fn is_open(ctx: &egui::Context) -> bool {
    ctx.data(|d| d.get_temp::<SharedCreate>(state_id()))
        .is_some()
}

/// The label the tri-state segments map onto, for `value`.
///
/// # Arguments
///
/// * `value` - the option's answer, `None` when it is left to the
///   configuration.
#[must_use]
fn tri_index(value: Option<bool>) -> usize {
    match value {
        None => 0,
        Some(true) => 1,
        Some(false) => 2,
    }
}

/// The answer the tri-state segments at `index` name.
///
/// # Arguments
///
/// * `index` - the selected segment.
#[must_use]
fn tri_value(index: usize) -> Option<bool> {
    match index {
        1 => Some(true),
        2 => Some(false),
        _ => None,
    }
}

/// The index in [`Choice::values`] of the option that `raw` names.
///
/// A blank value is the option left out, which the field shows as the value the
/// run uses for it; a value this build does not know (a line hand-written into a
/// recorded run, say) reads back the same way rather than as nothing at all.
///
/// # Arguments
///
/// * `raw` - the value held for the option.
/// * `choice` - the enumerated option.
/// * `default` - the value the run uses when the flag is not given, as
///   [`Choice::default_value_in`] reads it from the rest of the dialog.
#[must_use]
fn choice_index(raw: &str, choice: Choice, default: &str) -> usize {
    let raw = raw.trim();
    if raw.is_empty() {
        return default_choice_index(choice, default);
    }
    choice
        .values()
        .iter()
        .position(|value| *value == raw)
        .unwrap_or_else(|| default_choice_index(choice, default))
}

/// The index in [`Choice::values`] of the value the run uses when the flag is
/// not given.
///
/// # Arguments
///
/// * `choice` - the enumerated option.
/// * `default` - the value the run uses when the flag is not given.
#[must_use]
fn default_choice_index(choice: Choice, default: &str) -> usize {
    choice
        .values()
        .iter()
        .position(|value| *value == default)
        .unwrap_or(0)
}

/// The value the option at `index` writes: the choice's own value, except the
/// one the run already uses, which writes `""` - the option left out, so the
/// command reads exactly as it does without the flag.
///
/// # Arguments
///
/// * `choice` - the enumerated option.
/// * `index` - the selected index in [`Choice::values`].
/// * `default` - the value the run uses when the flag is not given, so a value
///   the mode implies writes nothing while the same value typed under another
///   mode is written.
#[must_use]
fn choice_value(choice: Choice, index: usize, default: &str) -> &'static str {
    let value = choice.values().get(index).copied().unwrap_or_default();
    if value == default { "" } else { value }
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
/// The values to start a run with when Ok was chosen with a usable name and no
/// unusable option this frame (the dialog is then closed), else `None`.
#[must_use = "the values must be run"]
pub fn show(ctx: &egui::Context, palette: &Palette) -> Option<ResearchCreate> {
    let shared = ctx.data(|d| d.get_temp::<SharedCreate>(state_id()))?;
    let mut guard = shared
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner);
    let state = &mut *guard;
    let focused = ctx
        .data_mut(|d| d.remove_temp::<bool>(focus_id()))
        .is_some();
    let tab = ctx
        .data(|d| d.get_temp::<usize>(tab_id()))
        .unwrap_or(0)
        .min(GROUPS.len().saturating_sub(1));
    let context = ctx
        .data(|d| d.get_temp::<Arc<CreateContext>>(context_id()))
        .unwrap_or_default();
    let mut named = ctx.data(|d| d.get_temp::<bool>(named_id()).unwrap_or(false));
    let advanced = ctx.data(|d| d.get_temp::<bool>(advanced_id()).unwrap_or(false));
    // What the body and the footer both change this frame.
    let mut frame = Frame {
        state,
        tab,
        advanced,
        ok: false,
        cancel: false,
    };
    // A fixed headline and footer around a body that scrolls in the room
    // between them (R-43): Start and Cancel stay on screen at any window size
    // and however many options the open group holds, with no estimate of the
    // rest of the dialog's height to drift.
    let (modal, _) = material_modal_framed(
        ctx,
        palette,
        "codemason_research_create_modal",
        RESEARCH_CREATE_TITLE,
        WIDTH,
        None,
        &mut frame,
        |ui, frame| {
            egui::ScrollArea::vertical()
                .id_salt("codemason_research_create_fields")
                .max_height(ui.available_height())
                .show(ui, |ui| {
                    body(ui, palette, frame, focused, &mut named, &context);
                });
        },
        |ui, frame| footer(ui, palette, frame),
    );
    let Frame {
        state,
        tab,
        advanced,
        ok,
        cancel,
    } = frame;
    // Esc or a click outside cancels too.
    if ok || cancel || modal.should_close() {
        let chosen = ok.then(|| std::mem::take(state));
        drop(guard);
        ctx.data_mut(|d| {
            d.remove::<SharedCreate>(state_id());
            d.remove::<Arc<CreateContext>>(context_id());
            d.remove::<usize>(tab_id());
        });
        return chosen;
    }
    drop(guard);
    ctx.data_mut(|d| {
        d.insert_temp(tab_id(), tab);
        d.insert_temp(named_id(), named);
        d.insert_temp(advanced_id(), advanced);
    });
    None
}

/// What the Create dialog's body and footer both change in a frame.
struct Frame<'a> {
    /// The values being edited.
    state: &'a mut ResearchCreate,
    /// The option group on show.
    tab: usize,
    /// Whether the Advanced options are open.
    advanced: bool,
    /// Whether Start was pressed (or Ctrl+Enter) with the values usable.
    ok: bool,
    /// Whether Cancel was pressed.
    cancel: bool,
}

/// Draw the dialog's body: Topic, Name, the primary options, and the
/// Advanced disclosure with its group tabs and the open group's options.
///
/// # Arguments
///
/// * `ui` - the body's scroll area.
/// * `palette` - the colours.
/// * `frame` - the values the body changes.
/// * `focused` - whether to put the keyboard focus on Topic (the first frame).
/// * `named` - whether the reader typed the name (it is then not suggested).
/// * `context` - the configured models and blank-field defaults.
fn body(
    ui: &mut egui::Ui,
    palette: &Palette,
    frame: &mut Frame<'_>,
    focused: bool,
    named: &mut bool,
    context: &CreateContext,
) {
    let state = &mut *frame.state;
    // Topic first (R-36): it is what the run is for, and the name is
    // suggested from it.
    let topic = outlined_text_area(
        ui,
        palette,
        field_id("topic"),
        TOPIC_LABEL,
        &mut state.topic,
        AREA_HEIGHT,
        Some(TOPIC_HINT),
        false,
    );
    if focused {
        topic.request_focus();
    }
    ui.add_space(space::LG);
    if !*named {
        state.name = suggest_research_name(&state.topic);
    }
    // A name that is typed but is not a research name is the error
    // state, not a hint: `/research create` would refuse it.
    let bad_name = !state.name.trim().is_empty() && !valid_research_name(&state.name);
    let name = outlined_text_field_with_id(
        ui,
        palette,
        field_id("name"),
        NAME_LABEL,
        &mut state.name,
        Some(NAME_HINT),
        bad_name,
    );
    // A name typed by the reader is theirs: the topic no longer
    // rewrites it.
    *named |= name.changed();
    ui.add_space(space::LG);
    for spec in CREATE_OPTIONS
        .iter()
        .filter(|spec| PRIMARY_OPTIONS.contains(&spec.flag))
    {
        draw_option(ui, palette, state, spec, context);
        ui.add_space(space::MD);
    }
    let disclosure = if frame.advanced {
        Disclosure::Expanded
    } else {
        Disclosure::Collapsed
    };
    if dense_item(ui, palette, 0.0, disclosure, None, ADVANCED_LABEL, &[]).clicked() {
        frame.advanced = !frame.advanced;
    }
    if frame.advanced {
        ui.add_space(space::SM);
        // One tab per option group, and one row per option of the group
        // on show, drawn from the option list itself so a new flag needs
        // no change here.
        let badges: Vec<Option<TabBadge>> = GROUPS
            .iter()
            .map(|group| group_badge(state, group))
            .collect();
        primary_tabs_badged(ui, palette, GROUPS, &mut frame.tab, &badges);
        ui.add_space(space::LG);
        let group = GROUPS.get(frame.tab).copied().unwrap_or(GROUPS[0]);
        for spec in CREATE_OPTIONS
            .iter()
            .filter(|spec| spec.group == group && !PRIMARY_OPTIONS.contains(&spec.flag))
        {
            draw_option(ui, palette, state, spec, context);
            ui.add_space(space::LG);
        }
    }
}

/// Draw the dialog's footer: the error line, Start and Cancel, and the
/// keyboard hint.
///
/// # Arguments
///
/// * `ui` - the dialog's ui, under the body.
/// * `palette` - the colours.
/// * `frame` - the values the footer reads and the buttons it sets.
fn footer(ui: &mut egui::Ui, palette: &Palette, frame: &mut Frame<'_>) {
    // Ctrl+Enter starts the run; Enter alone does not (R-38).
    let entered = ui.input(|i| i.key_pressed(egui::Key::Enter) && i.modifiers.command);
    // The check covers every tab, not only the group on show: an
    // unusable value stays unusable where it was typed.
    // Checked once a frame: the error line and Ok's state share it.
    // Ok needs what `/research create` needs: a well-formed name and
    // no option holding a value the command would refuse.
    let problem = frame.state.problem_at();
    let ok_ready = valid_research_name(&frame.state.name) && problem.is_none();
    ui.add_space(space::MD);
    if let Some((spec, problem)) = problem {
        // The error line takes the reader to its field (R-37).
        // Bounded: the message quotes the typed value, and a long one must
        // not push Start and Cancel out of the window.
        let line = crate::material::dialog::dialog_error_bounded(
            ui,
            palette,
            "codemason_research_create_error",
            &problem,
        )
        .interact(egui::Sense::click())
        .on_hover_cursor(egui::CursorIcon::PointingHand);
        if line.clicked() {
            if let Some(index) = GROUPS.iter().position(|group| *group == spec.group) {
                frame.tab = index;
            }
            frame.advanced |= !PRIMARY_OPTIONS.contains(&spec.flag);
            ui.memory_mut(|m| m.request_focus(field_id(spec.flag)));
        }
        ui.add_space(space::SM);
    }
    dialog_actions(ui, |ui| {
        let start = ui
            .add_enabled_ui(ok_ready, |ui| {
                button(ui, palette, ButtonKind::Filled, None, OK_CREATE)
            })
            .inner;
        frame.ok = (start.clicked() || entered) && ok_ready;
        frame.cancel = button(ui, palette, ButtonKind::Text, None, CANCEL_CREATE).clicked();
    });
    ui.add_space(space::MD);
    crate::dialogs::material_hint(ui, palette, HINT);
}

/// The badge a group's tab carries (R-37): an error badge when one of its
/// fields would be refused, else how many of its fields hold a value; none
/// for a group left at its defaults. The first screen's options are counted
/// there, not on their tab.
fn group_badge(state: &ResearchCreate, group: &str) -> Option<TabBadge> {
    let (error, changed) = state.group_status(group, PRIMARY_OPTIONS);
    if error {
        Some(TabBadge {
            tone: BadgeTone::Error,
            text: "!".to_string(),
            spoken: "has an error".to_string(),
        })
    } else if changed > 0 {
        Some(TabBadge {
            tone: BadgeTone::Secondary,
            text: changed.to_string(),
            spoken: format!("{changed} changed"),
        })
    } else {
        None
    }
}

/// Draw one option's row.
///
/// # Arguments
///
/// * `ui` - the dialog's ui.
/// * `palette` - the colours.
/// * `state` - the values being edited.
/// * `spec` - the option to draw.
/// * `context` - the configured models and blank-field defaults.
fn draw_option(
    ui: &mut egui::Ui,
    palette: &Palette,
    state: &mut ResearchCreate,
    spec: &'static OptionSpec,
    context: &CreateContext,
) {
    match spec.kind {
        Kind::Switch => {
            let mut on = state.is_on(spec.flag);
            if checkbox_row(ui, palette, on, spec.label, spec.hint).clicked() {
                on = !on;
                state.set_on(spec.flag, on);
            }
        }
        // A labelled field like the others (R-43), not a hint over segments.
        Kind::TriSwitch { .. } => {
            let mut index = tri_index(state.tri(spec.flag));
            // The Default segment names what the configuration answers, as
            // a model dropdown's Default entry does.
            let default_label = context
                .defaults
                .get(spec.flag)
                .map(|value| format!("{} ({value})", TRI_LABELS[0]));
            let labels = [
                default_label.as_deref().unwrap_or(TRI_LABELS[0]),
                TRI_LABELS[1],
                TRI_LABELS[2],
            ];
            if segmented_field(
                ui,
                palette,
                spec.label,
                &labels,
                &mut index,
                Some(spec.hint),
            )
            .changed()
            {
                state.set_tri(spec.flag, tri_value(index));
            }
        }
        // An enumerated option is a closed set, so it is a dropdown rather than
        // a field the reader has to spell a value into: the menu holds exactly
        // the values the command accepts, and it opens on the one the run uses
        // when the flag is not given, so the field answers "what will happen?"
        // instead of "something else".
        Kind::Choice(choice) => {
            let options = choice.values();
            // Read per frame, because `--format`'s default is the mode's: `--mode
            // competitive` produces a comparison table unless a format is named.
            // `--mode` is drawn before `--format`, so picking a mode settles the
            // format field in the same frame.
            let default = choice.default_value_in(state);
            let mut index = choice_index(state.text(spec.flag), choice, default);
            let chosen = select(
                ui,
                palette,
                field_id(spec.flag),
                spec.label,
                options,
                &mut index,
            );
            if chosen.changed() {
                *state.text_mut(spec.flag) = choice_value(choice, index, default).to_string();
            }
            crate::dialogs::material_hint(ui, palette, spec.hint);
        }
        // A model option offers the configured models (R-36); with none
        // configured it stays a field, so a model can still be named.
        Kind::Text if is_model_option(spec) && !context.models.is_empty() => {
            model_select(ui, palette, state, spec, context);
        }
        // The brief is prose, so it is multi-line (R-38).
        Kind::Text if spec.flag == "--brief" => {
            let error = spec.error(state.text(spec.flag)).is_some();
            outlined_text_area(
                ui,
                palette,
                field_id(spec.flag),
                spec.label,
                state.text_mut(spec.flag),
                AREA_HEIGHT,
                Some(spec.hint),
                error,
            );
        }
        // Short repeatable values (tags, site names) are chips: each entry is
        // seen and removed on its own rather than kept apart by commas.
        Kind::Lines if CHIP_FLAGS.contains(&spec.flag) => {
            let mut values = state.lines(spec.flag);
            let id = field_id(spec.flag);
            if chip_input(ui, palette, id, spec.label, &mut values, Some(spec.hint)) {
                state.set_lines(spec.flag, &values);
            }
        }
        Kind::Text | Kind::Lines | Kind::Integer(_) | Kind::Age => {
            let error = spec.error(state.text(spec.flag)).is_some();
            let text = state.text_mut(spec.flag);
            // A blank field shows the value the configuration gives it.
            match context.defaults.get(spec.flag) {
                Some(default) => {
                    outlined_text_field_placeholder(
                        ui,
                        palette,
                        field_id(spec.flag),
                        spec.label,
                        text,
                        default,
                        Some(spec.hint),
                        error,
                    );
                }
                None => {
                    outlined_text_field_with_id(
                        ui,
                        palette,
                        field_id(spec.flag),
                        spec.label,
                        text,
                        Some(spec.hint),
                        error,
                    );
                }
            }
        }
    }
}

/// The repeatable options edited as chips ([`chip_input`]); the source
/// URLs and files stay text fields, as their values are too long for a chip.
const CHIP_FLAGS: &[&str] = &["--tag", "--site", "--exclude-site"];

/// Whether `spec` names a model (`--research-model` and its siblings).
fn is_model_option(spec: &OptionSpec) -> bool {
    spec.flag.ends_with("-model")
}

/// A model option as a dropdown over the configured models (R-36): its first
/// entry is the option left blank, labelled with the configured default when
/// there is one.
fn model_select(
    ui: &mut egui::Ui,
    palette: &Palette,
    state: &mut ResearchCreate,
    spec: &'static OptionSpec,
    context: &CreateContext,
) {
    let blank = match context.defaults.get(spec.flag) {
        Some(model) => format!("{DEFAULT_MODEL} ({model})"),
        None => DEFAULT_MODEL.to_string(),
    };
    let current = state.text(spec.flag).trim().to_string();
    let mut labels: Vec<&str> = std::iter::once(blank.as_str())
        .chain(context.models.iter().map(String::as_str))
        .collect();
    // A value typed elsewhere (a recorded run) that is not configured is kept
    // as an entry, so opening the menu does not lose it.
    if !current.is_empty() && !context.models.contains(&current) {
        labels.push(&current);
    }
    let mut index = labels
        .iter()
        .skip(1)
        .position(|label| *label == current)
        .map_or(0, |at| at + 1);
    let chosen = select(
        ui,
        palette,
        field_id(spec.flag),
        spec.label,
        &labels,
        &mut index,
    );
    if chosen.changed() {
        let value = if index == 0 {
            String::new()
        } else {
            labels
                .get(index)
                .map(|label| (*label).to_string())
                .unwrap_or_default()
        };
        *state.text_mut(spec.flag) = value;
    }
    crate::dialogs::material_hint(ui, palette, spec.hint);
}

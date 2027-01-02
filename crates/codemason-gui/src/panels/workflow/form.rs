//! The form of an Ask step in the details of a run ([`super`]): its question and its
//! fields and, while it waits, the buttons that send or decline it.
//!
//! What is typed is kept in `App::workflow_forms`, so it outlives a change of step, run
//! and window. Only a person sends it: [`SEND`] and [`DECLINE`] are the only way here
//! to `App::request_workflow_action`, and a key in a field is none.
//!
//! The words of a form come from a workflow file and are drawn literally.
//!
//! Dependencies: `egui`, `codemason-app-core` for the run, the drafts
//! and what a field accepts, and [`crate::material`].

use std::cell::Cell;

use codemason_agent::workflow::DisplayStatus;
use codemason_app_core::workflow_pane::{
    AnswerError, Exit, Field, FieldType, FormDrafts, FormKey, RunView, StepState, StepView,
    WorkflowPaneAction, answer_text,
};
use codemason_storage::WorkflowStepRow;
use egui::{Id, Response};

use super::{DECISION_NEEDS_RESUME, Request, is_meant, pane_button, plain_text, takes_keyboard};
use crate::material::button::ButtonKind;
use crate::material::checkbox::{checkbox, checkbox_row};
use crate::material::one_line;
use crate::material::radio::radio_group_each;
use crate::material::select::{is_menu_open, select};
use crate::material::strip::paragraph;
use crate::material::text_field::{outlined_text_area, outlined_text_field_with_id};
use crate::metrics::{space, text_size};
use crate::palette::{Palette, rgb};

/// The button that sends the answers.
pub const SEND: &str = "Send";

/// The button that declines to answer.
pub const DECLINE: &str = "Decline";

/// What becomes of the answers, shown over the buttons.
pub const STORED_NOTE: &str = "Your answers are stored with the run and can go to your model.";

/// Shown at a text that is still being typed when the form waits no more.
pub const ALREADY_ANSWERED: &str =
    "This step no longer waits for answers. What you type is not used.";

/// Shown over a form that a loop asks for another time.
pub const ASKS_AGAIN: &str = "This step asks again. This is a new form.";

/// Shown at a text that is still being typed when the form was answered and the step
/// asks again.
pub const EARLIER_FORM: &str =
    "The form you were filling in was answered. What you type here is not used.";

/// The choice of an optional field that leaves it empty.
pub const NO_ANSWER: &str = "No answer";

/// Shown in place of the answer of a field that was not filled in.
pub const EMPTY_ANSWER: &str = "(no answer)";

/// From how many options on a choice is a menu and no radio buttons.
const MENU_FROM: usize = 6;

/// The height of a text that is typed, in points: about three lines.
const TEXT_HEIGHT: f32 = 84.0;

/// The text that has the keyboard, which is kept for when its form is gone.
#[derive(Clone)]
struct Typing {
    /// The attempt that asked for it.
    attempt: u32,
    id: Id,
    label: String,
    text: String,
}

/// The question and the fields of `step`. While it waits, they are filled in here.
///
/// # Arguments
///
/// * `drafts` - what is typed in every form that waits.
/// * `slot` - where the text that has the keyboard is kept: one place for all attempts,
///   as it outlives the one that asked for it.
/// * `blocked` - whether an action runs, so that nothing can be sent.
/// * `request` - takes what was pressed.
pub(super) fn form(
    ui: &mut egui::Ui,
    palette: &Palette,
    run: &RunView,
    step: &StepView,
    (drafts, slot): (&mut FormDrafts, Id),
    blocked: bool,
    request: &mut Option<Request>,
) {
    if let Some(waiting) = run.report.waiting.iter().find(|w| w.step == step.id) {
        plain_text(ui, palette, "message", "Question", &waiting.message, false);
    }
    // A step that waits has an attempt.
    let attempt = step.attempts.last().map_or(0, |latest| latest.attempt);
    let decline = WorkflowPaneAction::Decline {
        step: step.id.clone(),
        attempt,
    };
    let waits = run.waits_for(&step.id);
    let answers = run.allows(&decline);
    let decided = matches!(
        step.state,
        StepState::Finished(Exit::Answered | Exit::Declined)
    );
    let is_interrupted = run.own_folder && run.report.status == DisplayStatus::Interrupted;
    if is_interrupted && (waits || decided) {
        let colour = rgb(palette.m3.on_surface);
        paragraph(ui, DECISION_NEEDS_RESUME, text_size::BODY, colour);
    }
    if !waits {
        late_text(ui, palette, slot, ALREADY_ANSWERED);
        return;
    }
    if step.attempts.len() > 1 {
        let colour = rgb(palette.m3.on_surface);
        paragraph(ui, ASKS_AGAIN, text_size::BODY, colour);
    }
    let is_late = |typing: &Typing| typing.attempt != attempt;
    if ui
        .data(|d| d.get_temp::<Typing>(slot))
        .is_some_and(|it| is_late(&it))
    {
        late_text(ui, palette, slot, EARLIER_FORM);
    }
    let key = FormKey {
        run: run.report.run.run_session_id.clone(),
        step: step.id.clone(),
        attempt,
    };
    let mut typed = drafts.remove(&key).unwrap_or_default();
    let mut is_complete = true;
    let mut typing = None;
    ui.add_enabled_ui(answers, |ui| {
        for field in &step.fields {
            let start = field.starting_text();
            let mut text = typed.remove(&field.name).unwrap_or_else(|| start.clone());
            // The label sits on the field's top edge.
            ui.add_space(space::XS);
            let control = one_field(ui, palette, field, &mut text);
            if control.has_focus() && matches!(field.kind, FieldType::Text | FieldType::Number) {
                typing = Some(Typing {
                    attempt,
                    id: control.id,
                    label: one_line(field.shown_label()),
                    text: text.clone(),
                });
            }
            is_complete &= field.check(&text).is_ok();
            // A field that is as at first is not filled in.
            if text != start {
                typed.insert(field.name.clone(), text);
            }
        }
    });
    ui.data_mut(|d| match typing {
        Some(typing) => {
            d.insert_temp(slot, typing);
        }
        // A late text goes by itself, once it has lost the keyboard.
        None if d.get_temp::<Typing>(slot).is_some_and(|it| is_late(&it)) => {}
        None => d.remove::<Typing>(slot),
    });
    if answers {
        let colour = rgb(palette.m3.on_surface_variant);
        paragraph(ui, STORED_NOTE, text_size::SMALL, colour);
        ui.horizontal_wrapped(|ui| {
            if blocked {
                ui.disable();
            }
            let declined = pane_button(ui, palette, ButtonKind::Outlined, None, DECLINE);
            let send = ui.add_enabled_ui(is_complete, |ui| {
                pane_button(ui, palette, ButtonKind::Filled, None, SEND)
            });
            if is_meant(ui, &send.inner) {
                *request = Some(Request::Act(WorkflowPaneAction::Answer {
                    step: step.id.clone(),
                    attempt,
                    typed: typed.clone(),
                }));
            } else if is_meant(ui, &declined) {
                *request = Some(Request::Act(decline));
            }
        });
    }
    if !typed.is_empty() {
        drafts.insert(key, typed);
    }
}

/// One field of a form with its help, or with why it cannot be sent as it is once the
/// person has left it. Returns what takes the keyboard.
fn one_field(ui: &mut egui::Ui, palette: &Palette, field: &Field, text: &mut String) -> Response {
    let id = ui.scope_id().with(("field", &field.name));
    let name = one_line(field.shown_label());
    let (label, spoken) = if field.required {
        (format!("{name} *"), format!("{name}, required"))
    } else {
        (name.clone(), name)
    };
    let help = field.help.as_deref().map(one_line);
    let help = help.as_deref().filter(|help| !help.is_empty());
    let was_left = id.with("left");
    let why = ui
        .data(|d| d.get_temp::<bool>(was_left))
        .and_then(|_| field.check(text).err())
        .map(reason);
    let supporting = why.as_deref().or(help);
    let is_wrong = why.is_some();
    let control = match field.kind {
        FieldType::Text => outlined_text_area(
            ui,
            palette,
            id,
            &label,
            text,
            TEXT_HEIGHT,
            supporting,
            is_wrong,
        ),
        FieldType::Number => {
            outlined_text_field_with_id(ui, palette, id, &label, text, supporting, is_wrong)
        }
        FieldType::Choice => {
            let (control, has_focus) = choice(ui, palette, id, field, (&label, &spoken), text);
            if let Some(words) = supporting {
                let m3 = &palette.m3;
                let colour = if is_wrong {
                    m3.error
                } else {
                    m3.on_surface_variant
                };
                paragraph(ui, words, text_size::SMALL, rgb(colour));
                describe(ui, &control, words);
            }
            let had_focus = id.with("had focus");
            let is_leaving = !has_focus && ui.data(|d| d.get_temp(had_focus)).unwrap_or(false);
            ui.data_mut(|d| {
                d.insert_temp(had_focus, has_focus);
                if is_leaving {
                    d.insert_temp(was_left, true);
                }
            });
            return control;
        }
        FieldType::YesNo => {
            let is_ticked = text == "yes";
            let tick = match help {
                Some(help) => checkbox_row(ui, palette, is_ticked, &label, help),
                None => checkbox(ui, palette, is_ticked, &label),
            };
            if tick.clicked() {
                *text = if is_ticked { "no" } else { "yes" }.to_string();
            }
            tick
        }
    };
    if control.lost_focus() {
        ui.data_mut(|d| d.insert_temp(was_left, true));
    }
    say(ui, &control, &spoken);
    if let Some(words) = supporting {
        describe(ui, &control, words);
    }
    takes_keyboard(ui, &control);
    control
}

/// A choice: radio buttons, or a menu when there are many options. Returns it and
/// whether it has the keyboard, also in one of its options.
fn choice(
    ui: &mut egui::Ui,
    palette: &Palette,
    id: Id,
    field: &Field,
    (label, spoken): (&str, &str),
    text: &mut String,
) -> (Response, bool) {
    let shown: Vec<String> = field
        .options
        .iter()
        .map(|option| one_line(option))
        .collect();
    // An optional one can be left empty again.
    let empty = (!field.required).then_some(NO_ANSWER);
    let options: Vec<&str> = empty
        .into_iter()
        .chain(shown.iter().map(String::as_str))
        .collect();
    let first = usize::from(!field.required);
    let chosen = field.options.iter().position(|option| option == text);
    let nothing = if field.required { usize::MAX } else { 0 };
    let mut selected = chosen.map_or(nothing, |at| at + first);
    let has_focus = Cell::new(false);
    let control = if field.options.len() < MENU_FROM {
        paragraph(ui, label, text_size::BODY, rgb(palette.m3.on_surface));
        ui.push_id(id, |ui| {
            radio_group_each(
                ui,
                palette,
                spoken,
                &options,
                &mut selected,
                |ui, button| {
                    has_focus.set(has_focus.get() || button.has_focus());
                    takes_keyboard(ui, button);
                },
            )
        })
        .inner
    } else {
        let control = select(ui, palette, id, label, &options, &mut selected);
        say(ui, &control, spoken);
        takes_keyboard(ui, &control);
        has_focus.set(control.has_focus() || is_menu_open(ui.ctx(), id));
        control
    };
    if control.changed() {
        let option = selected.checked_sub(first);
        let option = option.and_then(|at| field.options.get(at));
        *text = option.cloned().unwrap_or_default();
    }
    (control, has_focus.get())
}

/// Give `control` the accessible name `name`: its label says by a mark only that it is
/// required.
fn say(ui: &egui::Ui, control: &Response, name: &str) {
    ui.ctx()
        .accesskit_node_builder(control.id, |node| node.set_label(name));
}

/// Have a screen reader read `words`, which stand under `control`, with it.
fn describe(ui: &egui::Ui, control: &Response, words: &str) {
    ui.ctx()
        .accesskit_node_builder(control.id, |node| node.set_description(words));
}

/// Why a field cannot be sent, as a sentence under it.
fn reason(why: AnswerError) -> String {
    let why = why.to_string();
    let mut letters = why.chars();
    let first = letters.next().into_iter().flat_map(char::to_uppercase);
    first.chain(letters).collect()
}

/// The text that a person types while someone else has answered the form, for as long
/// as it keeps the keyboard. If it went away they would type on into the prompt. What
/// is typed here is dropped when they leave. `why` says so over it.
fn late_text(ui: &mut egui::Ui, palette: &Palette, slot: Id, why: &str) {
    let Some(mut typing) = ui.data(|d| d.get_temp::<Typing>(slot)) else {
        return;
    };
    if !ui.memory(|m| m.has_focus(typing.id)) {
        ui.data_mut(|d| d.remove::<Typing>(slot));
        return;
    }
    let colour = rgb(palette.m3.on_surface);
    paragraph(ui, why, text_size::BODY, colour);
    ui.add_space(space::XS);
    let (label, text) = (typing.label.clone(), &mut typing.text);
    let area = outlined_text_area(
        ui,
        palette,
        typing.id,
        &label,
        text,
        TEXT_HEIGHT,
        None,
        false,
    );
    takes_keyboard(ui, &area);
    ui.data_mut(|d| d.insert_temp(slot, typing));
}

/// What an `attempt` of the form was answered: each label with its answer, or that it
/// was declined. Nothing for an attempt that has neither.
pub(super) fn answers(
    ui: &mut egui::Ui,
    palette: &Palette,
    fields: &[Field],
    attempt: &WorkflowStepRow,
) {
    let exit = attempt.exit.as_deref();
    if exit == Some(Exit::Declined.as_str()) {
        let colour = rgb(palette.m3.on_surface);
        paragraph(
            ui,
            "Declined. Nothing was answered.",
            text_size::BODY,
            colour,
        );
    }
    let output = attempt.output.as_deref().unwrap_or_default();
    if exit != Some(Exit::Answered.as_str()) {
        return;
    }
    for field in fields {
        let answer = answer_text(output, &field.name).unwrap_or_default();
        let answer = if answer.is_empty() {
            EMPTY_ANSWER
        } else {
            &answer
        };
        let label = one_line(field.shown_label());
        plain_text(ui, palette, &field.name, &label, answer, false);
    }
}

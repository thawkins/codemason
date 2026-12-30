//! The part of the Scheduled dialog's form for a job that runs a workflow
//! ([`super::scheduled`]): what the job runs, which workflow, its inputs, all that it
//! will run, and what a person agrees to with that.
//!
//! The workflows come from [`App::workflow_choices`], which reads them in the
//! background. Everything from their files is untrusted, so it is drawn literally and
//! whole, with hidden characters written out ([`written_out`]).
//!
//! An input that is left empty is not sent: the job then takes the default that the
//! workflow has at each run, as with `/scheduled add --workflow`.
//!
//! Dependencies: `egui`, `codemason-app-core` (the workflows and the check of a new
//! job) and this crate's Material components and palette.

use std::collections::BTreeMap;
use std::time::Duration;

use codemason_app_core::app::App;
use codemason_app_core::app::scheduled_workflow::{InputField, WorkflowChoice, WorkflowJobCheck};
use egui::{Align, FontId, Id, Response, RichText};

use crate::dialogs::job_notice::is_key_held;
use crate::material::button::{ButtonKind, button};
use crate::material::dialog::dialog_error;
use crate::material::literal::literal;
use crate::material::radio::radio_group;
use crate::material::select::select;
use crate::material::text_field::outlined_text_field_with_id;
use crate::metrics::{space, text_size};
use crate::palette::{Palette, rgb};
use crate::written_out::written_out;

/// The heading over the choice between an agent and a workflow.
pub const RUNS_HEADING: &str = "Runs";

/// The accessible name of that choice. The heading has another one, so that the
/// window does not have two nodes with one name.
pub const RUNS_LABEL: &str = "What it runs";

/// The choice of a job that runs an agent.
pub const AN_AGENT: &str = "An agent";

/// The choice of a job that runs a workflow.
pub const A_WORKFLOW: &str = "A workflow";

/// Label of the workflow field, also its accessible name.
pub const WORKFLOW_LABEL: &str = "Workflow";

/// The heading over the steps of the workflow.
pub const WILL_RUN: &str = "This will run:";

/// Shown while the workflows are read.
pub const READING: &str = "Reading the workflows...";

/// Shown when the workflows could not be read.
pub const NOT_READ: &str = "The workflows could not be read.";

/// Shown when there is no workflow.
pub const NO_WORKFLOWS: &str = "There are no workflows yet. Make one in the Workflow tab.";

/// The button that reads the workflows once more.
pub const READ_AGAIN: &str = "Read again";

/// Shown while the workflow of a new job is checked.
pub const CHECKING: &str = "Checking the workflow...";

/// Shown under the buttons while the chosen workflow has errors.
pub const HAS_ERRORS: &str = "This workflow has errors and cannot run.";

/// How often the form looks whether what is read in the background is there.
const POLL: Duration = Duration::from_millis(100);

/// What the form holds for a job that runs a workflow.
#[derive(Debug, Clone, Default)]
pub(super) struct WorkflowForm {
    /// Whether the job runs a workflow and not an agent.
    pub(super) is_on: bool,
    /// The name of the chosen workflow.
    chosen: Option<String>,
    /// What was typed, by the name of the input. It keeps the inputs of other
    /// workflows, so that the same name keeps its value.
    typed: BTreeMap<String, String>,
    /// The check of the job that is to be created.
    pub(super) check: Option<WorkflowJobCheck>,
    /// What the last check found wrong with the workflow.
    refusal: Option<String>,
    /// Set until the workflow field takes the keyboard.
    focus: bool,
    /// Set after a refusal until what is new about the workflow has been scrolled to.
    reveal: Option<Reveal>,
}

/// What Enter does in the fields of the form that a frame has drawn.
#[derive(Debug, Default)]
pub(super) struct FormKeys {
    /// The text fields, from which it submits the form, in the order they are drawn.
    pub(super) fields: Vec<Response>,
    /// Whether a list has the keyboard, which it opens.
    pub(super) on_list: bool,
}

/// What a refusal scrolls to.
#[derive(Debug, Clone, Copy)]
enum Reveal {
    /// Why the workflow cannot run, if it cannot.
    Problem,
    /// The field that names the workflow.
    Workflow,
    /// The field of this input.
    Input(usize),
    /// This step, under [`WILL_RUN`].
    Step(usize),
}

/// Where `before` and `now` begin to differ, as an index in `now`: the last one when
/// only what comes after it is gone. `None` when they are equal or `now` is empty.
fn first_change<T: PartialEq>(before: &[T], now: &[T]) -> Option<usize> {
    if before == now {
        return None;
    }
    let same = before.iter().zip(now).take_while(|(a, b)| a == b).count();
    Some(same.min(now.len().checked_sub(1)?))
}

impl WorkflowForm {
    fn choice<'a>(&self, choices: &'a [WorkflowChoice]) -> Option<&'a WorkflowChoice> {
        let chosen = self.chosen.as_deref()?;
        choices.iter().find(|choice| choice.name == chosen)
    }

    /// The value typed for `input`, unless it is left empty.
    fn value(&self, input: &InputField) -> Option<&str> {
        let typed = self.typed.get(&input.name)?.trim();
        (!typed.is_empty()).then_some(typed)
    }

    /// The name of the chosen workflow and the values that were typed for it.
    pub(super) fn values(&self, app: &App) -> Option<(String, BTreeMap<String, String>)> {
        let choice = self.choice(app.workflow_choices()?)?;
        let values = choice.inputs.iter().filter_map(|input| {
            let value = self.value(input)?;
            Some((input.name.clone(), value.to_string()))
        });
        Some((choice.name.clone(), values.collect()))
    }

    /// What this part of the form still needs, if anything.
    pub(super) fn missing(&self, app: &App) -> Option<String> {
        let choices = app.workflow_choices().unwrap_or_default();
        let Some(choice) = self.choice(choices) else {
            return Some("Choose a workflow.".to_string());
        };
        if choice.problem.is_some() {
            return Some(HAS_ERRORS.to_string());
        }
        let is_missing = |input: &&InputField| input.required && self.value(input).is_none();
        let input = choice.inputs.iter().find(is_missing)?;
        Some(format!("Fill in `{}`.", input.name))
    }

    /// Wait for `check`, which was made for the values of the form.
    pub(super) fn await_check(&mut self, check: WorkflowJobCheck) {
        self.check = Some(check);
        self.refusal = None;
    }

    /// What the list has of the chosen workflow.
    pub(super) fn shown(&self, app: &App) -> Option<WorkflowChoice> {
        self.choice(app.workflow_choices()?).cloned()
    }

    /// Say that the workflow was refused, and why.
    ///
    /// # Arguments
    ///
    /// * `why` - the reason.
    /// * `before` - what the form showed of the workflow when the job was asked for.
    /// * `now` - what it shows from now on.
    ///
    /// # Returns
    ///
    /// Whether that is something else.
    pub(super) fn refuse(
        &mut self,
        why: String,
        before: Option<&WorkflowChoice>,
        now: Option<&WorkflowChoice>,
    ) -> bool {
        self.refusal = Some(why);
        self.focus = true;
        let is_changed = before != now;
        if is_changed && let Some(now) = now {
            let runs = before.map_or(&[][..], |before| &before.runs);
            let inputs = before.map_or(&[][..], |before| &before.inputs);
            let step = first_change(runs, &now.runs).map(Reveal::Step);
            let input = || first_change(inputs, &now.inputs).map(Reveal::Input);
            self.reveal = Some(match now.problem {
                Some(_) => Reveal::Problem,
                // What it runs matters most. Without another input either, it is the
                // owner that the field names, or that it has no inputs any more.
                None => step.or_else(input).unwrap_or(Reveal::Workflow),
            });
        }
        is_changed
    }

    /// Forget the check and what the last one found: the form is left.
    pub(super) fn leave(&mut self) {
        self.check = None;
        self.refusal = None;
        self.reveal = None;
    }

    /// Why the workflow was refused, unless that is told beside it already.
    pub(super) fn refusal(&self, ui: &egui::Ui, app: &App) -> Option<String> {
        let choice = self.choice(app.workflow_choices().unwrap_or_default());
        let problem = choice.and_then(|choice| choice.problem.as_deref());
        let why = self.refusal.as_deref();
        why.filter(|_| why != problem).map(|why| shown(ui, why))
    }

    /// Draw the workflow, its inputs and what it runs.
    ///
    /// # Arguments
    ///
    /// * `ui` - the form's ui.
    /// * `app` - the App that has read the workflows.
    /// * `palette` - the colours.
    /// * `is_asked` - whether they are asked for in this frame.
    /// * `keys` - gets what Enter does in the fields drawn here.
    ///
    /// # Returns
    ///
    /// Whether the workflows are to be read again.
    pub(super) fn show(
        &mut self,
        ui: &mut egui::Ui,
        app: &App,
        palette: &Palette,
        is_asked: bool,
        keys: &mut FormKeys,
    ) -> bool {
        // Its own ids: how much is drawn here must not move those of what follows,
        // and with them the focus.
        let again = ui.push_id("codemason_scheduled_form_workflow", |ui| {
            if self.check.is_some() {
                ui.ctx().request_repaint_after(POLL);
            }
            match app.workflow_choices() {
                Some([]) => {
                    line(ui, palette, NO_WORKFLOWS);
                    button(ui, palette, ButtonKind::Tonal, None, READ_AGAIN).clicked()
                }
                Some(choices) => self.workflow(ui, app, palette, choices, keys),
                None if app.workflow_choices_failed() && !is_asked => {
                    dialog_error(ui, palette, NOT_READ);
                    button(ui, palette, ButtonKind::Tonal, None, READ_AGAIN).clicked()
                }
                None => {
                    line(ui, palette, READING);
                    ui.ctx().request_repaint_after(POLL);
                    false
                }
            }
        });
        let again = again.inner;
        // The button that was pressed is gone with the next frame.
        self.focus |= again;
        again
    }

    /// Draw the field with the `choices`, and what the chosen one is.
    fn workflow(
        &mut self,
        ui: &mut egui::Ui,
        app: &App,
        palette: &Palette,
        choices: &[WorkflowChoice],
        keys: &mut FormKeys,
    ) -> bool {
        let labels: Vec<_> = choices.iter().map(label).collect();
        let labels: Vec<_> = labels.iter().map(String::as_str).collect();
        let chosen = self.chosen.as_deref();
        let at = choices
            .iter()
            .position(|choice| Some(&*choice.name) == chosen);
        // Past the end while none is chosen, so that the field is empty.
        let mut index = at.unwrap_or(choices.len());
        let id = Id::unique("codemason_scheduled_form_workflow");
        let field = select(ui, palette, id, WORKFLOW_LABEL, &labels, &mut index);
        keys.on_list |= field.has_focus();
        // Not while the key is held that sent the form: it would open the menu.
        let takes_focus = self.focus && !is_key_held(ui.ctx());
        if takes_focus {
            field.request_focus();
            self.focus = false;
        }
        // The form scrolls to what gets the keyboard, so this comes a frame later.
        let reveal = if self.focus || takes_focus {
            None
        } else {
            self.reveal.take()
        };
        if matches!(reveal, Some(Reveal::Workflow)) {
            field.scroll_to_me(None);
        }
        if field.changed() {
            self.chosen = choices.get(index).map(|choice| choice.name.clone());
            self.refusal = None;
        }
        ui.add_space(space::MD);
        let choice = self.choice(choices);
        let Some(choice) = choice else {
            return false;
        };
        if let Some(problem) = &choice.problem {
            let told = dialog_error(ui, palette, &shown(ui, problem));
            if matches!(reveal, Some(Reveal::Problem)) {
                told.scroll_to_me(Some(Align::TOP));
            }
            let again = button(ui, palette, ButtonKind::Tonal, None, READ_AGAIN).clicked();
            ui.add_space(space::SM);
            return again;
        }
        for (at, input) in choice.inputs.iter().enumerate() {
            let typed = self.typed.entry(input.name.clone()).or_default();
            let top = ui.cursor().top();
            let field = input_field(ui, palette, input, typed);
            if matches!(reveal, Some(Reveal::Input(changed)) if changed == at) {
                // With the default, which is under the field and matters most where
                // there is no room for both.
                let drawn = field.rect.with_min_y(top).with_max_y(ui.cursor().top());
                let fits = drawn.height() <= ui.clip_rect().height();
                let align = if fits { Align::TOP } else { Align::BOTTOM };
                ui.scroll_to_rect(drawn, Some(align));
            }
            keys.fields.push(field);
            ui.add_space(space::SM);
        }
        let top = ui.cursor().top();
        heading(ui, palette, WILL_RUN);
        for (at, step) in choice.runs.iter().enumerate() {
            let drawn = literal(ui, palette, step).rect;
            if matches!(reveal, Some(Reveal::Step(changed)) if changed == at) {
                let with_heading = drawn.with_min_y(top);
                let fits = with_heading.height() <= ui.clip_rect().height();
                let rect = if fits { with_heading } else { drawn };
                ui.scroll_to_rect(rect, Some(Align::TOP));
            }
            ui.add_space(space::XS);
        }
        ui.add_space(space::XS);
        line(ui, palette, app.unattended());
        false
    }
}

/// Draw the choice between an agent and a workflow.
///
/// Returns whether it changed.
pub(super) fn kind_choice(ui: &mut egui::Ui, palette: &Palette, form: &mut WorkflowForm) -> bool {
    heading(ui, palette, RUNS_HEADING);
    let mut index = usize::from(form.is_on);
    let options = [AN_AGENT, A_WORKFLOW];
    let is_changed = radio_group(ui, palette, RUNS_LABEL, &options, &mut index).changed();
    form.is_on = index == 1;
    is_changed
}

/// Draw the field for the value of `input`, with its default under it.
fn input_field(
    ui: &mut egui::Ui,
    palette: &Palette,
    input: &InputField,
    typed: &mut String,
) -> Response {
    let id = Id::unique(("codemason_scheduled_form_input", &input.name));
    let label = if input.required {
        format!("{} *", input.name)
    } else {
        input.name.clone()
    };
    let supporting = match &input.default {
        _ if input.required => Some("Required".to_string()),
        Some(default) => Some(format!("Default: {}", shown(ui, default))),
        None => None,
    };
    let supporting = supporting.as_deref();
    outlined_text_field_with_id(ui, palette, id, &label, typed, supporting, false)
}

/// The name of `choice` in the list, with what is special about it.
fn label(choice: &WorkflowChoice) -> String {
    let mut label = choice.name.clone();
    if choice.of_user {
        label.push_str(" (your own)");
    }
    if choice.problem.is_some() {
        label.push_str(" (has errors)");
    }
    label
}

/// Untrusted `text` for a line of the form.
fn shown(ui: &egui::Ui, text: &str) -> String {
    written_out(ui.ctx(), &FontId::proportional(text_size::BODY), text)
}

fn heading(ui: &mut egui::Ui, palette: &Palette, text: &str) {
    quiet(ui, palette, RichText::new(text));
    ui.add_space(space::XS);
}

/// Small text in the colour of what explains a field.
fn quiet(ui: &mut egui::Ui, palette: &Palette, text: RichText) {
    let text = text.size(text_size::SMALL);
    ui.add(egui::Label::new(text.color(rgb(palette.m3.on_surface_variant))).wrap());
}

fn line(ui: &mut egui::Ui, palette: &Palette, text: &str) {
    let text = RichText::new(text).size(text_size::BODY);
    ui.add(egui::Label::new(text.color(rgb(palette.m3.on_surface))).wrap());
    ui.add_space(space::SM);
}

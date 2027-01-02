//! The settings of what is selected in the workflow editor: a step, a link, or
//! the workflow itself.
//!
//! The fields show the document and keep nothing of their own: what a person
//! does is asked for as a `Command`. Text is stored at every press. What the
//! file cannot hold, such as `12x` for a number, stays in its field with the
//! reason below it. A name is used on Enter or on leaving its field, because
//! other parts of the file refer to it.
//!
//! Everything here can be reached and used by keyboard. The controls keep their
//! ids while other parts come and go, and when a step, an input or a role gets
//! another name, so that the focus stays where it is (`ids`).
//!
//! Dependencies: `egui`, `codemason-app-core` for the document, and
//! [`crate::material`].

use codemason_agent::workflow::WorkflowService;
use codemason_app_core::workflow_editor::{
    Compare, Document, Edit, Field, Input, Issue, MOST_ITEMS as ITEM_LIMIT, Named, Owner, Repeat,
    Role, Selection, Severity, Step, Unfinished, With, is_valid_id,
};
use codemason_app_core::workflow_pane::{Exit, Link};
use egui::{Id, Key, Response, UiBuilder};

use super::super::workflow_tab::keyboard::takes_keyboard;
use super::{Command, SETTINGS_LABEL, pane_button, severity_icon};
use crate::icons::{Icon, icon_label};
use crate::material::button::ButtonKind;
use crate::material::checkbox::checkbox;
use crate::material::icon_button::{IconButtonKind, icon_button};
use crate::material::list::list_item_with;
use crate::material::segmented::{field_segment_id, segmented_field};
use crate::material::select::select;
use crate::material::strip::{Weight, line, paragraph};
use crate::material::text_field::{outlined_text_area, outlined_text_field_with_id};
use crate::metrics::{space, text_size};
use crate::palette::{Palette, rgb};

mod changes;
mod fields;
mod ids;

pub(super) use changes::{Change, new_entry, step_field, switch_worker};
pub(super) use ids::{forget, go_to_name, name_field_id, renamed, scroll_id, use_document};

pub use fields::*;

use changes::StepChange;
use ids::{new_link_id, next_field_slot, own_id, workflow_id};

/// Label of the field with a prompt. `Prompt` is what a person types for the chat.
pub const PROMPT: &str = "Prompt for the agent";
/// The label of what a team is told.
pub const CONTEXT: &str = "Context for the team";

/// Label of the field with a command.
pub const COMMAND: &str = "Command";

/// The name of the blueprint of a Team step.
pub const BLUEPRINT: &str = "Blueprint";

/// The model of every agent of a Team step, as `provider/model`; empty for the default.
pub const TEAM_MODEL: &str = "Model of the team";

/// Label of the field with the goal of a desktop step.
pub const GOAL: &str = "Goal to see in the window";

/// What a condition compares, in words.
pub const COMPARISON: &str = "Comparison";

/// Label of the choice of what a condition reads.
pub const VALUE: &str = "Value";

/// Label of the field with the part of a JSON object that a condition compares.
pub const FIELD: &str = "Field";

/// Label of the choice of how a condition compares.
pub const COMPARE: &str = "Compare";

/// Label of the field with what a condition compares its value with.
pub const WITH: &str = "With";

/// Label of the choice between texts and numbers.
pub const WITH_KIND: &str = "Compare as";

/// The two kinds of what a condition compares.
pub const WITH_KINDS: [&str; 2] = ["Text", "Number"];

/// Label of the field with the window of a desktop step.
pub const SHARED_WINDOW: &str = "Name of the shared window";

/// Label of the field with the message of an approval.
pub const MESSAGE: &str = "Message";

/// Label of the field with a timeout.
pub const TIMEOUT: &str = "Timeout in seconds";

/// Label of the choice of a role.
pub const ROLE: &str = "Role";

/// Label of the choice of who makes a check.
pub const CHECK_BY: &str = "Check by";

/// The two forms of a check, and of the work on an item.
pub const CHECK_FORMS: [&str; 2] = ["Agent", "Command"];

/// Label of the choice of the list whose items a For each step treats.
pub const LIST: &str = "List";

/// Label of the field with the most items of that list.
pub const MOST_ITEMS: &str = "Most items";

/// Label of the field with the most items that are treated at the same time.
pub const ITEMS_AT_ONCE: &str = "Items at once";

/// Label of the choice of who treats an item.
pub const EACH_BY: &str = "Each item by";

/// Label of the field with the timeout of an item.
pub const ITEM_TIMEOUT: &str = "Timeout of each item in seconds";

/// Label of the switch that lets a check repeat steps.
pub const REPEAT: &str = "Repeat when contradicted";

/// Label of the choice of the step to go back to.
pub const REPEAT_FROM: &str = "Repeat from";

/// Label of the field with the most attempts.
pub const ATTEMPTS: &str = "Most attempts";

/// Label of the choice of the exit that a new link starts at.
pub const LINK_EXIT: &str = "When";

/// Label of the choice of the step that a new link leads to.
pub const LINK_TARGET: &str = "Go to";

/// The button that adds a link.
pub const ADD_LINK: &str = "Add link";

/// The button that removes the selected link.
pub const REMOVE_LINK: &str = "Remove link";

/// The button that deletes the selected step.
pub const DELETE_STEP: &str = "Delete step";

/// Label of the field with the description.
pub const DESCRIPTION: &str = "Description";

/// The button that adds an input.
pub const ADD_INPUT: &str = "Add input";

/// The button that adds a role.
pub const ADD_ROLE: &str = "Add role";

/// Label of the field with the most agent starts.
pub const AGENT_STARTS: &str = "Most agent starts";

/// Label of the field with the most minutes.
pub const MINUTES: &str = "Most minutes";

/// Label of the field with the most steps that run at the same time.
pub const PARALLEL: &str = "Most steps at once";

/// Label of the most a run may cost.
pub const COST: &str = "Most cost in US dollars";

/// The button that gives the workflow the name of its file.
pub const USE_FILE_NAME: &str = "Use the file name";

/// The attempts of a repeat that has just been turned on, and their bounds.
const NEW_ATTEMPTS: u32 = 3;
const ATTEMPTS_RANGE: std::ops::RangeInclusive<u64> = 2..=10;

/// The heights of the fields with several lines.
const LONG_TEXT: f32 = 168.0;
const SHORT_TEXT: f32 = 104.0;

/// A field of the workflow.
fn workflow_field(name: String) -> Field {
    Field {
        owner: Owner::Workflow,
        name,
    }
}

// ----------------------------------------------------------------- the panel

/// Draw the settings of what is selected in `document`, as high as they are.
///
/// # Arguments
///
/// * `ui` - the ui to draw in; the settings fill its width.
/// * `document` - the open workflow.
/// * `palette` - the colours.
/// * `commands` - gets what a person asks for.
pub(super) fn settings_ui(
    ui: &mut egui::Ui,
    document: &Document,
    palette: &Palette,
    commands: &mut Vec<Command>,
) {
    let ink = rgb(palette.m3.on_surface);
    let supporting = rgb(palette.m3.on_surface_variant);
    let mut settings = Settings {
        document,
        palette,
        commands,
    };
    line(
        ui,
        palette,
        SETTINGS_LABEL,
        text_size::BODY,
        ink,
        Weight::Strong,
    );
    let workflow = document.workflow();
    let selected = match document.selection() {
        Selection::Workflow => "The workflow is selected".to_string(),
        Selection::Step(id) => format!("Step {id}"),
        Selection::Link(_) => "A link is selected".to_string(),
    };
    paragraph(ui, &selected, text_size::BODY, supporting);
    match document.selection() {
        Selection::Workflow => settings.workflow(ui),
        Selection::Step(id) => {
            if let Some(step) = workflow.steps.get(id) {
                settings.step(ui, id, step);
            }
        }
        Selection::Link(link) => settings.link(ui, link),
    }
}

/// How a text field looks.
#[derive(Debug, Clone, Copy)]
enum Shape {
    Line,
    /// Several lines, in this height.
    Area(f32),
}

/// Draw `add` under the id `id`, whatever is drawn before it.
fn part<R>(ui: &mut egui::Ui, id: Id, add: impl FnOnce(&mut egui::Ui) -> R) -> R {
    ui.scope_builder(UiBuilder::new().scope_id(id), add).inner
}

/// Give `response` the accessible name `name`, where the label on screen is
/// shorter because of what stands above it.
fn call_it(ui: &egui::Ui, response: &Response, name: &str) {
    ui.ctx()
        .accesskit_node_builder(response.id, |node| node.set_label(name));
}

/// `text` as a whole number in `range`.
fn whole_number(text: &str, range: std::ops::RangeInclusive<u64>) -> Result<u64, String> {
    let text = text.trim();
    let number = text.bytes().all(|b| b.is_ascii_digit()).then_some(text);
    let number = number.and_then(|text| text.parse().ok());
    number
        .filter(|number| range.contains(number))
        .ok_or_else(|| {
            let (least, most) = (range.start(), range.end());
            if *most < 1000 {
                format!("use a whole number from {least} to {most}")
            } else {
                format!("use a whole number that is {least} or more")
            }
        })
}

/// [`whole_number`] for a limit of the file.
fn limit(text: &str, range: std::ops::RangeInclusive<u64>) -> Result<u32, String> {
    let most = u64::from(u32::MAX).min(*range.end());
    let number = whole_number(text, *range.start()..=most)?;
    u32::try_from(number).map_err(|e| e.to_string())
}

/// The most a run may cost from `text`, or none when it is empty.
///
/// One that the field would show in another way, such as `1.`, is refused: the field
/// shows what the file holds, so the point was lost and 1.5 became 15.
fn cost(text: &str) -> Result<Option<f64>, String> {
    let text = text.trim();
    if text.is_empty() {
        return Ok(None);
    }
    let cost = text.parse().ok();
    let cost = cost
        .filter(|cost: &f64| cost.is_finite() && *cost > 0.0)
        .ok_or("use a number that is more than 0")?;
    if cost.to_string() != text {
        return Err(format!("write this number as {cost}"));
    }
    Ok(Some(cost))
}

/// The number that `text` is.
///
/// One that the field would show in another way, such as 1.50, is refused as well. The
/// field shows what the file holds, so a person could else never type 1.505.
fn number(text: &str) -> Result<With, String> {
    let text = text.trim();
    match With::number(text) {
        Some(With::Number(number)) if number.to_string() != text => {
            Err(format!("write this number as {number}"))
        }
        Some(with) => Ok(with),
        None => Err("use a number such as 80 or 0.5".to_string()),
    }
}

/// The settings while they are drawn.
struct Settings<'a> {
    document: &'a Document,
    palette: &'a Palette,
    commands: &'a mut Vec<Command>,
}

impl Settings<'_> {
    /// A heading over a part of the settings.
    fn heading(&self, ui: &mut egui::Ui, text: &str) {
        ui.add_space(space::SM);
        let ink = rgb(self.palette.m3.on_surface);
        line(ui, self.palette, text, text_size::BODY, ink, Weight::Strong);
    }

    /// A button with the id `id`; whether it was pressed.
    fn button(
        &self,
        ui: &mut egui::Ui,
        id: Id,
        icon: Option<Icon>,
        label: &str,
        enabled: bool,
    ) -> bool {
        part(ui, id, |ui| {
            let kind = ButtonKind::Outlined;
            pane_button(ui, self.palette, kind, icon, label, enabled).clicked()
        })
    }

    /// The button that removes one of several things; whether it was pressed.
    fn remove_button(&self, ui: &mut egui::Ui, label: &str) -> bool {
        let kind = IconButtonKind::Standard;
        let response = icon_button(ui, self.palette, kind, Icon::Delete, label, None);
        takes_keyboard(ui, &response);
        response.clicked()
    }

    /// Draw the text of a field, and below it why it cannot be used.
    fn text_edit(
        &self,
        ui: &mut egui::Ui,
        id: Id,
        shape: Shape,
        label: &str,
        text: &mut String,
        why: Option<&str>,
    ) -> Response {
        let is_bad = why.is_some();
        // The label sits on the field's top edge.
        ui.add_space(space::XS);
        let response = match shape {
            Shape::Line => {
                outlined_text_field_with_id(ui, self.palette, id, label, text, None, is_bad)
            }
            Shape::Area(height) => {
                outlined_text_area(ui, self.palette, id, label, text, height, None, is_bad)
            }
        };
        takes_keyboard(ui, &response);
        if let Some(why) = why {
            ui.ctx()
                .accesskit_node_builder(response.id, |node| node.set_description(why));
            // It also ends the sentence that says why Save is not available.
            let mut letters = why.chars();
            let first = letters.next().map(|first| first.to_ascii_uppercase());
            let sentence: String = first.into_iter().chain(letters).collect();
            self.remark(ui, Severity::Error, &sentence);
        }
        response
    }

    /// A field whose text is stored at every press.
    ///
    /// `shown` is what the file holds, and `change` makes the change from what is
    /// typed, or says why it cannot be stored.
    fn text(
        &mut self,
        ui: &mut egui::Ui,
        id: Id,
        (field, label, shape): (Field, &str, Shape),
        shown: &str,
        change: impl FnOnce(&str) -> Result<Change, String>,
    ) {
        let unfinished = self.document.unfinished_in(&field);
        let mut text = unfinished.map_or(shown, |it| &it.text).to_string();
        let why = unfinished.map(|it| it.why.as_str());
        let id = id.with(label);
        let response = part(ui, id.with("part"), |ui| {
            let response = self.text_edit(ui, id, shape, label, &mut text, why);
            call_it(ui, &response, &field.name);
            response
        });
        if response.changed() {
            let typed = change(&text).map_err(|why| Unfinished { text, why });
            self.commands.push(Command::Type(field, typed));
        }
    }

    /// The field with the name of `named`, which is used on Enter or on leaving
    /// it.
    fn name(&mut self, ui: &mut egui::Ui, named: &Named, label: &str) {
        let field = named.field();
        let typed = self.document.typed_name();
        let typed = typed.filter(|(it, _)| *it == named).map(|(_, text)| text);
        let unfinished = self.document.unfinished_in(&field);
        let kept = unfinished.map(|it| it.text.as_str());
        let mut text = typed.or(kept).unwrap_or_else(|| named.name()).to_string();
        let why = unfinished.map(|it| it.why.as_str());
        let id = name_field_id(ui.ctx(), named);
        let response = part(ui, id.with("part"), |ui| {
            let response = self.text_edit(ui, id, Shape::Line, label, &mut text, why);
            call_it(ui, &response, &field.name);
            response
        });
        let next = next_field_slot(ui.ctx());
        if ui.data(|d| d.get_temp(next)) == Some(id) {
            ui.data_mut(|d| d.remove::<Id>(next));
            response.request_focus();
            response.scroll_to_me(None);
        }
        let entered = response.lost_focus() && ui.input(|i| i.key_pressed(Key::Enter));
        if response.changed() || entered {
            // On Enter also what was refused before: the reason can be gone.
            self.commands.push(Command::TypeName(named.clone(), text));
        }
        if entered || (typed.is_some() && !response.has_focus()) {
            let stay = entered.then(|| named.clone());
            self.commands.push(Command::UseName { stay });
        }
    }

    /// The choice of one of `names`. A `current` that is not among them is shown
    /// with `(not found)`, unless it `is_known` all the same.
    ///
    /// Returns what was chosen instead.
    fn choice(
        &self,
        ui: &mut egui::Ui,
        id: Id,
        (label, reads): (&str, &str),
        names: &[&str],
        current: Option<&str>,
        is_known: bool,
    ) -> Option<String> {
        let mut names = names.to_vec();
        let mut labels: Vec<String> = names.iter().map(|name| (*name).to_string()).collect();
        let at = current.filter(|it| !it.is_empty()).map(|current| {
            let at = names.iter().position(|name| *name == current);
            at.unwrap_or_else(|| {
                names.push(current);
                labels.push(if is_known {
                    current.to_string()
                } else {
                    format!("{current} (not found)")
                });
                names.len() - 1
            })
        });
        // No option: the field stays empty.
        let mut chosen = at.unwrap_or(names.len());
        let labels: Vec<&str> = labels.iter().map(String::as_str).collect();
        let id = id.with(label);
        let response = part(ui, id, |ui| {
            ui.add_space(space::XS);
            let enabled = !labels.is_empty();
            let response = ui.add_enabled(enabled, |ui: &mut egui::Ui| {
                select(ui, self.palette, id, label, &labels, &mut chosen)
            });
            takes_keyboard(ui, &response);
            call_it(ui, &response, reads);
            response
        });
        let name = names.get(chosen).filter(|_| response.changed());
        name.map(|name| (*name).to_string())
    }

    /// Something that is wrong, whole, with an icon and in words.
    fn remark(&self, ui: &mut egui::Ui, severity: Severity, text: &str) {
        let m3 = &self.palette.m3;
        let colour = match severity {
            Severity::Error => rgb(m3.error),
            Severity::Warning => rgb(m3.on_surface),
        };
        ui.horizontal_top(|ui| {
            let icon = severity_icon(severity);
            ui.label(icon_label(ui.ctx(), icon, text_size::LARGE, colour));
            ui.vertical(|ui| paragraph(ui, text, text_size::BODY, colour));
        });
    }

    /// The problems of `step`, or of the workflow as a whole.
    fn problems(&self, ui: &mut egui::Ui, step: Option<&str>) {
        let issues = self.document.issues().iter();
        let own: Vec<&Issue> = issues.filter(|it| it.step.as_deref() == step).collect();
        if own.is_empty() {
            return;
        }
        self.heading(ui, "Problems");
        for issue in own {
            let kind = match issue.severity {
                Severity::Error => "Error",
                Severity::Warning => "Warning",
            };
            self.remark(ui, issue.severity, &format!("{kind}: {}", issue.message));
        }
    }

    // ---------------------------------------------------------------- a step

    fn step(&mut self, ui: &mut egui::Ui, id: &str, step: &Step) {
        let named = Named::Step(id.to_string());
        let own = own_id(ui.ctx(), &named);
        let supporting = rgb(self.palette.m3.on_surface_variant);
        let kind = format!("Type: {}", step.kind());
        paragraph(ui, &kind, text_size::BODY, supporting);
        self.name(ui, &named, "Id");
        match step {
            Step::Agent {
                role,
                prompt,
                timeout_secs,
            } => {
                self.role(ui, own, id, Some(role));
                self.long_text(ui, own, id, PROMPT, prompt);
                self.timeout(ui, own, id, TIMEOUT, *timeout_secs);
            }
            Step::Command { run, timeout_secs } => {
                self.long_text(ui, own, id, COMMAND, run);
                self.timeout(ui, own, id, TIMEOUT, *timeout_secs);
            }
            Step::Check {
                role,
                prompt,
                run,
                repeat,
                timeout_secs,
            } => {
                let by_agent = role.is_some() || prompt.is_some();
                self.worker(ui, own, id, CHECK_BY, [by_agent, run.is_some()]);
                if by_agent {
                    self.role(ui, own, id, role.as_deref());
                    let prompt = prompt.as_deref().unwrap_or_default();
                    self.long_text(ui, own, id, PROMPT, prompt);
                }
                if let Some(run) = run {
                    self.long_text(ui, own, id, COMMAND, run);
                }
                self.timeout(ui, own, id, TIMEOUT, *timeout_secs);
                self.repeat(ui, own, id, repeat.as_ref());
            }
            Step::Foreach {
                items,
                max_items,
                parallel,
                role,
                prompt,
                run,
                timeout_secs,
            } => {
                self.list(ui, own, id, items);
                self.item_counts(ui, own, id, *max_items, *parallel);
                let by_agent = role.is_some() || prompt.is_some();
                self.worker(ui, own, id, EACH_BY, [by_agent, run.is_some()]);
                if by_agent {
                    self.role(ui, own, id, role.as_deref());
                    let prompt = prompt.as_deref().unwrap_or_default();
                    self.long_text(ui, own, id, PROMPT, prompt);
                    self.note(ui, "{{item}} in the prompt is the item.");
                }
                if let Some(run) = run {
                    self.long_text(ui, own, id, COMMAND, run);
                    let how = "The command finds the item in the variable CODEMASON_ITEM.";
                    self.note(ui, how);
                }
                self.timeout(ui, own, id, ITEM_TIMEOUT, *timeout_secs);
            }
            Step::Team {
                blueprint,
                context,
                model,
                timeout_secs,
            } => {
                self.blueprint(ui, own, id, blueprint);
                self.team_model(ui, own, id, model.as_deref());
                self.long_text(ui, own, id, CONTEXT, context);
                self.timeout(ui, own, id, TIMEOUT, *timeout_secs);
            }
            Step::Desktop {
                goal,
                app,
                timeout_secs,
            } => {
                self.shared_window(ui, own, id, app);
                self.note(ui, "The name that you gave the window in DESK.");
                self.long_text(ui, own, id, GOAL, goal);
                self.timeout(ui, own, id, TIMEOUT, Some(*timeout_secs));
            }
            Step::Condition {
                value,
                field,
                compare,
                with,
            } => {
                self.value(ui, own, id, value);
                self.field(ui, own, id, field.as_deref());
                self.compare(ui, own, id, *compare, with);
                self.with(ui, own, id, *compare, with);
            }
            Step::Ask { message, fields } => {
                self.long_text(ui, own, id, MESSAGE, message);
                self.fields(ui, id, fields);
            }
            Step::Approval { message } => self.long_text(ui, own, id, MESSAGE, message),
        }
        self.links(ui, own, id, step);
        self.problems(ui, Some(id));
        ui.add_space(space::SM);
        if self.button(
            ui,
            own.with("delete"),
            Some(Icon::Delete),
            DELETE_STEP,
            true,
        ) {
            self.commands.push(Command::Delete);
        }
    }

    /// Ask for a change of step `id` that is not typed.
    fn set_step(&mut self, id: &str, change: StepChange) {
        self.commands
            .push(Command::Set(Change::Step(id.to_string(), change)));
    }

    /// The prompt, the command or the message of step `id`.
    fn long_text(&mut self, ui: &mut egui::Ui, own: Id, id: &str, label: &str, text: &str) {
        let height = if label == PROMPT {
            LONG_TEXT
        } else {
            SHORT_TEXT
        };
        let field = (step_field(id, label), label, Shape::Area(height));
        self.text(ui, own, field, text, |text| {
            let text = text.to_string();
            let change = match label {
                PROMPT => StepChange::Prompt(text),
                COMMAND => StepChange::Run(text),
                CONTEXT => StepChange::Context(text),
                GOAL => StepChange::Goal(text),
                _ => StepChange::Message(text),
            };
            Ok(Change::Step(id.to_string(), change))
        });
    }

    fn role(&mut self, ui: &mut egui::Ui, own: Id, id: &str, role: Option<&str>) {
        let roles = self.document.workflow().roles.keys();
        let roles: Vec<&str> = roles.map(String::as_str).collect();
        if let Some(role) = self.choice(ui, own, (ROLE, ROLE), &roles, role, false) {
            self.set_step(id, StepChange::Role(role));
        }
    }

    /// The blueprint of a Team step, typed by name.
    fn blueprint(&mut self, ui: &mut egui::Ui, own: Id, id: &str, blueprint: &str) {
        let field = (step_field(id, BLUEPRINT), BLUEPRINT, Shape::Line);
        self.text(ui, own, field, blueprint, |text| {
            Ok(Change::Step(
                id.to_string(),
                StepChange::Blueprint(text.trim().to_string()),
            ))
        });
    }

    /// The window of a desktop step, typed by the name it is shared with.
    fn shared_window(&mut self, ui: &mut egui::Ui, own: Id, id: &str, app: &str) {
        let field = (step_field(id, SHARED_WINDOW), SHARED_WINDOW, Shape::Line);
        self.text(ui, own, field, app, |text| {
            // As typed: each key is saved, and a space comes before the next word.
            let app = text.to_string();
            Ok(Change::Step(id.to_string(), StepChange::SharedWindow(app)))
        });
    }

    /// The model of the agents of a Team step; empty means the default.
    fn team_model(&mut self, ui: &mut egui::Ui, own: Id, id: &str, model: Option<&str>) {
        let field = (step_field(id, TEAM_MODEL), TEAM_MODEL, Shape::Line);
        self.text(ui, own, field, model.unwrap_or_default(), |text| {
            let text = Some(text.trim().to_string()).filter(|text| !text.is_empty());
            Ok(Change::Step(id.to_string(), StepChange::TeamModel(text)))
        });
    }

    fn timeout(&mut self, ui: &mut egui::Ui, own: Id, id: &str, label: &str, timeout: Option<u64>) {
        let shown = timeout.map(|secs| secs.to_string()).unwrap_or_default();
        // Nothing may act on a desktop without an end.
        let step = self.document.workflow().steps.get(id);
        let is_needed = matches!(step, Some(Step::Desktop { .. }));
        let field = (step_field(id, label), label, Shape::Line);
        self.text(ui, own, field, &shown, |text| {
            let secs = if text.trim().is_empty() && !is_needed {
                None
            } else {
                Some(whole_number(text, 1..=u64::MAX)?)
            };
            Ok(Change::Step(id.to_string(), StepChange::Timeout(secs)))
        });
    }

    /// The choice of one of a few `names`, of which `at` is chosen; whether it
    /// changed.
    fn segments(
        &self,
        ui: &mut egui::Ui,
        own: Id,
        label: &str,
        names: &[&str],
        at: &mut usize,
    ) -> bool {
        part(ui, own.with(label), |ui| {
            let response = segmented_field(ui, self.palette, label, names, at, None);
            for index in 0..names.len() {
                let segment = field_segment_id(ui, label, index);
                if let Some(segment) = ui.ctx().read_response(segment) {
                    takes_keyboard(ui, &segment);
                }
            }
            response.changed()
        })
    }

    /// The choice between an agent and a command. A file can have both or none,
    /// and then either choice puts it right.
    fn worker(&mut self, ui: &mut egui::Ui, own: Id, id: &str, label: &str, forms: [bool; 2]) {
        let mut at = match forms {
            [true, false] => 0,
            [false, true] => 1,
            [true, true] | [false, false] => CHECK_FORMS.len(),
        };
        if self.segments(ui, own, label, &CHECK_FORMS, &mut at) {
            self.commands.push(Command::SwitchWorker {
                id: id.to_string(),
                by_agent: at == 0,
            });
        }
    }

    /// The choice of what step `id` reads: the output of a step before it, or an
    /// input. The file holds a placeholder, which would have to be typed without a
    /// mistake. `of` names what is missing when there is nothing to choose, and else
    /// `note` says what is needed.
    ///
    /// Returns the placeholder that was chosen instead of `current`.
    fn source(
        &self,
        ui: &mut egui::Ui,
        own: Id,
        id: &str,
        (label, of, note): (&str, &str, &str),
        current: &str,
    ) -> Option<String> {
        let workflow = self.document.workflow();
        let inputs = workflow.inputs.keys();
        let inputs = inputs.map(|name| (format!("Input {name}"), format!("{{{{inputs.{name}}}}}")));
        let before = workflow.reach(id, true).into_iter();
        let before = before.filter(|step| *step != id).map(|step| {
            let output = format!("{{{{steps.{step}.output}}}}");
            (format!("Output of {step}"), output)
        });
        let sources: Vec<(String, String)> = inputs.chain(before).collect();
        let names: Vec<&str> = sources.iter().map(|(name, _)| name.as_str()).collect();
        let known = sources.iter().find(|(_, source)| source == current);
        let current = known.map_or(current, |(name, _)| name.as_str());
        let chosen = self.choice(ui, own, (label, label), &names, Some(current), false);
        if sources.is_empty() {
            let how = "Link a step to this one, or add an input to the workflow, to choose its";
            self.note(ui, &format!("{how} {of}."));
        } else {
            self.note(ui, note);
        }
        let chosen = chosen?;
        let mut sources = sources.into_iter();
        sources.find_map(|(name, source)| (name == chosen).then_some(source))
    }

    /// The choice of the list of a For each step.
    fn list(&mut self, ui: &mut egui::Ui, own: Id, id: &str, items: &str) {
        let note = "It has to be a JSON array, such as [\"a\", \"b\"].";
        if let Some(list) = self.source(ui, own, id, (LIST, "list", note), items) {
            self.set_step(id, StepChange::Items(list));
        }
    }

    /// The choice of what a condition reads.
    fn value(&mut self, ui: &mut egui::Ui, own: Id, id: &str, value: &str) {
        let note = "Of a command only what it prints counts, not its errors.";
        if let Some(value) = self.source(ui, own, id, (VALUE, "value", note), value) {
            self.set_step(id, StepChange::Value(value));
        }
    }

    /// The part of a JSON object that a condition compares; empty for all of it.
    fn field(&mut self, ui: &mut egui::Ui, own: Id, id: &str, of_value: Option<&str>) {
        let field = (step_field(id, FIELD), FIELD, Shape::Line);
        self.text(ui, own, field, of_value.unwrap_or_default(), |text| {
            let text = Some(text.to_string()).filter(|text| !text.is_empty());
            Ok(Change::Step(id.to_string(), StepChange::Field(text)))
        });
        self.note(
            ui,
            "Empty for the whole value. For one field of a JSON object its name, such as state or \
             coverage.lines.",
        );
    }

    /// The choice of how a condition compares.
    ///
    /// What is typed in the field for `with` stays there, or goes over into the text.
    fn compare(&mut self, ui: &mut egui::Ui, own: Id, id: &str, compare: Compare, with: &With) {
        let words = Compare::ALL.map(Compare::words);
        let label = (COMPARE, COMPARE);
        let chosen = self.choice(ui, own, label, &words, Some(compare.words()), true);
        let chosen = chosen.and_then(|it| Compare::ALL.into_iter().find(|to| to.words() == it));
        if let Some(compare) = chosen {
            let field = step_field(id, WITH);
            let typed = self.document.unfinished_in(&field);
            let with = match typed.filter(|_| compare.needs_text()) {
                Some(typed) => With::Text(typed.text.clone()),
                None => with.clone().fitted(compare),
            };
            self.set_step(id, StepChange::Compare(compare, with));
        }
    }

    /// What a condition compares its value with, and, where both can be, whether that
    /// is a text or a number.
    fn with(&mut self, ui: &mut egui::Ui, own: Id, id: &str, compare: Compare, with: &With) {
        let is_number = matches!(with, With::Number(_));
        let shown = match with {
            // As it can be typed: 80 also when the file has 80.0.
            With::Number(number) => match With::number(&number.to_string()) {
                Some(With::Number(number)) => number.to_string(),
                Some(With::Text(_)) | None => number.to_string(),
            },
            With::Text(text) => text.clone(),
        };
        let field = step_field(id, WITH);
        if !compare.needs_number() && !compare.needs_text() {
            let mut at = usize::from(is_number);
            if self.segments(ui, own, WITH_KIND, &WITH_KINDS, &mut at) {
                // Also what was typed and is no number.
                let typed = self.document.unfinished_in(&field);
                let text = typed.map_or(&shown, |it| &it.text).clone();
                let with = if at == 0 {
                    With::Text(text)
                } else {
                    With::number(&text).unwrap_or_else(|| With::Number(0.into()))
                };
                self.set_step(id, StepChange::With(with));
            }
        }
        self.text(ui, own, (field, WITH, Shape::Line), &shown, |text| {
            let with = if is_number {
                number(text)?
            } else {
                With::Text(text.to_string())
            };
            Ok(Change::Step(id.to_string(), StepChange::With(with)))
        });
        if !is_number {
            self.note(
                ui,
                "Upper and lower case differ. Spaces around the text do not count.",
            );
        }
    }

    /// How many items there may be, and how many at the same time.
    fn item_counts(
        &mut self,
        ui: &mut egui::Ui,
        own: Id,
        id: &str,
        most: u32,
        at_once: Option<u32>,
    ) {
        let field = (step_field(id, MOST_ITEMS), MOST_ITEMS, Shape::Line);
        self.text(ui, own, field, &most.to_string(), |text| {
            let most = limit(text, 1..=u64::from(ITEM_LIMIT))?;
            Ok(Change::Step(id.to_string(), StepChange::MostItems(most)))
        });
        let shown = at_once.map(|it| it.to_string()).unwrap_or_default();
        let field = (step_field(id, ITEMS_AT_ONCE), ITEMS_AT_ONCE, Shape::Line);
        self.text(ui, own, field, &shown, |text| {
            let at_once = if text.trim().is_empty() {
                None
            } else {
                Some(limit(text, 1..=u64::MAX)?)
            };
            Ok(Change::Step(id.to_string(), StepChange::AtOnce(at_once)))
        });
    }

    /// What a person has to know about the field above.
    fn note(&self, ui: &mut egui::Ui, text: &str) {
        let supporting = rgb(self.palette.m3.on_surface_variant);
        paragraph(ui, text, text_size::SMALL, supporting);
    }

    fn repeat(&mut self, ui: &mut egui::Ui, own: Id, id: &str, repeat: Option<&Repeat>) {
        let workflow = self.document.workflow();
        let others = workflow.steps.keys().map(String::as_str);
        let others: Vec<&str> = others.filter(|other| *other != id).collect();
        let is_on = repeat.is_some();
        let clicked = part(ui, own.with(REPEAT), |ui| {
            let enabled = is_on || !others.is_empty();
            let response = ui.add_enabled(enabled, |ui: &mut egui::Ui| {
                checkbox(ui, self.palette, is_on, REPEAT)
            });
            takes_keyboard(ui, &response);
            response.clicked()
        });
        if clicked {
            // A step that leads here can be repeated; any other is a problem.
            let before = workflow.links.iter().find(|link| link.to == id);
            let before = before.map(|link| link.from.as_str());
            let from = before.filter(|from| others.contains(from));
            let from = from.or_else(|| others.first().copied()).unwrap_or(id);
            let repeat = (!is_on).then(|| Repeat {
                from: from.to_string(),
                max_attempts: NEW_ATTEMPTS,
            });
            self.set_step(id, StepChange::Repeat(repeat));
        }
        let Some(repeat) = repeat else {
            return;
        };
        let from = Some(repeat.from.as_str());
        if let Some(from) = self.choice(ui, own, (REPEAT_FROM, REPEAT_FROM), &others, from, false) {
            self.set_step(id, StepChange::RepeatFrom(from));
        }
        let shown = repeat.max_attempts.to_string();
        let field = (step_field(id, ATTEMPTS), ATTEMPTS, Shape::Line);
        self.text(ui, own, field, &shown, |text| {
            let most = limit(text, ATTEMPTS_RANGE)?;
            Ok(Change::Step(id.to_string(), StepChange::Attempts(most)))
        });
    }

    // ----------------------------------------------------------------- links

    /// The links that leave step `id`, and the choice of a new one.
    fn links(&mut self, ui: &mut egui::Ui, own: Id, id: &str, step: &Step) {
        self.heading(ui, "Links");
        let workflow = self.document.workflow();
        // Also a link from a step that does not exist: only here is it seen.
        let is_shown = |link: &&Link| {
            link.from == id || (link.to == id && !workflow.steps.contains_key(&link.from))
        };
        let links: Vec<&Link> = workflow.links.iter().filter(is_shown).collect();
        if links.is_empty() {
            let supporting = rgb(self.palette.m3.on_surface_variant);
            let none = "No links from this step yet.";
            paragraph(ui, none, text_size::BODY, supporting);
        }
        for (at, link) in links.into_iter().enumerate() {
            self.link_row(ui, own.with(("link", at)), link, Some(id));
        }
        self.new_link(ui, new_link_id(own), id, step);
    }

    /// One link: press it to select it, or the button beside it to remove it.
    /// The step whose settings these are is `from`.
    fn link_row(&mut self, ui: &mut egui::Ui, own: Id, link: &Link, from: Option<&str>) {
        let on = link.on.as_str();
        let text = if from == Some(link.from.as_str()) {
            format!("{on} -> {}", link.to)
        } else {
            format!("{} {on} -> {}", link.from, link.to)
        };
        let remove = format!("Remove link {text}");
        let (row, removed) = part(ui, own, |ui| {
            list_item_with(ui, self.palette, &text, None, None, false, |ui| {
                self.remove_button(ui, &remove)
            })
        });
        takes_keyboard(ui, &row);
        if removed {
            self.commands.push(Command::Unlink(link.clone()));
        } else if row.clicked() {
            let select = Selection::Link(link.clone());
            self.commands.push(Command::Select(select));
        }
        row.on_hover_text(text);
    }

    /// The choice of an exit and a target, and the button that links them.
    fn new_link(&mut self, ui: &mut egui::Ui, own: Id, id: &str, step: &Step) {
        let workflow = self.document.workflow();
        let exits: Vec<&str> = step.exits().iter().map(|exit| exit.as_str()).collect();
        let (mut on, mut to): (Exit, String) = ui
            .data(|d| d.get_temp::<(Exit, String)>(own))
            .filter(|(on, _)| step.exits().contains(on))
            .unwrap_or((step.exits()[0], String::new()));
        let label = (LINK_EXIT, LINK_EXIT);
        let chosen = self.choice(ui, own, label, &exits, Some(on.as_str()), true);
        on = chosen.and_then(|on| Exit::parse(&on)).unwrap_or(on);

        let is_free = |to: &&str| {
            let is_same = |link: &Link| link.from == id && link.on == on && link.to == *to;
            *to != id && !workflow.links.iter().any(is_same)
        };
        let targets = workflow.steps.keys().map(String::as_str);
        let targets: Vec<&str> = targets.filter(is_free).collect();
        if !targets.contains(&to.as_str()) {
            to = targets.first().copied().unwrap_or_default().to_string();
        }
        let current = Some(to.as_str());
        let label = (LINK_TARGET, LINK_TARGET);
        if let Some(chosen) = self.choice(ui, own, label, &targets, current, true) {
            to = chosen;
        }
        let can_add = !targets.is_empty();
        if !can_add {
            let supporting = rgb(self.palette.m3.on_surface_variant);
            let why = format!("No other step is left to link from `{}`.", on.as_str());
            paragraph(ui, &why, text_size::SMALL, supporting);
        }
        if self.button(ui, own.with(ADD_LINK), None, ADD_LINK, can_add) && can_add {
            self.commands.push(Command::Connect(Link {
                from: id.to_string(),
                on,
                to: to.clone(),
            }));
        }
        ui.data_mut(|d| d.insert_temp(own, (on, to)));
    }

    /// The selected link.
    fn link(&mut self, ui: &mut egui::Ui, link: &Link) {
        let ink = rgb(self.palette.m3.on_surface);
        for (what, value) in [
            ("From", link.from.as_str()),
            ("Exit", link.on.as_str()),
            ("To", link.to.as_str()),
        ] {
            paragraph(ui, &format!("{what}: {value}"), text_size::BODY, ink);
        }
        let id = workflow_id(ui.ctx()).with(REMOVE_LINK);
        if self.button(ui, id, Some(Icon::Delete), REMOVE_LINK, true) {
            self.commands.push(Command::Delete);
        }
    }

    // ----------------------------------------------------------- the workflow

    fn workflow(&mut self, ui: &mut egui::Ui) {
        let document = self.document;
        let workflow = document.workflow();
        let own = workflow_id(ui.ctx());
        let field = workflow_field(DESCRIPTION.to_string());
        let field = (field, DESCRIPTION, Shape::Area(SHORT_TEXT));
        self.text(ui, own, field, &workflow.description, |text| {
            Ok(Change::Description(text.to_string()))
        });

        self.heading(ui, "Inputs");
        for (name, input) in &workflow.inputs {
            self.input(ui, name, input);
        }
        if self.button(ui, own.with(ADD_INPUT), None, ADD_INPUT, true) {
            self.commands.push(Command::AddInput);
        }
        self.heading(ui, "Roles");
        for (name, role) in &workflow.roles {
            self.role_settings(ui, name, role);
        }
        if self.button(ui, own.with(ADD_ROLE), None, ADD_ROLE, true) {
            self.commands.push(Command::AddRole);
        }

        self.heading(ui, "Limits");
        let limits = &workflow.limits;
        type Make = fn(u32) -> Change;
        let fields: [(&str, u32, Make); 3] = [
            (AGENT_STARTS, limits.agent_starts, Change::AgentStarts),
            (MINUTES, limits.minutes, Change::Minutes),
            (PARALLEL, limits.parallel, Change::Parallel),
        ];
        for (label, value, make) in fields {
            let field = (workflow_field(label.to_string()), label, Shape::Line);
            self.text(ui, own, field, &value.to_string(), |text| {
                limit(text, 1..=u64::MAX).map(make)
            });
        }
        let shown = limits.cost_usd.map(|it| it.to_string()).unwrap_or_default();
        let field = (workflow_field(COST.to_string()), COST, Shape::Line);
        self.text(ui, own, field, &shown, |text| cost(text).map(Change::Cost));
        self.note(
            ui,
            "Empty for no limit. The cost of an agent is known only after a turn, so a run can end \
             above it. Models with no known price do not count.",
        );

        // No step shows them.
        let is_known = |id: &String| workflow.steps.contains_key(id);
        let links = workflow.links.iter();
        let lost = links.filter(|link| !is_known(&link.from) && !is_known(&link.to));
        for (at, link) in lost.enumerate() {
            if at == 0 {
                self.heading(ui, "Links between unknown steps");
            }
            self.link_row(ui, own.with(("link", at)), link, None);
        }

        self.problems(ui, None);
        let name = &document.file().name;
        let is_misnamed = workflow.name != *name && is_valid_id(name);
        let id = own.with(USE_FILE_NAME);
        if is_misnamed && self.button(ui, id, Some(Icon::Edit), USE_FILE_NAME, true) {
            self.commands.push(Command::UseFileName);
        }
    }

    /// What `named` is, and the button that removes it; whether that was pressed.
    fn title(&self, ui: &mut egui::Ui, own: Id, kind: &str, named: &Named) -> bool {
        let title = format!("{kind} {}", named.name());
        part(ui, own.with("title"), |ui| {
            let row = egui::Layout::right_to_left(egui::Align::Center);
            let size = egui::vec2(ui.available_width(), crate::material::icon_button::SIZE);
            ui.allocate_ui_with_layout(size, row, |ui| {
                let remove = format!("Remove {} {}", kind.to_lowercase(), named.name());
                let is_removed = self.remove_button(ui, &remove);
                let ink = rgb(self.palette.m3.on_surface);
                ui.with_layout(egui::Layout::left_to_right(egui::Align::Center), |ui| {
                    line(
                        ui,
                        self.palette,
                        &title,
                        text_size::BODY,
                        ink,
                        Weight::Regular,
                    )
                });
                is_removed
            })
            .inner
        })
    }

    fn input(&mut self, ui: &mut egui::Ui, name: &str, input: &Input) {
        let named = Named::Input(name.to_string());
        let own = own_id(ui.ctx(), &named);
        if self.title(ui, own, "Input", &named) {
            self.commands.push(Command::Remove(Edit::DeleteInput {
                name: name.to_string(),
            }));
        }
        self.name(ui, &named, "Name");
        let clicked = part(ui, own.with("required"), |ui| {
            let response = checkbox(ui, self.palette, input.required, "Required");
            takes_keyboard(ui, &response);
            call_it(ui, &response, &format!("Input {name} is required"));
            response.clicked()
        });
        if clicked {
            let change = Change::InputRequired(name.to_string(), !input.required);
            self.commands.push(Command::Set(change));
        }
        let field = workflow_field(format!("Default of input {name}"));
        let shown = input.default.as_deref().unwrap_or_default();
        self.text(ui, own, (field, "Default", Shape::Line), shown, |text| {
            let text = Some(text.to_string()).filter(|text| !text.is_empty());
            Ok(Change::InputDefault(name.to_string(), text))
        });
    }

    fn role_settings(&mut self, ui: &mut egui::Ui, name: &str, role: &Role) {
        let named = Named::Role(name.to_string());
        let own = own_id(ui.ctx(), &named);
        if self.title(ui, own, "Role", &named) {
            self.commands.push(Command::Remove(Edit::DeleteRole {
                name: name.to_string(),
            }));
        }
        self.name(ui, &named, "Name");
        let agents = self.document.agents();
        let names: Vec<&str> = agents.iter().map(String::as_str).collect();
        let is_known = WorkflowService::is_agent_name(agents, &role.agent);
        let label = ("Agent", &*format!("Agent of role {name}"));
        let current = Some(role.agent.as_str());
        if let Some(agent) = self.choice(ui, own, label, &names, current, is_known) {
            let change = Change::RoleAgent(name.to_string(), agent);
            self.commands.push(Command::Set(change));
        }
        let field = workflow_field(format!("Model of role {name}"));
        let shown = role.model.as_deref().unwrap_or_default();
        self.text(ui, own, (field, "Model", Shape::Line), shown, |text| {
            let text = Some(text.to_string()).filter(|text| !text.is_empty());
            Ok(Change::RoleModel(name.to_string(), text))
        });
    }
}

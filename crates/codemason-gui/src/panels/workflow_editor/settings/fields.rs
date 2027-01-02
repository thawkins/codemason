//! The fields of a form in the settings of an Ask step: adding, moving and removing
//! them, and what each of them asks for.
//!
//! Dependencies: `egui`, `codemason-app-core` for the document, and
//! [`crate::material`].

use codemason_app_core::workflow_editor::{Field, FieldType, FormField, MAX_FIELDS, Named, With};

use super::changes::{Change, FieldChange, StepChange};
use super::ids::{go_to_name, own_id};
use super::{SHORT_TEXT, Settings, Shape, call_it, number, part};
use crate::icons::Icon;
use crate::material::checkbox::checkbox;
use crate::material::icon_button::{IconButtonKind, icon_button};
use crate::panels::workflow_tab::keyboard::takes_keyboard;

/// The button that adds a field to the form.
pub const ADD_FIELD: &str = "Add field";

/// Label of the choice of what a field takes.
pub const FIELD_TYPE: &str = "Type";

/// What a field can take, in words.
pub const FIELD_TYPES: [(FieldType, &str); 4] = [
    (FieldType::Text, "Text"),
    (FieldType::Number, "Number"),
    (FieldType::Choice, "Choice"),
    (FieldType::YesNo, "Yes or no"),
];

/// Label of the field with what a person sees as the name of a field.
pub const FIELD_LABEL: &str = "Label";

/// Label of the field with the line under a field.
pub const FIELD_HELP: &str = "Help";

/// Label of the field with what a field holds at first.
pub const STARTING_VALUE: &str = "Starting value";

/// The choice of no starting value.
pub const NO_STARTING_VALUE: &str = "(none)";

/// Label of the field with the options of a choice.
pub const OPTIONS: &str = "Options, one to a line";

/// Label of the tick that a field must be filled in.
pub const REQUIRED: &str = "Required";

/// Label of the tick that a yes or no starts with yes.
pub const TICKED: &str = "Ticked at first";

/// `text`, or none when it is empty.
fn filled(text: &str) -> Option<String> {
    Some(text.to_string()).filter(|text| !text.is_empty())
}

impl Settings<'_> {
    /// The form of step `id`.
    pub(super) fn fields(&mut self, ui: &mut egui::Ui, id: &str, fields: &[FormField]) {
        self.heading(ui, "Fields of the form");
        for (at, field) in fields.iter().enumerate() {
            self.form_field(ui, id, field, (at, fields.len()));
        }
        let can_add = fields.len() < MAX_FIELDS;
        let own = own_id(ui.ctx(), &Named::Step(id.to_string()));
        if self.button(ui, own.with(ADD_FIELD), None, ADD_FIELD, can_add) && can_add {
            let field = self.document.new_form_field(id);
            let (step, name) = (id.to_string(), field.name.clone());
            go_to_name(ui.ctx(), &Named::Field { step, name });
            self.set_step(id, StepChange::AddField(field));
        }
        if !can_add {
            self.note(ui, &format!("A form has at most {MAX_FIELDS} fields."));
        }
    }

    /// The settings of the field that is at `at` of `count`.
    fn form_field(
        &mut self,
        ui: &mut egui::Ui,
        id: &str,
        field: &FormField,
        (at, count): (usize, usize),
    ) {
        let name = field.name.as_str();
        let named = Named::Field {
            step: id.to_string(),
            name: name.to_string(),
        };
        let own = own_id(ui.ctx(), &named);
        if self.title(ui, own, "Field", &named) {
            self.set_step(id, StepChange::RemoveField(name.to_string()));
        }
        self.places(ui, own, id, name, (at > 0, at + 1 < count));
        self.name(ui, &named, "Name");
        let (shown, hint) = (
            field.label.as_deref(),
            "What the person sees. Empty for the name.",
        );
        self.line_of(ui, own, id, name, FIELD_LABEL, shown, FieldChange::Label);
        self.note(ui, hint);

        let words = FIELD_TYPES.map(|(_, word)| word);
        let current = FIELD_TYPES.iter().find(|(kind, _)| *kind == field.kind);
        let label = (FIELD_TYPE, &*Field::of_form(id, FIELD_TYPE, name).name);
        let chosen = self.choice(ui, own, label, &words, current.map(|(_, word)| *word), true);
        let chosen = FIELD_TYPES
            .iter()
            .find(|(_, word)| chosen.as_deref() == Some(*word));
        if let Some((kind, _)) = chosen {
            self.set_field(id, name, FieldChange::Type(*kind));
        }

        if field.kind == FieldType::Choice {
            let setting = Field::of_form(id, "Options", name);
            let setting = (setting, OPTIONS, Shape::Area(SHORT_TEXT));
            self.text(ui, own, setting, &field.options.join("\n"), |text| {
                // An empty line stays one, so that the next option can be typed.
                let options = if text.is_empty() {
                    Vec::new()
                } else {
                    text.split('\n').map(str::to_string).collect()
                };
                Ok(of_field(id, name, FieldChange::Options(options)))
            });
        }
        self.starting_value(ui, own, id, field);
        if field.kind != FieldType::YesNo
            && self.tick(
                ui,
                own,
                REQUIRED,
                field.required,
                &format!("Field {name} is required"),
            )
        {
            self.set_field(id, name, FieldChange::Required(!field.required));
        }
        let help = field.help.as_deref();
        self.line_of(ui, own, id, name, FIELD_HELP, help, FieldChange::Help);
    }

    /// The buttons that move the field `name`, which can go up, or down.
    fn places(
        &mut self,
        ui: &mut egui::Ui,
        own: egui::Id,
        id: &str,
        name: &str,
        can: (bool, bool),
    ) {
        ui.horizontal(|ui| {
            for (is_up, can_go, icon, word) in [
                (true, can.0, Icon::ArrowUpward, "up"),
                (false, can.1, Icon::ArrowDownward, "down"),
            ] {
                let label = format!("Move field {name} {word}");
                let is_pressed = part(ui, own.with(word), |ui| {
                    let response = ui.add_enabled(can_go, |ui: &mut egui::Ui| {
                        icon_button(
                            ui,
                            self.palette,
                            IconButtonKind::Standard,
                            icon,
                            &label,
                            None,
                        )
                    });
                    takes_keyboard(ui, &response);
                    response.clicked()
                });
                if is_pressed {
                    let name = name.to_string();
                    self.set_step(id, StepChange::MoveField { name, is_up });
                }
            }
        });
    }

    /// What the field holds at first.
    fn starting_value(&mut self, ui: &mut egui::Ui, own: egui::Id, id: &str, field: &FormField) {
        let name = field.name.as_str();
        let setting = Field::of_form(id, STARTING_VALUE, name);
        let shown = field.default.is_some().then(|| field.starting_text());
        let shown = shown.unwrap_or_default();
        match field.kind {
            FieldType::YesNo => {
                let is_ticked = shown == "yes";
                let reads = format!("Field {name} is ticked at first");
                if self.tick(ui, own, TICKED, is_ticked, &reads) {
                    let to = (!is_ticked).then(|| With::Text("yes".to_string()));
                    self.set_field(id, name, FieldChange::Default(to));
                }
            }
            FieldType::Choice => {
                let options = field.options.iter().map(String::as_str);
                let options = options.filter(|option| !option.is_empty());
                let names: Vec<&str> = std::iter::once(NO_STARTING_VALUE).chain(options).collect();
                let current = if shown.is_empty() {
                    NO_STARTING_VALUE
                } else {
                    &shown
                };
                let label = (STARTING_VALUE, &*setting.name);
                if let Some(to) = self.choice(ui, own, label, &names, Some(current), false) {
                    let to = Some(to).filter(|to| to != NO_STARTING_VALUE);
                    self.set_field(id, name, FieldChange::Default(to.map(With::Text)));
                }
            }
            FieldType::Text | FieldType::Number => {
                let is_number = field.kind == FieldType::Number;
                let setting = (setting, STARTING_VALUE, Shape::Line);
                self.text(ui, own, setting, &shown, |text| {
                    let to = if text.is_empty() {
                        None
                    } else if is_number {
                        Some(number(text)?)
                    } else {
                        Some(With::Text(text.to_string()))
                    };
                    Ok(of_field(id, name, FieldChange::Default(to)))
                });
            }
        }
    }

    /// A tick of a field, which a screen reader calls `reads`; whether it was pressed.
    fn tick(
        &self,
        ui: &mut egui::Ui,
        own: egui::Id,
        label: &str,
        is_on: bool,
        reads: &str,
    ) -> bool {
        part(ui, own.with(label), |ui| {
            let response = checkbox(ui, self.palette, is_on, label);
            takes_keyboard(ui, &response);
            call_it(ui, &response, reads);
            response.clicked()
        })
    }

    /// One line of the field `name`, which can be empty.
    #[allow(clippy::too_many_arguments)]
    fn line_of(
        &mut self,
        ui: &mut egui::Ui,
        own: egui::Id,
        id: &str,
        name: &str,
        label: &str,
        shown: Option<&str>,
        change: fn(Option<String>) -> FieldChange,
    ) {
        let setting = (Field::of_form(id, label, name), label, Shape::Line);
        self.text(ui, own, setting, shown.unwrap_or_default(), |text| {
            Ok(of_field(id, name, change(filled(text))))
        });
    }

    /// Ask for a change of a field that is not typed.
    fn set_field(&mut self, id: &str, name: &str, change: FieldChange) {
        self.set_step(id, StepChange::OfField(name.to_string(), change));
    }
}

/// The change of the field `name` in the form of step `id`.
fn of_field(id: &str, name: &str, change: FieldChange) -> Change {
    Change::Step(
        id.to_string(),
        StepChange::OfField(name.to_string(), change),
    )
}

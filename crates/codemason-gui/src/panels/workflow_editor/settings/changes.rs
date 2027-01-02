//! The changes that the settings of the workflow editor ask for, and the edits
//! that make them.
//!
//! Dependencies: `codemason-app-core` for the document and its edits.

use codemason_app_core::workflow_editor::{
    Compare, Document, Edit, Field, FieldType, FormField, Input, Limits, Named, Owner, Repeat,
    Role, Step, With, Workflow, free_id,
};

use super::{ATTEMPTS, STARTING_VALUE, WITH};

/// One changed setting. It is made on the document as it is by then, so that two
/// changes in one frame both count.
#[derive(Debug, Clone, PartialEq)]
pub(in crate::panels::workflow_editor) enum Change {
    Description(String),
    AgentStarts(u32),
    Minutes(u32),
    Parallel(u32),
    Cost(Option<f64>),
    InputRequired(String, bool),
    InputDefault(String, Option<String>),
    RoleAgent(String, String),
    RoleModel(String, Option<String>),
    /// The change of a step.
    Step(String, StepChange),
}

/// One changed setting of a step.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(in crate::panels::workflow_editor) enum StepChange {
    Role(String),
    Prompt(String),
    Run(String),
    Message(String),
    Blueprint(String),
    Context(String),
    TeamModel(Option<String>),
    Goal(String),
    SharedWindow(String),
    Timeout(Option<u64>),
    Repeat(Option<Repeat>),
    RepeatFrom(String),
    Attempts(u32),
    Items(String),
    MostItems(u32),
    AtOnce(Option<u32>),
    Value(String),
    Field(Option<String>),
    /// How it compares, and the `with` that fits.
    Compare(Compare, With),
    With(With),
    /// A new field at the end of a form.
    AddField(FormField),
    /// The field of this name goes.
    RemoveField(String),
    /// The field of this name changes places with the one before it, or after it.
    MoveField {
        name: String,
        is_up: bool,
    },
    /// The change of the field of this name.
    OfField(String, FieldChange),
}

/// One changed setting of a field in a form.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(in crate::panels::workflow_editor) enum FieldChange {
    Label(Option<String>),
    Type(FieldType),
    Help(Option<String>),
    Required(bool),
    Default(Option<With>),
    Options(Vec<String>),
}

impl FieldChange {
    /// Make it in `field`.
    fn make(self, field: &mut FormField) {
        match self {
            Self::Label(to) => field.label = to,
            Self::Type(to) => *field = field.clone().with_type(to),
            Self::Help(to) => field.help = to,
            Self::Required(to) => field.required = to,
            Self::Default(to) => field.default = to,
            Self::Options(to) => field.options = to,
        }
    }
}

impl Change {
    /// The field whose unfinished text no longer counts once it is made.
    pub(in crate::panels::workflow_editor) fn field_that_goes(&self) -> Option<Field> {
        match self {
            Self::Step(id, StepChange::Repeat(None)) => Some(step_field(id, ATTEMPTS)),
            // A number that is half typed stays, when the new comparison has one too.
            Self::Step(id, StepChange::Compare(_, With::Text(_)) | StepChange::With(_)) => {
                Some(step_field(id, WITH))
            }
            Self::Step(id, StepChange::OfField(name, FieldChange::Type(_))) => {
                Some(Field::of_form(id, STARTING_VALUE, name))
            }
            Self::Step(..)
            | Self::Description(_)
            | Self::AgentStarts(_)
            | Self::Minutes(_)
            | Self::Parallel(_)
            | Self::Cost(_)
            | Self::InputRequired(..)
            | Self::InputDefault(..)
            | Self::RoleAgent(..)
            | Self::RoleModel(..) => None,
        }
    }

    /// The edit that makes it in `workflow`, or `None` when what it is about is
    /// gone.
    pub(in crate::panels::workflow_editor) fn edit(self, workflow: &Workflow) -> Option<Edit> {
        let limits = workflow.limits;
        Some(match self {
            Self::Description(text) => Edit::SetDescription(text),
            Self::AgentStarts(agent_starts) => Edit::SetLimits(Limits {
                agent_starts,
                ..limits
            }),
            Self::Minutes(minutes) => Edit::SetLimits(Limits { minutes, ..limits }),
            Self::Parallel(parallel) => Edit::SetLimits(Limits { parallel, ..limits }),
            Self::Cost(cost_usd) => Edit::SetLimits(Limits { cost_usd, ..limits }),
            Self::InputRequired(name, required) => {
                let old = workflow.inputs.get(&name)?.clone();
                let input = Input { required, ..old };
                Edit::SetInput { name, input }
            }
            Self::InputDefault(name, default) => {
                let old = workflow.inputs.get(&name)?.clone();
                let input = Input { default, ..old };
                Edit::SetInput { name, input }
            }
            Self::RoleAgent(name, agent) => {
                let old = workflow.roles.get(&name)?.clone();
                let role = Role { agent, ..old };
                Edit::SetRole { name, role }
            }
            Self::RoleModel(name, model) => {
                let old = workflow.roles.get(&name)?.clone();
                let role = Role { model, ..old };
                Edit::SetRole { name, role }
            }
            Self::Step(id, change) => {
                let mut step = workflow.steps.get(&id)?.clone();
                change.make(&mut step);
                Edit::SetStep { id, step }
            }
        })
    }
}

impl StepChange {
    /// Make it in `step`. One that does not fit its type changes nothing.
    fn make(self, step: &mut Step) {
        match (self, step) {
            (Self::Role(to), Step::Agent { role, .. }) => *role = to,
            (Self::Role(to), Step::Check { role, .. } | Step::Foreach { role, .. }) => {
                *role = Some(to)
            }
            (Self::Prompt(to), Step::Agent { prompt, .. }) => *prompt = to,
            (Self::Prompt(to), Step::Check { prompt, .. } | Step::Foreach { prompt, .. }) => {
                *prompt = Some(to)
            }
            (Self::Run(to), Step::Command { run, .. }) => *run = to,
            (Self::Run(to), Step::Check { run, .. } | Step::Foreach { run, .. }) => *run = Some(to),
            (Self::Message(to), Step::Ask { message, .. } | Step::Approval { message }) => {
                *message = to;
            }
            (Self::Blueprint(to), Step::Team { blueprint, .. }) => *blueprint = to,
            (Self::Context(to), Step::Team { context, .. }) => *context = to,
            (Self::TeamModel(to), Step::Team { model, .. }) => *model = to,
            (Self::Goal(to), Step::Desktop { goal, .. }) => *goal = to,
            (Self::SharedWindow(to), Step::Desktop { app, .. }) => *app = to,
            (Self::Timeout(Some(to)), Step::Desktop { timeout_secs, .. }) => *timeout_secs = to,
            (
                Self::Timeout(to),
                Step::Agent { timeout_secs, .. }
                | Step::Command { timeout_secs, .. }
                | Step::Check { timeout_secs, .. }
                | Step::Foreach { timeout_secs, .. }
                | Step::Team { timeout_secs, .. },
            ) => *timeout_secs = to,
            (Self::Items(to), Step::Foreach { items, .. }) => *items = to,
            (Self::MostItems(to), Step::Foreach { max_items, .. }) => *max_items = to,
            (Self::AtOnce(to), Step::Foreach { parallel, .. }) => *parallel = to,
            (Self::Value(to), Step::Condition { value, .. }) => *value = to,
            (Self::Field(to), Step::Condition { field, .. }) => *field = to,
            (Self::Compare(to, fitting), Step::Condition { compare, with, .. }) => {
                *compare = to;
                *with = fitting;
            }
            (Self::With(to), Step::Condition { with, .. }) => *with = to,
            (Self::Repeat(to), Step::Check { repeat, .. }) => *repeat = to,
            (
                Self::RepeatFrom(to),
                Step::Check {
                    repeat: Some(repeat),
                    ..
                },
            ) => repeat.from = to,
            (
                Self::Attempts(to),
                Step::Check {
                    repeat: Some(repeat),
                    ..
                },
            ) => repeat.max_attempts = to,
            (Self::AddField(field), Step::Ask { fields, .. }) => fields.push(field),
            (Self::RemoveField(name), Step::Ask { fields, .. }) => {
                fields.retain(|field| field.name != name);
            }
            (Self::MoveField { name, is_up }, Step::Ask { fields, .. }) => {
                let at = fields.iter().position(|field| field.name == name);
                let first = at.and_then(|at| if is_up { at.checked_sub(1) } else { Some(at) });
                if let Some(first) = first.filter(|first| first + 1 < fields.len()) {
                    fields.swap(first, first + 1);
                }
            }
            (Self::OfField(name, change), Step::Ask { fields, .. }) => {
                if let Some(field) = fields.iter_mut().find(|field| field.name == name) {
                    change.make(field);
                }
            }
            (
                Self::Role(_)
                | Self::Prompt(_)
                | Self::Run(_)
                | Self::Message(_)
                | Self::Blueprint(_)
                | Self::Context(_)
                | Self::TeamModel(_)
                | Self::Goal(_)
                | Self::SharedWindow(_)
                | Self::Timeout(_)
                | Self::Repeat(_)
                | Self::RepeatFrom(_)
                | Self::Attempts(_)
                | Self::Items(_)
                | Self::MostItems(_)
                | Self::AtOnce(_)
                | Self::Value(_)
                | Self::Field(_)
                | Self::Compare(..)
                | Self::With(_)
                | Self::AddField(_)
                | Self::RemoveField(_)
                | Self::MoveField { .. }
                | Self::OfField(..),
                Step::Agent { .. }
                | Step::Command { .. }
                | Step::Check { .. }
                | Step::Foreach { .. }
                | Step::Team { .. }
                | Step::Desktop { .. }
                | Step::Condition { .. }
                | Step::Ask { .. }
                | Step::Approval { .. },
            ) => {}
        }
    }
}

/// The edit that has the work of `id`, a check or a For each step, done by an agent,
/// or by a command.
pub(in crate::panels::workflow_editor) fn switch_worker(
    workflow: &Workflow,
    id: &str,
    by_agent: bool,
) -> Option<Edit> {
    let mut step = workflow.steps.get(id)?.clone();
    let (Step::Check {
        role, prompt, run, ..
    }
    | Step::Foreach {
        role, prompt, run, ..
    }) = &mut step
    else {
        return None;
    };
    if by_agent {
        // As in a new step. Without a role the problems say what to do.
        let first = || workflow.roles.keys().next().cloned().unwrap_or_default();
        *role = Some(role.take().unwrap_or_else(first));
        *prompt = Some(prompt.take().unwrap_or_default());
        *run = None;
    } else {
        *role = None;
        *prompt = None;
        *run = Some(run.take().unwrap_or_default());
    }
    let id = id.to_string();
    Some(Edit::SetStep { id, step })
}

/// A new input, or a new role, and the edit that adds it.
pub(in crate::panels::workflow_editor) fn new_entry(
    document: &Document,
    is_role: bool,
) -> (Named, Edit) {
    let workflow = document.workflow();
    // Not one that is being typed, which would be refused as taken then.
    let typed = document.typed_name().map(|(_, text)| text).into_iter();
    if is_role {
        let used = workflow.roles.keys().map(String::as_str);
        let name = free_id("role", used.chain(typed));
        let agent = "general".to_string();
        let role = Role { agent, model: None };
        (Named::Role(name.clone()), Edit::SetRole { name, role })
    } else {
        let used = workflow.inputs.keys().map(String::as_str);
        let name = free_id("input", used.chain(typed));
        let input = Input {
            required: true,
            default: None,
        };
        (Named::Input(name.clone()), Edit::SetInput { name, input })
    }
}

/// A field of step `id`.
pub(in crate::panels::workflow_editor) fn step_field(id: &str, name: &str) -> Field {
    Field {
        owner: Owner::Step(id.to_string()),
        name: name.to_string(),
    }
}

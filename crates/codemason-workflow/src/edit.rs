//! The edits a person can make to a workflow file's text.
//!
//! [`apply`] makes one [`Edit`] on the parsed [`Workflow`], puts the difference
//! into the text with [`mod@crate::splice`], and parses the result again. Unless
//! that gives exactly the changed workflow the edit is refused, so a fault here
//! cannot damage a file unseen. Dependencies: `serde_json`, `thiserror`.

use std::collections::{BTreeMap, BTreeSet};

use serde_json::Value;

use crate::model::{
    Input, Limits, Link, ParseError, Role, Step, Workflow, is_valid_id, needed_version,
};
use crate::splice::{Rename, SpliceError, splice};
use crate::template::{Reference, rename_references, scan};

/// One change to a workflow. The result need not be valid, only well-formed:
/// [`validate`](crate::validate()) reports what is wrong with it.
///
/// Links, `repeat.from`, roles of steps and templates may name something that
/// does not exist. Adding it, or renaming something to that name, makes them
/// refer to it.
#[derive(Debug, Clone, PartialEq)]
pub enum Edit {
    /// Add a step, and with it a role and a position if given.
    AddStep {
        /// Id of the new step.
        id: String,
        /// The step.
        step: Step,
        /// Name and contents of a role to add in the same edit.
        role: Option<(String, Role)>,
        /// Position, rounded to whole points.
        at: Option<[f64; 2]>,
    },
    /// Remove a step, its links and its position. A `repeat.from` or a template
    /// that names it stays, as removing it would change what another step does.
    DeleteStep {
        /// Id of the step.
        id: String,
    },
    /// Give a step another id, also where links, `repeat.from`, `layout` and
    /// templates name it. A position left over under the new id is dropped.
    RenameStep {
        /// Current id.
        from: String,
        /// New id.
        to: String,
    },
    /// Replace the contents of a step. Meant for contents of the same type:
    /// another type is refused with [`EditError::Mismatch`] when the text holds
    /// an explicit `null` for a field that only the old type has.
    SetStep {
        /// Id of the step.
        id: String,
        /// Its new contents.
        step: Step,
    },
    /// Add a link between two steps.
    AddLink(Link),
    /// Remove a link; one of them when the file holds it more than once.
    DeleteLink(Link),
    /// Store positions by step id, rounded to whole points.
    MoveSteps(BTreeMap<String, [f64; 2]>),
    /// Remove all stored positions, so that the steps are arranged.
    Arrange,
    /// Set the workflow's name.
    SetName(String),
    /// Set the description; an empty one is removed.
    SetDescription(String),
    /// Set the run limits.
    SetLimits(Limits),
    /// Add an input, or replace the one with this name.
    SetInput {
        /// Name of the input.
        name: String,
        /// Its contents.
        input: Input,
    },
    /// Remove an input. Templates that name it stay.
    DeleteInput {
        /// Name of the input.
        name: String,
    },
    /// Give an input another name, also in templates.
    RenameInput {
        /// Current name.
        from: String,
        /// New name.
        to: String,
    },
    /// Give a field of a form another name, also in templates and in the conditions
    /// that read it.
    RenameField {
        /// Id of the Ask step.
        step: String,
        /// Current name.
        from: String,
        /// New name.
        to: String,
    },
    /// Add a role, or replace the one with this name.
    SetRole {
        /// Name of the role.
        name: String,
        /// Its contents.
        role: Role,
    },
    /// Remove a role. Steps that name it stay as they are.
    DeleteRole {
        /// Name of the role.
        name: String,
    },
    /// Give a role another name, also in the steps that use it.
    RenameRole {
        /// Current name.
        from: String,
        /// New name.
        to: String,
    },
}

/// A text after an edit, and the workflow it holds.
#[derive(Debug, Clone, PartialEq)]
pub struct Edited {
    /// The new text.
    pub text: String,
    /// What the new text parses to.
    pub workflow: Workflow,
}

/// Why an edit was refused.
#[derive(Debug, thiserror::Error)]
pub enum EditError {
    /// The text is not a workflow.
    #[error(transparent)]
    Parse(#[from] ParseError),
    /// The step, link, input or role does not exist.
    #[error("`{0}` does not exist")]
    Unknown(String),
    /// Another step, input or role has this name.
    #[error("`{0}` is already used")]
    Taken(String),
    /// Not a name that a workflow, step, input or role can have.
    #[error("`{0}` must be lowercase letters, digits, - or _")]
    InvalidId(String),
    /// The same link exists.
    #[error("this link already exists")]
    DuplicateLink,
    /// The position for this step is infinite or not a number.
    #[error("the position of `{0}` is not a finite number")]
    NotFinite(String),
    /// The text could not be changed.
    #[error(transparent)]
    Splice(#[from] SpliceError),
    /// The changed text does not hold the changed workflow.
    #[error("the edit could not be made safely")]
    Mismatch,
}

/// Make `edit` in `text`, a workflow file, and leave the rest as it is written.
///
/// An edit that changes nothing returns the same text. A string that changes is
/// written anew as a whole: a prompt or message with a renamed reference can get
/// other JSON escapes for the same characters, such as `/` for `\/`.
///
/// # Errors
/// [`EditError`] when `text` is not a workflow, when the edit names something
/// that does not exist or a name that cannot be used, and when the text cannot
/// be changed safely.
pub fn apply(text: &str, edit: &Edit) -> Result<Edited, EditError> {
    let mut before = Workflow::parse(text)?;
    let mut text = text.to_owned();
    let (workflow, renames) = changed(&before, edit)?;

    // `splice` cannot give a member a key that the text still has elsewhere, so
    // a position left over under the new id goes first.
    if let Edit::RenameStep { to, .. } = edit
        && !renames.is_empty()
        && before.layout.contains_key(to)
    {
        let mut cleaned = before.clone();
        cleaned.layout.remove(to);
        text = splice(&text, &value(&before)?, &value(&cleaned)?, &[])?;
        before = cleaned;
    }
    if workflow != before {
        text = splice(&text, &value(&before)?, &value(&workflow)?, &renames)?;
    }

    match Workflow::parse(&text) {
        Ok(parsed) if parsed == workflow => Ok(Edited { text, workflow }),
        Ok(_) | Err(_) => Err(EditError::Mismatch),
    }
}

/// The text of a workflow without steps, named `name`.
pub fn new_text(name: &str) -> String {
    let name = Value::from(name);
    format!("{{\n  \"version\": 1,\n  \"name\": {name},\n  \"steps\": {{}}\n}}\n")
}

/// The first of `<kind>-1`, `<kind>-2`, ... that is not in `used`.
pub fn free_id<'a>(kind: &str, used: impl Iterator<Item = &'a str>) -> String {
    let used: BTreeSet<&str> = used.collect();
    let mut number = 1_usize;
    loop {
        let id = format!("{kind}-{number}");
        if !used.contains(id.as_str()) {
            return id;
        }
        number += 1;
    }
}

fn value(workflow: &Workflow) -> Result<Value, ParseError> {
    Ok(serde_json::to_value(workflow)?)
}

/// `before` with `edit` made, and the keys that keep their place in the text.
fn changed(before: &Workflow, edit: &Edit) -> Result<(Workflow, Vec<Rename>), EditError> {
    let mut workflow = before.clone();
    let w = &mut workflow;
    let mut renames = Vec::new();
    match edit {
        Edit::AddStep { id, step, role, at } => {
            insert_new(&mut w.steps, id, step)?;
            if let Some((name, role)) = role {
                insert_new(&mut w.roles, name, role)?;
            }
            // Without `at`, a position left over from another step is not this one's.
            w.layout.remove(id);
            if let Some(at) = at {
                w.layout.insert(id.clone(), whole_points(id, *at)?);
            }
        }
        Edit::DeleteStep { id } => {
            remove(&mut w.steps, id)?;
            w.links.retain(|link| link.from != *id && link.to != *id);
            w.layout.remove(id);
        }
        Edit::RenameStep { from, to } => {
            if rename_key(&mut w.steps, from, to)? {
                rename_step_references(w, from, to);
                renames.push(rename("steps", from, to));
                renames.push(rename("layout", from, to));
            }
        }
        Edit::SetStep { id, step } => {
            let old = w.steps.get_mut(id);
            *old.ok_or_else(|| EditError::Unknown(id.clone()))? = step.clone();
        }
        Edit::AddLink(link) => {
            for id in [&link.from, &link.to] {
                known(&w.steps, id)?;
            }
            if w.links.contains(link) {
                return Err(EditError::DuplicateLink);
            }
            w.links.push(link.clone());
        }
        Edit::DeleteLink(link) => {
            let at = w.links.iter().position(|l| l == link).ok_or_else(|| {
                let Link { from, on, to } = link;
                EditError::Unknown(format!("{from} {} -> {to}", on.as_str()))
            })?;
            w.links.remove(at);
        }
        Edit::MoveSteps(positions) => {
            for (id, at) in positions {
                known(&w.steps, id)?;
                w.layout.insert(id.clone(), whole_points(id, *at)?);
            }
        }
        Edit::Arrange => w.layout.clear(),
        Edit::SetName(name) => {
            if *name != w.name {
                valid(name)?;
                w.name.clone_from(name);
            }
        }
        Edit::SetDescription(description) => w.description.clone_from(description),
        Edit::SetLimits(limits) => {
            w.limits = *limits;
            w.limits.cost_usd = limits.cost_usd.map(short_amount);
        }
        Edit::SetInput { name, input } => set(&mut w.inputs, name, input)?,
        Edit::DeleteInput { name } => remove(&mut w.inputs, name)?,
        Edit::RenameInput { from, to } => {
            if rename_key(&mut w.inputs, from, to)? {
                let (old, new) = (Reference::Input(from.clone()), Reference::Input(to.clone()));
                rename_in_templates(w, &old, &new);
                renames.push(rename("inputs", from, to));
            }
        }
        Edit::RenameField { step, from, to } => rename_field(w, step, from, to)?,
        Edit::SetRole { name, role } => set(&mut w.roles, name, role)?,
        Edit::DeleteRole { name } => remove(&mut w.roles, name)?,
        Edit::RenameRole { from, to } => {
            if rename_key(&mut w.roles, from, to)? {
                rename_role_references(w, from, to);
                renames.push(rename("roles", from, to));
            }
        }
    }
    if workflow != *before {
        workflow.version = workflow.version.max(needed_version(&workflow));
    }
    Ok((workflow, renames))
}

/// `amount` with at most four decimals, for the reason in [`whole_points`].
fn short_amount(amount: f64) -> f64 {
    (amount * 10_000.0).round() / 10_000.0
}

fn rename(map: &str, from: &str, to: &str) -> Rename {
    Rename {
        path: vec![map.into()],
        from: from.into(),
        to: to.into(),
    }
}

// ---- Names ----

fn valid(id: &str) -> Result<(), EditError> {
    if is_valid_id(id) {
        Ok(())
    } else {
        Err(EditError::InvalidId(id.into()))
    }
}

fn known<V>(map: &BTreeMap<String, V>, id: &str) -> Result<(), EditError> {
    if map.contains_key(id) {
        Ok(())
    } else {
        Err(EditError::Unknown(id.into()))
    }
}

/// `id` can be given to something new in `map`.
fn free<V>(map: &BTreeMap<String, V>, id: &str) -> Result<(), EditError> {
    valid(id)?;
    if map.contains_key(id) {
        Err(EditError::Taken(id.into()))
    } else {
        Ok(())
    }
}

fn insert_new<V: Clone>(
    map: &mut BTreeMap<String, V>,
    id: &str,
    value: &V,
) -> Result<(), EditError> {
    free(map, id)?;
    map.insert(id.into(), value.clone());
    Ok(())
}

/// Add or replace; a bad name written by hand can still be replaced.
fn set<V: Clone>(map: &mut BTreeMap<String, V>, id: &str, value: &V) -> Result<(), EditError> {
    if !map.contains_key(id) {
        valid(id)?;
    }
    map.insert(id.into(), value.clone());
    Ok(())
}

fn remove<V>(map: &mut BTreeMap<String, V>, id: &str) -> Result<(), EditError> {
    known(map, id)?;
    map.remove(id);
    Ok(())
}

/// Move the value of `from` to `to`; false when they are the same.
fn rename_key<V>(map: &mut BTreeMap<String, V>, from: &str, to: &str) -> Result<bool, EditError> {
    known(map, from)?;
    if from == to {
        return Ok(false);
    }
    free(map, to)?;
    if let Some(value) = map.remove(from) {
        map.insert(to.into(), value);
    }
    Ok(true)
}

/// `at` in whole points: `serde_json` does not read back every fraction that it
/// writes, and the text must hold exactly the position that the workflow has.
fn whole_points(id: &str, at: [f64; 2]) -> Result<[f64; 2], EditError> {
    if at.iter().all(|v| v.is_finite()) {
        // Adding zero turns -0 into 0.
        Ok(at.map(|v| v.round() + 0.0))
    } else {
        Err(EditError::NotFinite(id.into()))
    }
}

// ---- What refers to a name ----

fn rename_step_references(workflow: &mut Workflow, from: &str, to: &str) {
    let ends = workflow
        .links
        .iter_mut()
        .flat_map(|link| [&mut link.from, &mut link.to]);
    let repeats = workflow.steps.values_mut().filter_map(|step| match step {
        Step::Check { repeat, .. } => repeat.as_mut().map(|repeat| &mut repeat.from),
        Step::Agent { .. }
        | Step::Command { .. }
        | Step::Foreach { .. }
        | Step::Team { .. }
        | Step::Desktop { .. }
        | Step::Condition { .. }
        | Step::Ask { .. }
        | Step::Approval { .. } => None,
    });
    for id in ends.chain(repeats).filter(|id| *id == from) {
        *id = to.into();
    }

    // The step keeps its own position, or none; a left-over one is not its own.
    workflow.layout.remove(to);
    if let Some(at) = workflow.layout.remove(from) {
        workflow.layout.insert(to.into(), at);
    }

    let (old, new) = (
        Reference::StepOutput(from.into()),
        Reference::StepOutput(to.into()),
    );
    rename_in_templates(workflow, &old, &new);

    // Also answers of fields that the form does not have any more.
    let mut fields = BTreeSet::new();
    for template in templates(workflow) {
        fields.extend(scan(template).filter_map(|found| match found {
            Ok(Reference::Answer { step, field }) if step == from => Some(field),
            Ok(_) | Err(_) => None,
        }));
    }
    for field in fields {
        let of = |step: &str| Reference::Answer {
            step: step.into(),
            field: field.clone(),
        };
        rename_in_templates(workflow, &of(from), &of(to));
    }
}

fn rename_field(
    workflow: &mut Workflow,
    step: &str,
    from: &str,
    to: &str,
) -> Result<(), EditError> {
    let Some(Step::Ask { fields, .. }) = workflow.steps.get_mut(step) else {
        return Err(EditError::Unknown(step.into()));
    };
    let is_taken = fields.iter().any(|field| field.name == to);
    let field = fields.iter_mut().find(|field| field.name == from);
    let field = field.ok_or_else(|| EditError::Unknown(from.into()))?;
    if from == to {
        return Ok(());
    }
    valid(to)?;
    if is_taken {
        return Err(EditError::Taken(to.into()));
    }
    field.name = to.into();

    let of = |field: &str| Reference::Answer {
        step: step.into(),
        field: field.into(),
    };
    rename_in_templates(workflow, &of(from), &of(to));
    let output = Reference::StepOutput(step.into()).placeholder();
    for other in workflow.steps.values_mut() {
        if let Step::Condition {
            value,
            field: Some(field),
            ..
        } = other
            && *value == output
            && field == from
        {
            *field = to.into();
        }
    }
    Ok(())
}

fn rename_role_references(workflow: &mut Workflow, from: &str, to: &str) {
    let roles = workflow.steps.values_mut().filter_map(|step| match step {
        Step::Agent { role, .. } => Some(role),
        Step::Check { role, .. } | Step::Foreach { role, .. } => role.as_mut(),
        Step::Command { .. }
        | Step::Team { .. }
        | Step::Desktop { .. }
        | Step::Condition { .. }
        | Step::Ask { .. }
        | Step::Approval { .. } => None,
    });
    for role in roles.filter(|role| *role == from) {
        *role = to.into();
    }
}

/// Rename in prompts, messages, lists and compared values. A `run` has no templates.
fn rename_in_templates(workflow: &mut Workflow, from: &Reference, to: &Reference) {
    for template in templates(workflow) {
        *template = rename_references(template, from, to);
    }
}

/// Every prompt, message, list and compared value.
fn templates(workflow: &mut Workflow) -> impl Iterator<Item = &mut String> {
    let templates = workflow.steps.values_mut().flat_map(|step| match step {
        Step::Agent { prompt, .. } => [Some(prompt), None],
        Step::Check { prompt, .. } => [prompt.as_mut(), None],
        Step::Foreach { items, prompt, .. } => [Some(items), prompt.as_mut()],
        Step::Team { context, .. } => [Some(context), None],
        Step::Desktop { goal, .. } => [Some(goal), None],
        Step::Condition { value, .. } => [Some(value), None],
        Step::Ask { message, .. } | Step::Approval { message } => [Some(message), None],
        Step::Command { .. } => [None, None],
    });
    templates.flatten()
}

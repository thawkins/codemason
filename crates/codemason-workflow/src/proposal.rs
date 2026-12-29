//! A list of changes to a workflow, made as a whole or not at all.
//!
//! [`Proposal::new`] makes the [`Change`]s in a text and records what each one
//! did, its [`Effect`]s: that is what a person is shown. [`Proposal::apply`]
//! makes them again in the text as it is then, and refuses the whole list unless
//! each change still has exactly the effects that were shown. [`preview`] gives
//! the result with what was removed still in it, to draw. Dependencies:
//! `serde`, `thiserror`, and [`crate::edit`] for the edits themselves.

use std::collections::{BTreeMap, BTreeSet};

use serde::{Deserialize, Serialize};

use crate::edit::{Edit, EditError, Edited, apply};
use crate::layout::CARD;
use crate::model::{Exit, Input, Limits, Link, Role, Step, Workflow};

/// One change in a list, as the agent sends it:
/// `{"op": "add_step", "id": "...", "step": {...}}`.
///
/// Each is the [`Edit`] of the same name. A workflow cannot be renamed by a
/// list, and positions cannot be set.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "op", rename_all = "snake_case", deny_unknown_fields)]
pub enum Change {
    /// Add a step.
    AddStep {
        /// Id of the new step.
        id: String,
        /// The step.
        step: Step,
    },
    /// Remove a step and its links.
    DeleteStep {
        /// Id of the step.
        id: String,
    },
    /// Give a step another id, also where it is referred to.
    RenameStep {
        /// Current id.
        from: String,
        /// New id.
        to: String,
    },
    /// Replace the contents of a step.
    SetStep {
        /// Id of the step.
        id: String,
        /// Its new contents.
        step: Step,
    },
    /// Add a link between two steps.
    AddLink {
        /// Source step id.
        from: String,
        /// Exit of the source.
        on: Exit,
        /// Target step id.
        to: String,
    },
    /// Remove a link.
    DeleteLink {
        /// Source step id.
        from: String,
        /// Exit of the source.
        on: Exit,
        /// Target step id.
        to: String,
    },
    /// Set the description; an empty one is removed.
    SetDescription {
        /// The description.
        text: String,
    },
    /// Set the run limits; a limit that is left out gets its default.
    SetLimits {
        /// The limits.
        limits: Limits,
    },
    /// Add an input, or replace the one with this name.
    SetInput {
        /// Name of the input.
        name: String,
        /// Its contents.
        input: Input,
    },
    /// Remove an input.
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
    /// Add a role, or replace the one with this name.
    SetRole {
        /// Name of the role.
        name: String,
        /// Its contents.
        role: Role,
    },
    /// Remove a role.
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

impl Change {
    /// The edit that makes this change; `at` is the position of an added step.
    fn edit(&self, at: Option<[f64; 2]>) -> Edit {
        let link = |from: &String, on: &Exit, to: &String| Link {
            from: from.clone(),
            on: *on,
            to: to.clone(),
        };
        match self {
            Self::AddStep { id, step } => Edit::AddStep {
                id: id.clone(),
                step: step.clone(),
                role: None,
                at,
            },
            Self::DeleteStep { id } => Edit::DeleteStep { id: id.clone() },
            Self::RenameStep { from, to } => Edit::RenameStep {
                from: from.clone(),
                to: to.clone(),
            },
            Self::SetStep { id, step } => Edit::SetStep {
                id: id.clone(),
                step: step.clone(),
            },
            Self::AddLink { from, on, to } => Edit::AddLink(link(from, on, to)),
            Self::DeleteLink { from, on, to } => Edit::DeleteLink(link(from, on, to)),
            Self::SetDescription { text } => Edit::SetDescription(text.clone()),
            Self::SetLimits { limits } => Edit::SetLimits(*limits),
            Self::SetInput { name, input } => Edit::SetInput {
                name: name.clone(),
                input: input.clone(),
            },
            Self::DeleteInput { name } => Edit::DeleteInput { name: name.clone() },
            Self::RenameInput { from, to } => Edit::RenameInput {
                from: from.clone(),
                to: to.clone(),
            },
            Self::SetRole { name, role } => Edit::SetRole {
                name: name.clone(),
                role: role.clone(),
            },
            Self::DeleteRole { name } => Edit::DeleteRole { name: name.clone() },
            Self::RenameRole { from, to } => Edit::RenameRole {
                from: from.clone(),
                to: to.clone(),
            },
        }
    }
}

/// One thing that differs after a change; `None` is "not there".
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Effect {
    /// A step was added, removed or changed.
    Step {
        /// Id of the step.
        id: String,
        /// The step before the change.
        before: Option<Step>,
        /// The step after it.
        after: Option<Step>,
    },
    /// A link was added or removed.
    Link {
        /// The link.
        link: Link,
        /// Added, or else removed.
        is_added: bool,
    },
    /// An input was added, removed or changed.
    Input {
        /// Name of the input.
        name: String,
        /// The input before the change.
        before: Option<Input>,
        /// The input after it.
        after: Option<Input>,
    },
    /// A role was added, removed or changed.
    Role {
        /// Name of the role.
        name: String,
        /// The role before the change.
        before: Option<Role>,
        /// The role after it.
        after: Option<Role>,
    },
    /// The description changed.
    Description {
        /// The description before the change.
        before: String,
        /// The description after it.
        after: String,
    },
    /// The run limits changed.
    Limits {
        /// The limits before the change.
        before: Limits,
        /// The limits after it.
        after: Limits,
    },
}

/// A change and what it did.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Item {
    /// The change.
    pub change: Change,
    /// What differs after it, positions aside.
    pub effects: Vec<Effect>,
}

/// Why a list of changes is refused. `item` counts from 0; the messages count
/// from 1.
#[derive(Debug, thiserror::Error)]
pub enum Misfit {
    /// A change cannot be made.
    #[error("change {} cannot be made: {source}", .item + 1)]
    Refused {
        /// Index of the change.
        item: usize,
        /// Why the edit was refused.
        source: EditError,
    },
    /// A change changes nothing.
    #[error("change {} changes nothing", .item + 1)]
    NoEffect {
        /// Index of the change.
        item: usize,
    },
    /// A link to delete is there more than once, so it would stay.
    #[error("change {} would leave the link: the workflow has it more than once", .item + 1)]
    Repeated {
        /// Index of the change.
        item: usize,
    },
    /// A change no longer has the effects that were shown.
    #[error("change {} no longer fits: the workflow was edited", .item + 1)]
    Differs {
        /// Index of the change.
        item: usize,
    },
    /// The list has no changes.
    #[error("there are no changes")]
    Empty,
}

/// A list of changes with the effects that each one had.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Proposal {
    items: Vec<Item>,
}

impl Proposal {
    /// Make `changes` in `text`, and record what each does. Returns the proposal
    /// and the text with every change made, without positions for new steps.
    ///
    /// # Errors
    /// [`Misfit::Empty`] without changes, [`Misfit::Refused`] when one cannot
    /// be made (also, for the first, when `text` is not a workflow),
    /// [`Misfit::NoEffect`] when one changes nothing, and [`Misfit::Repeated`]
    /// when a link to delete is there more than once.
    pub fn new(text: &str, changes: Vec<Change>) -> Result<(Self, Edited), Misfit> {
        if changes.is_empty() {
            return Err(Misfit::Empty);
        }
        let mut now = parsed(text)?;
        let mut items = Vec::with_capacity(changes.len());
        for (item, change) in changes.into_iter().enumerate() {
            let next = make(&now.text, item, &change.edit(None))?;
            let effects = effects(&now.workflow, &next.workflow);
            if effects.is_empty() {
                return Err(Misfit::NoEffect { item });
            }
            if leaves_link(&change, &next.workflow) {
                return Err(Misfit::Repeated { item });
            }
            items.push(Item { change, effects });
            now = next;
        }
        Ok((Self { items }, now))
    }

    /// The changes, in order, with their effects.
    pub fn items(&self) -> &[Item] {
        &self.items
    }

    /// The changes made in `text`, all or none. `place` gets the workflow that a
    /// new step is added to and gives the step its position.
    ///
    /// # Errors
    /// [`Misfit::Refused`] when a change cannot be made (also, for the first,
    /// when `text` is not a workflow), and [`Misfit::Differs`] when one does
    /// something else than it did in [`Proposal::new`], or leaves a link that
    /// it deletes because the text now has it twice.
    pub fn apply(
        &self,
        text: &str,
        mut place: impl FnMut(&Workflow) -> Option<[f64; 2]>,
    ) -> Result<Edited, Misfit> {
        let mut now = parsed(text)?;
        for (
            item,
            Item {
                change,
                effects: shown,
            },
        ) in self.items.iter().enumerate()
        {
            let at = match change {
                Change::AddStep { .. } => place(&now.workflow),
                _ => None,
            };
            let next = make(&now.text, item, &change.edit(at))?;
            if effects(&now.workflow, &next.workflow) != *shown
                || leaves_link(change, &next.workflow)
            {
                return Err(Misfit::Differs { item });
            }
            now = next;
        }
        Ok(now)
    }
}

/// `change` deletes a link that `after` still has: the file had it twice, so
/// "this link is gone", which is what a person is shown, is not true.
fn leaves_link(change: &Change, after: &Workflow) -> bool {
    matches!(change, Change::DeleteLink { from, on, to }
        if after.links.iter().any(|l| l.from == *from && l.on == *on && l.to == *to))
}

/// `text` as it is, and the workflow it holds.
fn parsed(text: &str) -> Result<Edited, Misfit> {
    match Workflow::parse(text) {
        Ok(workflow) => Ok(Edited {
            text: text.to_owned(),
            workflow,
        }),
        Err(error) => Err(Misfit::Refused {
            item: 0,
            source: error.into(),
        }),
    }
}

fn make(text: &str, item: usize, edit: &Edit) -> Result<Edited, Misfit> {
    apply(text, edit).map_err(|source| Misfit::Refused { item, source })
}

/// What differs between two workflows. Positions are no effect, and neither is
/// the order of the links: both are only how the file is laid out.
fn effects(before: &Workflow, after: &Workflow) -> Vec<Effect> {
    let mut effects: Vec<Effect> = differences(&before.steps, &after.steps)
        .map(|(id, before, after)| Effect::Step { id, before, after })
        .collect();

    let mut links: Vec<(Link, bool)> = only_in(&before.links, &after.links)
        .map(|link| (link, false))
        .chain(only_in(&after.links, &before.links).map(|link| (link, true)))
        .collect();
    links.sort_by(|(a, _), (b, _)| (&a.from, a.on, &a.to).cmp(&(&b.from, b.on, &b.to)));
    effects.extend(
        links
            .into_iter()
            .map(|(link, is_added)| Effect::Link { link, is_added }),
    );

    effects.extend(
        differences(&before.inputs, &after.inputs).map(|(name, before, after)| Effect::Input {
            name,
            before,
            after,
        }),
    );
    effects.extend(
        differences(&before.roles, &after.roles).map(|(name, before, after)| Effect::Role {
            name,
            before,
            after,
        }),
    );
    if before.description != after.description {
        effects.push(Effect::Description {
            before: before.description.clone(),
            after: after.description.clone(),
        });
    }
    if before.limits != after.limits {
        effects.push(Effect::Limits {
            before: before.limits,
            after: after.limits,
        });
    }
    effects
}

/// The entries that are not the same in both maps, by key.
fn differences<'a, V: Clone + PartialEq>(
    before: &'a BTreeMap<String, V>,
    after: &'a BTreeMap<String, V>,
) -> impl Iterator<Item = (String, Option<V>, Option<V>)> + 'a {
    let keys: BTreeSet<&String> = before.keys().chain(after.keys()).collect();
    keys.into_iter().filter_map(|key| {
        let (old, new) = (before.get(key), after.get(key));
        (old != new).then(|| (key.clone(), old.cloned(), new.cloned()))
    })
}

/// The links of `links` that `other` lacks, counting how often each occurs.
fn only_in<'a>(links: &'a [Link], other: &[Link]) -> impl Iterator<Item = Link> + 'a {
    let mut left = other.to_vec();
    links
        .iter()
        .filter_map(move |link| match left.iter().position(|l| l == link) {
            Some(at) => {
                left.swap_remove(at);
                None
            }
            None => Some(link.clone()),
        })
}

/// How a step or link differs in a [`Preview`].
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Mark {
    /// Added.
    New,
    /// There before and after, with other contents.
    Changed,
    /// Removed.
    Removed,
}

/// The result of changes with what was removed still in it, to draw.
///
/// It need not be a valid workflow. A renamed step is in it twice: removed
/// under its old id and new under its new one.
#[derive(Debug, Clone, PartialEq)]
pub struct Preview {
    /// The workflow after, with the removed steps, links and roles of before.
    pub workflow: Workflow,
    /// The steps that differ, by id.
    pub steps: BTreeMap<String, Mark>,
    /// The removed links, then the new ones.
    pub links: Vec<(Link, Mark)>,
}

/// `after`, with what `before` had more, and how its steps and links differ.
pub fn preview(before: &Workflow, after: &Workflow) -> Preview {
    let mut workflow = after.clone();
    let mut steps = BTreeMap::new();
    for (id, old, new) in differences(&before.steps, &after.steps) {
        let mark = match (old, new) {
            (None, _) => Mark::New,
            (Some(_), Some(_)) => Mark::Changed,
            (Some(old), None) => {
                workflow.steps.insert(id.clone(), old);
                if let Some(at) = before.layout.get(&id) {
                    workflow.layout.insert(id.clone(), *at);
                }
                Mark::Removed
            }
        };
        steps.insert(id, mark);
    }
    // One card would hide the name or the mark of the other, so one of them is
    // arranged anew. First those that were removed: the others stay if they can.
    let (removed, others): (Vec<_>, Vec<_>) =
        steps.iter().partition(|(_, mark)| **mark == Mark::Removed);
    for (id, _) in removed.into_iter().chain(others) {
        if overlaps_another(&workflow, id) {
            workflow.layout.remove(id);
        }
    }

    let mut links = Vec::new();
    for link in only_in(&before.links, &after.links) {
        workflow.links.push(link.clone());
        links.push((link, Mark::Removed));
    }
    links.extend(only_in(&after.links, &before.links).map(|link| (link, Mark::New)));

    for (name, role) in &before.roles {
        workflow
            .roles
            .entry(name.clone())
            .or_insert_with(|| role.clone());
    }

    Preview {
        workflow,
        steps,
        links,
    }
}

/// The step `id` of `workflow` is stored where its card and that of another step cover
/// each other.
fn overlaps_another(workflow: &Workflow, id: &str) -> bool {
    let Some(at) = workflow.layout.get(id) else {
        return false;
    };
    workflow.layout.iter().any(|(other, there)| {
        other != id
            && workflow.steps.contains_key(other)
            && (at[0] - there[0]).abs() < CARD[0]
            && (at[1] - there[1]).abs() < CARD[1]
    })
}

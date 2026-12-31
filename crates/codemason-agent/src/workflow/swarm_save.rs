//! Saving a swarm as a workflow (phase 4c).
//!
//! Each subtask becomes an agent step, with its agent type and model as its role.
//! Each dependency becomes a `done` link, and a dependent step's prompt carries the
//! output of what it depends on through `{{steps.<id>.output}}`, as a swarm teammate
//! receives its predecessors' results. Teammates' messages and the swarm's summary
//! are not kept: the caller says so.
//!
//! Dependencies: [`crate::team::swarm`] for the decomposition, and `codemason-workflow`
//! for the model and its validation.

use std::collections::{BTreeMap, BTreeSet};

use codemason_workflow::{
    Exit, Limits, Link, Role, Severity, Step, Workflow, is_valid_id, validate,
};
use thiserror::Error;

use crate::team::swarm::{SwarmDecomposition, SwarmSubtask};

/// The agent type of a subtask that has none, as a swarm uses.
const DEFAULT_AGENT: &str = "general";

/// Why a swarm cannot be saved as a workflow.
#[derive(Debug, Clone, PartialEq, Eq, Error)]
pub enum SaveError {
    /// The swarm has no subtasks.
    #[error("the swarm has no subtasks, so there is nothing to save")]
    Empty,
    /// Two subtasks have the same id.
    #[error("two subtasks have the id `{0}`")]
    Duplicate(String),
    /// A subtask id is not a valid step id.
    #[error("the subtask id `{0}` is not a valid step id")]
    BadId(String),
    /// A subtask depends on an id that no subtask has.
    #[error("subtask `{subtask}` depends on `{dependency}`, which is not a subtask")]
    UnknownDependency {
        /// The subtask that names the dependency.
        subtask: String,
        /// The id no subtask has.
        dependency: String,
    },
    /// The workflow built from the swarm fails validation.
    #[error("the saved workflow has errors: {0}")]
    Invalid(String),
}

/// Turn the decomposition of a swarm into a version 1 workflow named `name`.
///
/// # Arguments
/// * `name` - the workflow's name.
/// * `prompt` - the goal the swarm was made for, kept as the description.
/// * `swarm` - the subtasks, with their dependencies, agent types and models.
///
/// # Returns
/// The workflow. Its warnings (for example two parallel steps that can both write)
/// stay with the caller to show.
///
/// # Errors
/// [`SaveError`] when the swarm is empty, a subtask id repeats or is not a step id, a
/// dependency names no subtask, or the workflow built fails validation.
pub fn workflow_of_swarm(
    name: &str,
    prompt: &str,
    swarm: &SwarmDecomposition,
) -> Result<Workflow, SaveError> {
    if swarm.tasks.is_empty() {
        return Err(SaveError::Empty);
    }
    let mut ids = BTreeSet::new();
    for task in &swarm.tasks {
        if !is_valid_id(&task.id) {
            return Err(SaveError::BadId(task.id.clone()));
        }
        if !ids.insert(task.id.as_str()) {
            return Err(SaveError::Duplicate(task.id.clone()));
        }
    }
    for task in &swarm.tasks {
        if let Some(dependency) = task
            .depends_on
            .iter()
            .find(|dep| !ids.contains(dep.as_str()))
        {
            return Err(SaveError::UnknownDependency {
                subtask: task.id.clone(),
                dependency: dependency.clone(),
            });
        }
    }

    let mut steps = BTreeMap::new();
    let mut roles = BTreeMap::new();
    let mut links = Vec::new();
    for task in &swarm.tasks {
        steps.insert(
            task.id.clone(),
            Step::Agent {
                role: task.id.clone(),
                prompt: prompt_of(task),
                timeout_secs: None,
            },
        );
        roles.insert(
            task.id.clone(),
            Role {
                agent: task
                    .agent_type
                    .clone()
                    .unwrap_or_else(|| DEFAULT_AGENT.to_string()),
                model: task.model.clone(),
            },
        );
        links.extend(task.depends_on.iter().map(|dep| Link {
            from: dep.clone(),
            on: Exit::Done,
            to: task.id.clone(),
        }));
    }
    let workflow = Workflow {
        version: 1,
        name: name.to_string(),
        description: format!("Saved from a swarm: {prompt}"),
        inputs: BTreeMap::new(),
        roles,
        limits: Limits::default(),
        steps,
        links,
        layout: BTreeMap::new(),
    };

    let errors: Vec<String> = validate(&workflow)
        .into_iter()
        .filter(|issue| issue.severity == Severity::Error)
        .map(|issue| issue.message)
        .collect();
    if !errors.is_empty() {
        return Err(SaveError::Invalid(errors.join("; ")));
    }
    Ok(workflow)
}

/// The prompt of the step of `task`: its title and instructions, then the output of
/// each step it depends on.
fn prompt_of(task: &SwarmSubtask) -> String {
    let mut prompt = format!("{}\n\n{}", task.title, task.description);
    for dep in &task.depends_on {
        prompt.push_str("\n\nThe result of the step `");
        prompt.push_str(dep);
        prompt.push_str("`, which this step depends on:\n{{steps.");
        prompt.push_str(dep);
        prompt.push_str(".output}}");
    }
    prompt
}

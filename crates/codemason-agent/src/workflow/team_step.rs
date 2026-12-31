//! The Team step: a team of agents that is made from a blueprint.
//!
//! A blueprint is read when the workflow is loaded. A run keeps what was read, so
//! that it does what the person who started it was shown.
//!
//! Dependencies: [`crate::team::blueprint`] and `codemason-workflow`.

use std::collections::BTreeMap;
use std::path::Path;

use codemason_workflow::{Issue, Severity, Step, Workflow};

use crate::team::blueprint::{self, Blueprint};

/// Reads the blueprint of each Team step in `steps` of `workflow`.
///
/// # Arguments
///
/// * `workflow` - the workflow, whose own errors are found elsewhere.
/// * `skip` - whether a step is left out, because it has an error already.
/// * `working_dir` - the folder in which the workflow would run.
/// * `is_agent` - whether an agent of this name exists there.
///
/// # Returns
///
/// The blueprints that can be used, by name, and what is wrong or needs attention.
pub(super) fn load_blueprints(
    workflow: &Workflow,
    skip: impl Fn(&str) -> bool,
    working_dir: &Path,
    is_agent: impl Fn(&str) -> bool,
) -> (BTreeMap<String, Blueprint>, Vec<Issue>) {
    let mut found = BTreeMap::new();
    let mut issues = Vec::new();
    for (id, step) in &workflow.steps {
        let Step::Team {
            blueprint: name, ..
        } = step
        else {
            continue;
        };
        if skip(id) {
            continue;
        }
        let mut issue = |severity, message| {
            issues.push(Issue {
                step: Some(id.clone()),
                severity,
                message,
            });
        };
        let blueprint = match read(name, working_dir) {
            Ok(blueprint) => blueprint,
            Err(message) => {
                issue(Severity::Error, message);
                continue;
            }
        };
        let teammates = blueprint.teammates();
        for mate in teammates.iter().filter(|mate| !is_agent(&mate.agent)) {
            let message = format!(
                "blueprint `{name}`: teammate `{}` uses unknown agent `{}`",
                mate.name, mate.agent
            );
            issue(Severity::Error, message);
        }
        // The leader takes a start too.
        let (starts, limit) = (teammates.len() + 1, workflow.limits.agent_starts);
        if starts > limit as usize {
            let message = format!(
                "blueprint `{name}` starts {starts} agents with the leader, and the \
                 workflow may start {limit}"
            );
            issue(Severity::Error, message);
        }
        if teammates.is_empty() {
            let message = format!(
                "blueprint `{name}` lists no teammates; the step fails unless the \
                 leader starts one"
            );
            issue(Severity::Warning, message);
        }
        for tool in blueprint.other_tools() {
            let message = format!(
                "blueprint `{name}` also calls `{tool}`; without an allow rule for \
                 that call the step fails"
            );
            issue(Severity::Warning, message);
        }
        found.insert(name.clone(), blueprint);
    }
    (found, issues)
}

fn read(name: &str, working_dir: &Path) -> Result<Blueprint, String> {
    let Some(place) = blueprint::find(working_dir, name) else {
        let looked = blueprint::searched(working_dir).into_iter();
        let looked: Vec<String> = looked.map(|dir| dir.display().to_string()).collect();
        return Err(format!(
            "blueprint `{name}` was not found; looked in {} and in the folders above \
             the project",
            looked.join(", ")
        ));
    };
    blueprint::read(&place).map_err(|e| format!("blueprint `{name}`: {e}"))
}

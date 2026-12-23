//! Validation of a parsed [`Workflow`]: its structure and its templates.
//!
//! [`validate`] reports every fault it finds, each tied to the step it
//! concerns.

use std::collections::{BTreeMap, BTreeSet};

use crate::model::{ParseError, Step, Workflow, is_valid_id};
use crate::template::{Reference, scan};

/// How serious an [`Issue`] is.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Severity {
    /// The workflow cannot run.
    Error,
    /// The workflow can run but may not behave as intended.
    Warning,
}

/// One problem found in a workflow.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Issue {
    /// The step concerned, or `None` for the workflow as a whole.
    pub step: Option<String>,
    /// Error or warning.
    pub severity: Severity,
    /// Human-readable description.
    pub message: String,
}

fn error(step: Option<&str>, message: String) -> Issue {
    Issue {
        step: step.map(str::to_owned),
        severity: Severity::Error,
        message,
    }
}

/// Check `workflow` and return every issue found (empty when it is clean).
///
/// Path-based rules (loops, reading only earlier steps, parallel warnings) are
/// skipped when the links contain a cycle, since paths are not meaningful then.
pub fn validate(workflow: &Workflow) -> Vec<Issue> {
    let mut issues = Vec::new();
    // A workflow built or edited in code never went through `Workflow::parse`.
    if workflow.version != 1 {
        let unsupported = ParseError::UnsupportedVersion(workflow.version);
        issues.push(error(None, unsupported.to_string()));
    }
    check_names(workflow, &mut issues);
    check_limits_and_timeouts(workflow, &mut issues);
    check_steps(workflow, &mut issues);
    check_empty_text(workflow, &mut issues);
    check_links(workflow, &mut issues);
    check_templates(workflow, &mut issues);
    match find_cycle(workflow) {
        Some(members) => issues.push(error(
            members.first().map(String::as_str),
            format!("links form a cycle through steps: {}", members.join(", ")),
        )),
        None => {
            check_loops(workflow, &mut issues);
            check_template_order(workflow, &mut issues);
            check_parallel_writers(workflow, &mut issues);
        }
    }
    issues
}

fn check_names(wf: &Workflow, issues: &mut Vec<Issue>) {
    if !is_valid_id(&wf.name) {
        issues.push(error(
            None,
            format!(
                "workflow name `{}` must be lowercase letters, digits, - or _",
                wf.name
            ),
        ));
    }
    if wf.steps.is_empty() {
        issues.push(error(None, "workflow has no steps".into()));
    }
    for id in wf.steps.keys().filter(|id| !is_valid_id(id)) {
        issues.push(error(
            Some(id),
            format!("step id `{id}` must be lowercase letters, digits, - or _"),
        ));
    }
    let roles = wf.roles.keys().map(|name| ("role", name));
    let inputs = wf.inputs.keys().map(|name| ("input", name));
    for (kind, name) in roles.chain(inputs).filter(|(_, name)| !is_valid_id(name)) {
        issues.push(error(
            None,
            format!("{kind} name `{name}` must be lowercase letters, digits, - or _"),
        ));
    }
}

fn check_limits_and_timeouts(wf: &Workflow, issues: &mut Vec<Issue>) {
    let l = &wf.limits;
    for (name, value) in [
        ("agent_starts", l.agent_starts),
        ("minutes", l.minutes),
        ("parallel", l.parallel),
    ] {
        if value == 0 {
            issues.push(error(None, format!("limits.{name} must be at least 1")));
        }
    }
    for (id, step) in &wf.steps {
        let timeout = match step {
            Step::Agent { timeout_secs, .. }
            | Step::Command { timeout_secs, .. }
            | Step::Check { timeout_secs, .. } => *timeout_secs,
            Step::Approval { .. } => None,
        };
        if timeout == Some(0) {
            issues.push(error(Some(id), "timeout_secs must be at least 1".into()));
        }
    }
}

fn check_steps(wf: &Workflow, issues: &mut Vec<Issue>) {
    for (id, step) in &wf.steps {
        match step {
            Step::Agent { role, .. } => check_role(wf, id, role, issues),
            Step::Command { .. } | Step::Approval { .. } => {}
            Step::Check {
                role,
                prompt,
                run,
                repeat,
                ..
            } => {
                match (role, run) {
                    (Some(_), Some(_)) => issues.push(error(
                        Some(id),
                        "check has both role and run; use exactly one".into(),
                    )),
                    (None, None) => issues.push(error(
                        Some(id),
                        "check needs either a role with a prompt, or a run".into(),
                    )),
                    (Some(role), None) => {
                        check_role(wf, id, role, issues);
                        if prompt.is_none() {
                            issues.push(error(Some(id), "check with a role needs a prompt".into()));
                        }
                    }
                    (None, Some(_)) => {
                        if prompt.is_some() {
                            issues.push(error(
                                Some(id),
                                "check with a run cannot have a prompt".into(),
                            ));
                        }
                    }
                }
                if let Some(rep) = repeat {
                    if !(2..=10).contains(&rep.max_attempts) {
                        issues.push(error(
                            Some(id),
                            format!("repeat.max_attempts {} must be 2-10", rep.max_attempts),
                        ));
                    }
                    if !wf.steps.contains_key(&rep.from) {
                        issues.push(error(
                            Some(id),
                            format!("repeat.from names unknown step `{}`", rep.from),
                        ));
                    }
                }
            }
        }
    }
}

/// A blank prompt, command or message is a warning, so existing files still run.
fn check_empty_text(wf: &Workflow, issues: &mut Vec<Issue>) {
    for (id, step) in &wf.steps {
        let (field, text) = match step {
            Step::Agent { prompt, .. } => ("prompt", Some(prompt)),
            Step::Command { run, .. } => ("run", Some(run)),
            Step::Approval { message } => ("message", Some(message)),
            Step::Check { prompt, run, .. } => match run {
                Some(run) => ("run", Some(run)),
                None => ("prompt", prompt.as_ref()),
            },
        };
        if text.is_some_and(|text| text.trim().is_empty()) {
            issues.push(Issue {
                step: Some(id.clone()),
                severity: Severity::Warning,
                message: format!("{field} is empty"),
            });
        }
    }
}

fn check_role(wf: &Workflow, step: &str, role: &str, issues: &mut Vec<Issue>) {
    if !wf.roles.contains_key(role) {
        issues.push(error(Some(step), format!("unknown role `{role}`")));
    }
}

fn check_links(wf: &Workflow, issues: &mut Vec<Issue>) {
    let mut seen = BTreeSet::new();
    for link in &wf.links {
        let source = wf.steps.get(&link.from);
        // An issue names a step that exists: the source, else the target.
        let shown = [link.from.as_str(), link.to.as_str()]
            .into_iter()
            .find(|id| wf.steps.contains_key(*id));
        match source {
            None => issues.push(error(
                shown,
                format!("link from unknown step `{}` to `{}`", link.from, link.to),
            )),
            Some(step) if !step.exits().contains(&link.on) => issues.push(error(
                Some(&link.from),
                format!(
                    "{} step `{}` has no exit `{}`",
                    step.kind(),
                    link.from,
                    link.on.as_str()
                ),
            )),
            Some(_) => {}
        }
        if !wf.steps.contains_key(&link.to) {
            issues.push(error(shown, format!("link to unknown step `{}`", link.to)));
        }
        if !seen.insert((&link.from, link.on, &link.to)) {
            issues.push(error(
                shown,
                format!("duplicate link on `{}` to `{}`", link.on.as_str(), link.to),
            ));
        }
    }
}

/// The text of a step that may contain templates.
fn templated_text(step: &Step) -> Option<&str> {
    match step {
        Step::Agent { prompt, .. } => Some(prompt),
        Step::Command { .. } => None,
        Step::Check { prompt, .. } => prompt.as_deref(),
        Step::Approval { message } => Some(message),
    }
}

/// Placeholders must be known and name things that exist; `run` has none.
fn check_templates(wf: &Workflow, issues: &mut Vec<Issue>) {
    for (id, step) in &wf.steps {
        let run = match step {
            Step::Command { run, .. } => Some(run),
            Step::Check { run, .. } => run.as_ref(),
            Step::Agent { .. } | Step::Approval { .. } => None,
        };
        if run.is_some_and(|run| run.contains("{{")) {
            // Text inserted into a shell command could inject commands.
            issues.push(error(
                Some(id),
                "templates (`{{`) are not allowed in run".into(),
            ));
        }
        for found in templated_text(step).into_iter().flat_map(scan) {
            let message = match found {
                Err(e) => e.to_string(),
                Ok(Reference::Input(name)) if !wf.inputs.contains_key(&name) => {
                    format!("template reads unknown input `{name}`")
                }
                Ok(Reference::StepOutput(name)) if !wf.steps.contains_key(&name) => {
                    format!("template reads unknown step `{name}`")
                }
                Ok(Reference::Input(_) | Reference::StepOutput(_)) => continue,
            };
            issues.push(error(Some(id), message));
        }
    }
}

/// A template may read a step on a path leading to it, or a check whose loop
/// repeats it.
fn check_template_order(wf: &Workflow, issues: &mut Vec<Issue>) {
    for (id, step) in &wf.steps {
        let before = wf.reach(id, true);
        for found in templated_text(step).into_iter().flat_map(scan) {
            // Bad placeholders and unknown steps are already reported.
            if let Ok(Reference::StepOutput(read)) = found
                && wf.steps.contains_key(&read)
                && !before.contains(read.as_str())
                && !wf.loop_body(&read).contains(id.as_str())
            {
                issues.push(error(
                    Some(id),
                    format!(
                        "template reads step `{read}`, which neither comes before this step nor repeats it"
                    ),
                ));
            }
        }
    }
}

/// Steps on or between cycles (sorted by id), or `None` when the links are acyclic.
///
/// Repeatedly strips steps with no remaining incoming or no remaining
/// outgoing edge; whatever survives lies on, or between, cycles.
fn find_cycle(wf: &Workflow) -> Option<Vec<String>> {
    let mut edges: BTreeSet<(&str, &str)> = wf.edges().collect();
    let mut nodes: BTreeSet<&str> = edges.iter().flat_map(|(a, b)| [*a, *b]).collect();
    loop {
        let removable: Vec<&str> = nodes
            .iter()
            .copied()
            .filter(|n| {
                !edges.iter().any(|(_, to)| to == n) || !edges.iter().any(|(from, _)| from == n)
            })
            .collect();
        if removable.is_empty() {
            break;
        }
        for n in removable {
            nodes.remove(n);
            edges.retain(|(a, b)| *a != n && *b != n);
        }
    }
    (!nodes.is_empty()).then(|| nodes.into_iter().map(str::to_owned).collect())
}

fn check_loops(wf: &Workflow, issues: &mut Vec<Issue>) {
    let mut bodies: BTreeMap<&str, BTreeSet<&str>> = BTreeMap::new();
    for (id, step) in &wf.steps {
        let Step::Check {
            repeat: Some(rep), ..
        } = step
        else {
            continue;
        };
        if !wf.steps.contains_key(&rep.from) {
            continue; // already reported
        }
        if rep.from == *id || !wf.reach(&rep.from, false).contains(id.as_str()) {
            issues.push(error(
                Some(id),
                format!(
                    "repeat.from `{}` must come before this check (a path of links must lead from it)",
                    rep.from
                ),
            ));
            continue;
        }
        bodies.insert(id, wf.loop_body(id));
    }
    for (check, body) in &bodies {
        for link in &wf.links {
            if link.from != *check
                && body.contains(link.from.as_str())
                && wf.steps.contains_key(&link.to)
                && !body.contains(link.to.as_str())
            {
                issues.push(error(
                    Some(&link.from),
                    format!(
                        "link to `{}` leaves the loop of check `{check}`; only the check may",
                        link.to
                    ),
                ));
            }
        }
    }
    let ids: Vec<&&str> = bodies.keys().collect();
    for (i, a) in ids.iter().enumerate() {
        for b in &ids[i + 1..] {
            let (ba, bb) = (&bodies[**a], &bodies[**b]);
            if ba.intersection(bb).next().is_some() && !ba.is_subset(bb) && !bb.is_subset(ba) {
                issues.push(error(
                    Some(a),
                    format!(
                        "loops of checks `{a}` and `{b}` overlap without one containing the other"
                    ),
                ));
            }
        }
    }
}

fn check_parallel_writers(wf: &Workflow, issues: &mut Vec<Issue>) {
    let writers: Vec<&str> = wf
        .steps
        .iter()
        .filter(|(_, s)| matches!(s, Step::Agent { .. } | Step::Command { .. }))
        .map(|(id, _)| id.as_str())
        .collect();
    for (i, a) in writers.iter().enumerate() {
        let after_a = wf.reach(a, false);
        for b in &writers[i + 1..] {
            if !after_a.contains(b) && !wf.reach(b, false).contains(a) {
                issues.push(Issue {
                    step: Some((*a).to_owned()),
                    severity: Severity::Warning,
                    message: format!(
                        "steps `{a}` and `{b}` can run in parallel and may both change files"
                    ),
                });
            }
        }
    }
}

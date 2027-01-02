//! Validation of a parsed [`Workflow`]: its structure and its templates.
//!
//! [`validate`] reports every fault it finds, each tied to the step it
//! concerns.

use std::collections::{BTreeMap, BTreeSet};

use crate::condition::{With, is_rounded};
use crate::form::{Field, FieldType, MAX_FIELDS, MAX_OPTIONS};
use crate::model::{Exit, MAX_VERSION, ParseError, Step, Workflow, is_valid_id, needed_version};
use crate::template::{Reference, TemplateError, references, scan};

/// Most items that `max_items` of a For each step allows.
pub const MOST_ITEMS: u32 = 500;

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
    let needed = needed_version(workflow);
    if !(1..=MAX_VERSION).contains(&workflow.version) {
        let unsupported = ParseError::UnsupportedVersion(workflow.version);
        issues.push(error(None, unsupported.to_string()));
    } else if workflow.version < needed {
        let what = match needed {
            5 => "an ask step",
            4 => "a condition step",
            3 => "a desktop step",
            _ => "a foreach step or limits.cost_usd",
        };
        let message = format!("{what} needs a newer file format: set \"version\" to {needed}");
        issues.push(error(None, message));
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
    if l.cost_usd
        .is_some_and(|cost| !cost.is_finite() || cost <= 0.0)
    {
        issues.push(error(None, "limits.cost_usd must be more than 0".into()));
    }
    for (id, step) in &wf.steps {
        let timeout = match step {
            Step::Agent { timeout_secs, .. }
            | Step::Command { timeout_secs, .. }
            | Step::Check { timeout_secs, .. }
            | Step::Foreach { timeout_secs, .. }
            | Step::Team { timeout_secs, .. } => *timeout_secs,
            Step::Desktop { timeout_secs, .. } => Some(*timeout_secs),
            Step::Condition { .. } | Step::Ask { .. } | Step::Approval { .. } => None,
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
            Step::Team {
                blueprint, context, ..
            } => {
                if !is_blueprint_name(blueprint) {
                    issues.push(error(
                        Some(id),
                        "blueprint must be the name of a team blueprint, without a path".into(),
                    ));
                }
                if context.trim().is_empty() {
                    issues.push(error(Some(id), "context is empty".into()));
                }
            }
            Step::Desktop { goal, app, .. } => {
                for (field, text) in [("goal", goal), ("app", app)] {
                    if text.trim().is_empty() {
                        issues.push(error(Some(id), format!("{field} is empty")));
                    }
                }
                if app.contains("{{") {
                    let message = "templates (`{{`) are not allowed in app";
                    issues.push(error(Some(id), message.into()));
                }
            }
            Step::Condition { .. } => check_condition(wf, id, step, issues),
            Step::Ask { fields, .. } => check_form(id, fields, issues),
            Step::Check {
                role,
                prompt,
                run,
                repeat,
                ..
            } => {
                check_worker(wf, id, step.kind(), [role, prompt, run], issues);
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
            Step::Foreach {
                items,
                max_items,
                parallel,
                role,
                prompt,
                run,
                ..
            } => {
                if one_reference(items).is_none() {
                    issues.push(error(
                        Some(id),
                        "items must be one placeholder: `{{inputs.<name>}}` or `{{steps.<id>.output}}`"
                            .into(),
                    ));
                }
                if !(1..=MOST_ITEMS).contains(max_items) {
                    issues.push(error(Some(id), format!("max_items must be 1-{MOST_ITEMS}")));
                }
                if *parallel == Some(0) {
                    issues.push(error(Some(id), "parallel must be at least 1".into()));
                }
                check_worker(wf, id, step.kind(), [role, prompt, run], issues);
            }
        }
    }
}

/// A condition must have something to compare, and a `with` that fits how.
fn check_condition(wf: &Workflow, id: &str, step: &Step, issues: &mut Vec<Issue>) {
    let Step::Condition {
        value,
        field,
        compare,
        with,
    } = step
    else {
        return;
    };
    let mut report = |message: String| issues.push(error(Some(id), message));
    if one_reference(value).is_none() {
        report(
            "value must be one placeholder: `{{inputs.<name>}}` or `{{steps.<id>.output}}`".into(),
        );
    }
    // A form that is still to be found is reported with the placeholders.
    if let (Some(Reference::StepOutput(read)), Some(field)) = (one_reference(value), field)
        && let Some(Step::Ask { fields, .. }) = wf.steps.get(&read)
        && !fields.iter().any(|it| it.name == *field)
    {
        report(no_field(&read, field));
    }
    let has_gap = |field: &String| field.split('.').any(|name| name.trim().is_empty());
    if field.as_ref().is_some_and(has_gap) {
        report("field must be names separated by `.`".into());
    }
    let words = compare.words();
    match with {
        With::Text(_) if compare.needs_number() => {
            report(format!("`{words}` needs a number in with, without quotes"));
        }
        With::Text(text) if text.contains("{{") => {
            report("templates (`{{`) are not allowed in with".into());
        }
        With::Text(text) if compare.needs_text() && text.trim().is_empty() => {
            report(format!("`{words}` needs a text that is not empty in with"));
        }
        With::Number(_) if compare.needs_text() => {
            report(format!("`{words}` needs a text that is not empty in with"));
        }
        With::Number(number) if is_rounded(number) => {
            report(format!("with {number} is too large to compare exactly"));
        }
        With::Text(_) | With::Number(_) => {}
    }
}

/// The error for a field that the form of `step` does not have.
fn no_field(step: &str, field: &str) -> String {
    format!("step `{step}` has no field `{field}`")
}

/// A form must have fields that a person can fill in and later steps can name.
fn check_form(id: &str, fields: &[Field], issues: &mut Vec<Issue>) {
    let mut report = |message: String| issues.push(error(Some(id), message));
    if !(1..=MAX_FIELDS).contains(&fields.len()) {
        report(format!("the form needs 1 to {MAX_FIELDS} fields"));
    }
    for name in repeated(fields.iter().map(|field| field.name.as_str())) {
        report(format!("field name `{name}` is used more than once"));
    }
    for field in fields {
        let name = &field.name;
        if !is_valid_id(name) {
            report(format!(
                "field name `{name}` must be lowercase letters, digits, - or _"
            ));
        }
        if field.has_placeholder() {
            report("templates (`{{`) are not allowed in the fields of a form".into());
        }
        let is_choice = field.kind == FieldType::Choice;
        if is_choice && !(2..=MAX_OPTIONS).contains(&field.options.len()) {
            report(format!("field `{name}` needs 2 to {MAX_OPTIONS} options"));
        }
        if !is_choice && !field.options.is_empty() {
            report(format!(
                "field `{name}` has options, but only a choice has options"
            ));
        }
        if field.options.iter().any(|option| option.trim().is_empty()) {
            report(format!("field `{name}` has an empty option"));
        }
        for option in repeated(field.options.iter().map(String::as_str)) {
            report(format!(
                "field `{name}` has the option `{option}` more than once"
            ));
        }
        if field.default.as_ref().is_some_and(|it| !field.accepts(it)) {
            report(format!(
                "the default of field `{name}` is not an answer that it accepts"
            ));
        }
        if field.required && field.kind == FieldType::YesNo {
            report(format!(
                "field `{name}` always has an answer and cannot be required"
            ));
        }
    }
}

/// The texts that `texts` holds more than once, each of them once.
fn repeated<'a>(texts: impl Iterator<Item = &'a str>) -> BTreeSet<&'a str> {
    let mut seen = BTreeSet::new();
    texts.filter(|text| !seen.insert(*text)).collect()
}

/// Whether `name` can only be a folder directly inside a folder of blueprints.
fn is_blueprint_name(name: &str) -> bool {
    !name.trim().is_empty()
        && !name.starts_with('.')
        && !name.contains(|c: char| c.is_control() || "/\\:{}".contains(c))
}

/// A check or a For each step has either a role with a prompt, or a run.
fn check_worker(
    wf: &Workflow,
    id: &str,
    kind: &str,
    [role, prompt, run]: [&Option<String>; 3],
    issues: &mut Vec<Issue>,
) {
    let message = match (role, run) {
        (Some(_), Some(_)) => "has both role and run; use exactly one",
        (None, None) => "needs either a role with a prompt, or a run",
        (Some(role), None) => {
            check_role(wf, id, role, issues);
            if prompt.is_some() {
                return;
            }
            "with a role needs a prompt"
        }
        (None, Some(_)) if prompt.is_some() => "with a run cannot have a prompt",
        (None, Some(_)) => return,
    };
    issues.push(error(Some(id), format!("{kind} {message}")));
}

/// The one placeholder that `text` consists of, or `None` for any other text. One
/// answer does not count: a condition reads it from the output by its `field`.
fn one_reference(text: &str) -> Option<Reference> {
    let is_alone = text.starts_with("{{") && text.find("}}") == text.len().checked_sub(2);
    let mut found = references(text).ok()?;
    match found.pop()? {
        Reference::Item | Reference::Answer { .. } => None,
        reference => is_alone.then_some(reference),
    }
}

/// A blank prompt, command or message is a warning, so existing files still run.
fn check_empty_text(wf: &Workflow, issues: &mut Vec<Issue>) {
    for (id, step) in &wf.steps {
        let (field, text) = match step {
            Step::Agent { prompt, .. } => ("prompt", Some(prompt)),
            Step::Command { run, .. } => ("run", Some(run)),
            Step::Ask { message, .. } | Step::Approval { message } => ("message", Some(message)),
            // An error, see `check_steps`.
            Step::Team { .. } | Step::Desktop { .. } | Step::Condition { .. } => continue,
            Step::Check { prompt, run, .. } | Step::Foreach { prompt, run, .. } => match run {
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

/// The good and bad placeholders of a step. `items` or `value` that is not one
/// placeholder is reported by [`check_steps`] and gives none here.
fn placeholders(step: &Step) -> impl Iterator<Item = Result<Reference, TemplateError>> {
    let (text, alone) = match step {
        Step::Agent { prompt, .. } => (Some(prompt.as_str()), None),
        Step::Command { .. } => (None, None),
        Step::Check { prompt, .. } => (prompt.as_deref(), None),
        Step::Foreach { prompt, items, .. } => (prompt.as_deref(), one_reference(items)),
        Step::Team { context, .. } => (Some(context.as_str()), None),
        Step::Desktop { goal, .. } => (Some(goal.as_str()), None),
        Step::Condition { value, .. } => (None, one_reference(value)),
        Step::Ask { message, .. } | Step::Approval { message } => (Some(message.as_str()), None),
    };
    let alone = alone.into_iter().map(Ok);
    alone.chain(text.into_iter().flat_map(scan))
}

/// Placeholders must be known and name things that exist; `run` has none.
fn check_templates(wf: &Workflow, issues: &mut Vec<Issue>) {
    for (id, step) in &wf.steps {
        let run = match step {
            Step::Command { run, .. } => Some(run),
            Step::Check { run, .. } | Step::Foreach { run, .. } => run.as_ref(),
            Step::Agent { .. }
            | Step::Team { .. }
            | Step::Desktop { .. }
            | Step::Condition { .. }
            | Step::Ask { .. }
            | Step::Approval { .. } => None,
        };
        if run.is_some_and(|run| run.contains("{{")) {
            // Text inserted into a shell command could inject commands.
            issues.push(error(
                Some(id),
                "templates (`{{`) are not allowed in run".into(),
            ));
        }
        for found in placeholders(step) {
            let message = match found {
                Err(e) => e.to_string(),
                Ok(Reference::Input(name)) if !wf.inputs.contains_key(&name) => {
                    format!("template reads unknown input `{name}`")
                }
                Ok(Reference::StepOutput(name)) if !wf.steps.contains_key(&name) => {
                    format!("template reads unknown step `{name}`")
                }
                Ok(Reference::Answer { step, field }) => match wf.steps.get(&step) {
                    None => format!("template reads unknown step `{step}`"),
                    Some(Step::Ask { fields, .. }) => {
                        if fields.iter().any(|it| it.name == field) {
                            continue;
                        }
                        no_field(&step, &field)
                    }
                    Some(_) => format!("step `{step}` does not ask for answers"),
                },
                Ok(Reference::Item) if !matches!(step, Step::Foreach { .. }) => {
                    "`{{item}}` is only for the prompt of a foreach step".to_string()
                }
                Ok(Reference::Input(_) | Reference::StepOutput(_) | Reference::Item) => continue,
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
        for found in placeholders(step) {
            // Bad placeholders and unknown steps are already reported.
            if let Ok(Reference::StepOutput(read) | Reference::Answer { step: read, .. }) = found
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
    for (id, step) in &wf.steps {
        if let Step::Foreach { parallel, .. } = step
            && parallel.is_some_and(|parallel| parallel > 1)
        {
            issues.push(Issue {
                step: Some(id.clone()),
                severity: Severity::Warning,
                message: format!("items of `{id}` can run in parallel and may both change files"),
            });
        }
    }
    let writers: Vec<&str> = wf
        .steps
        .iter()
        .filter(|(_, s)| {
            matches!(
                s,
                Step::Agent { .. }
                    | Step::Command { .. }
                    | Step::Foreach { .. }
                    | Step::Team { .. }
            )
        })
        .map(|(id, _)| id.as_str())
        .collect();
    for (i, a) in writers.iter().enumerate() {
        let after_a = wf.reach(a, false);
        for b in &writers[i + 1..] {
            if !after_a.contains(b) && !wf.reach(b, false).contains(a) && !is_either_or(wf, a, b) {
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

/// Whether a run starts only one of `a` and `b`, because they are behind different
/// answers of one condition.
///
/// A condition that a loop decides again does not count: a step behind its first
/// answer can still be at work when the second one comes.
fn is_either_or(wf: &Workflow, a: &str, b: &str) -> bool {
    wf.steps
        .iter()
        .filter(|(_, step)| matches!(step, Step::Condition { .. }))
        .filter(|(c, _)| {
            !wf.steps
                .keys()
                .any(|k| wf.loop_body(k).contains(c.as_str()))
        })
        .any(|(c, _)| {
            [Exit::Yes, Exit::No, Exit::Uncertain].iter().all(|exit| {
                let started = started(wf, c, *exit);
                !(started.contains(a) && started.contains(b))
            })
        })
}

/// The steps that a run can start when the condition `c` ends with `exit`.
fn started<'a>(wf: &'a Workflow, c: &str, exit: Exit) -> BTreeSet<&'a str> {
    let first = |id: &&str| !wf.links.iter().any(|link| link.to == **id);
    let mut stack: Vec<&str> = wf.steps.keys().map(String::as_str).filter(first).collect();
    let mut seen: BTreeSet<&str> = stack.iter().copied().collect();
    while let Some(step) = stack.pop() {
        for link in wf.links.iter().filter(|link| link.from == step) {
            if (link.from != c || link.on == exit) && seen.insert(&link.to) {
                stack.push(&link.to);
            }
        }
    }
    seen
}

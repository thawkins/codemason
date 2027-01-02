//! Workflows and runs as markdown, for the app and the command line.
//!
//! Text from workflow files, step outputs and model replies is untrusted. It
//! only ever appears in a code span ([`code`]) or an indented code block
//! ([`block`]), which nothing inside it can end, and its control characters
//! are shown instead of obeyed. An indented block is part of the list before
//! it, so a block always follows a paragraph.
//!
//! The commands to type differ between frontends (`/workflow` and
//! `cdmn workflow`), so functions that name one take it as `prefix`.
//!
//! Dependencies: `codemason-workflow` (format), [`super::service`] (reports).

use std::fmt::Write as _;

use codemason_storage::{
    TreeCost, WorkflowPartRow, WorkflowPartStatus, WorkflowStepRow, WorkflowStepStatus,
};
use codemason_types::sanitize_terminal::sanitize_terminal;
use codemason_types::strutil::{format_duration_compact, short_prefix, truncate_chars};
use codemason_workflow::items::item_text;
use codemason_workflow::{
    Field, Issue, Role, Severity, Step, Workflow, asked_for, condition_words, is_invisible,
};

use super::discovery::{LoadedWorkflow, Scope, WorkflowError, WorkflowInfo};
use super::runner::now_ms;
use super::service::{DisplayStatus, RunReport, form_of};
use super::team_step::TeamPart;
use crate::pr_review::compose::code_span;

/// Most characters of a description or reason shown on a line.
const MAX_LINE_CHARS: usize = 300;

/// Most items of one step listed in a status. A list can have hundreds.
const MAX_ITEM_LINES: usize = 20;

/// `text` with the characters written out that could control a terminal, reorder
/// text or be drawn as nothing. They are not dropped: a person who reads a
/// command before it runs must see everything that is in it. The joiners inside
/// an emoji are written out too.
///
/// The result is plain text, not Markdown. It keeps its line breaks, but the
/// `\r` of a `\r\n` is written out.
///
/// # Arguments
///
/// * `text` - untrusted text from a workflow file.
#[must_use]
pub fn visible(text: &str) -> String {
    let mut out = String::with_capacity(text.len());
    let mut buffer = [0; 4];
    for c in text.chars() {
        if is_invisible(c) || sanitize_terminal(c.encode_utf8(&mut buffer)).is_empty() {
            out.extend(c.escape_unicode());
        } else {
            out.push(c);
        }
    }
    out
}

/// [`visible`] on one line: a line break in untrusted text could pass for the start of a
/// line of the app.
#[must_use]
pub fn visible_line(text: &str) -> String {
    visible(text)
        .replace('\n', "\\u{a}")
        .replace('\t', "\\u{9}")
}

/// Untrusted `text` as a code span on one line, cut to a readable length.
#[must_use]
pub fn code(text: &str) -> String {
    let words: Vec<&str> = text.split_whitespace().collect();
    if words.is_empty() {
        return "(empty)".to_string();
    }
    code_span(&truncate_chars(&visible(&words.join(" ")), MAX_LINE_CHARS))
}

/// Untrusted `text` as a code block with all its lines. It must follow a
/// paragraph, not a list.
#[must_use]
pub fn block(text: &str) -> String {
    let text = visible(&text.replace("\r\n", "\n"));
    let text = text.trim_matches('\n');
    if text.trim().is_empty() {
        return "    (empty)\n".to_string();
    }
    text.split('\n').fold(String::new(), |mut out, line| {
        out.push_str("    ");
        out.push_str(line);
        out.push('\n');
        out
    })
}

/// The start of a run's id, which commands accept.
#[must_use]
pub fn short_run_id(id: &str) -> String {
    short_prefix(id, 8)
}

/// The workflows found, and the files that cannot be read.
///
/// # Arguments
///
/// * `unreadable` - one line for each such file.
/// * `prefix` - the command to type, such as `/workflow`.
#[must_use]
pub fn list(workflows: &[WorkflowInfo], unreadable: &[String], prefix: &str) -> String {
    let mut out = String::new();
    if workflows.is_empty() {
        out.push_str(
            "No workflows found. Save one as `.codemason/workflows/<name>.json` in the project.\n",
        );
    } else {
        out.push_str("Workflows:\n\n");
        for info in workflows {
            let scope = match info.scope {
                Scope::Project => "project",
                Scope::User => "user",
            };
            let _ = write!(out, "- {} ({scope})", code(&info.name));
            if !info.description.trim().is_empty() {
                let _ = write!(out, ": {}", code(&info.description));
            }
            out.push('\n');
        }
        let _ = writeln!(
            out,
            "\nStart one with `{prefix} run <name> [key=value ...]`."
        );
    }
    if !unreadable.is_empty() {
        out.push_str("\nThese files cannot be read:\n\n");
        out.push_str(&block(&unreadable.join("\n")));
    }
    out
}

/// One workflow: its inputs, limits and steps.
#[must_use]
pub fn show(loaded: &LoadedWorkflow) -> String {
    let workflow = &loaded.workflow;
    let mut out = format!("## {}\n\n", code(&workflow.name));
    if !workflow.description.trim().is_empty() {
        let _ = writeln!(out, "{}\n", code(&workflow.description));
    }
    if !workflow.inputs.is_empty() {
        out.push_str("Inputs:\n\n");
        for (name, input) in &workflow.inputs {
            let rule = match (&input.default, input.required) {
                (_, true) => "required".to_string(),
                (Some(default), false) => format!("default {}", code(default)),
                (None, false) => "optional".to_string(),
            };
            let _ = writeln!(out, "- {}: {rule}", code(name));
        }
        out.push('\n');
    }
    let limits = &workflow.limits;
    let _ = writeln!(
        out,
        "Limits: {} agent starts, {} minutes, {} steps at once.\n",
        limits.agent_starts, limits.minutes, limits.parallel
    );
    out.push_str(&cost_limit(workflow, &[]));
    out.push_str(&steps(workflow));
    out.push_str(&warnings(loaded));
    out
}

/// [`steps`], and for each Team step its blueprint: where it was found, its
/// teammates and the tools that it calls. A person starting a workflow agrees to
/// these; the blueprint is what runs.
#[must_use]
pub fn steps_of(loaded: &LoadedWorkflow) -> String {
    let mut out = steps(&loaded.workflow);
    for id in loaded.workflow.step_order() {
        let Some(Step::Team { blueprint, .. }) = loaded.workflow.steps.get(id) else {
            continue;
        };
        let Some(found) = loaded.blueprints.get(blueprint) else {
            let _ = writeln!(out, "Blueprint {} is not loaded.\n", code(blueprint));
            continue;
        };
        let _ = writeln!(
            out,
            "Blueprint {}, found in {}:\n",
            code(blueprint),
            code(&found.found_in)
        );
        for mate in found.teammates() {
            let _ = writeln!(
                out,
                "- teammate {}, agent {}",
                code(&mate.name),
                code(&mate.agent)
            );
        }
        let tools: Vec<String> = found.other_tools().iter().map(|tool| code(tool)).collect();
        if !tools.is_empty() {
            let _ = writeln!(
                out,
                "\nIt also calls {}: without an allow rule for that call the step fails.",
                tools.join(", ")
            );
        }
        out.push('\n');
    }
    out
}

/// Every step in order with the agent, the command or the question it has.
/// A person starting the workflow agrees to these.
#[must_use]
pub fn steps(workflow: &Workflow) -> String {
    let mut out = String::new();
    for id in workflow.step_order() {
        let Some(step) = workflow.steps.get(id) else {
            continue;
        };
        let agent = |name: &str| match workflow.roles.get(name) {
            Some(Role { agent, model }) => {
                let model = model.as_deref().map(|m| format!(" on {}", code(m)));
                format!("agent {}{}", code(agent), model.unwrap_or_default())
            }
            None => format!("unknown role {}", code(name)),
        };
        let (what, text) = match step {
            Step::Agent { role, .. } => (agent(role), None),
            Step::Command { run, .. } => ("command".to_string(), Some(run)),
            Step::Check {
                role, run, repeat, ..
            } => {
                let by = match (run, role) {
                    (Some(_), _) => "command".to_string(),
                    (None, Some(role)) => agent(role),
                    (None, None) => "nothing to run".to_string(),
                };
                let again = repeat.as_ref().map(|repeat| {
                    format!(
                        ", repeats from {} up to {} attempts",
                        code(&repeat.from),
                        repeat.max_attempts
                    )
                });
                let what = format!("check by {by}{}", again.unwrap_or_default());
                (what, run.as_ref())
            }
            Step::Foreach {
                items,
                max_items,
                parallel,
                role,
                run,
                ..
            } => {
                let by = match (run, role) {
                    (Some(_), _) => "command".to_string(),
                    (None, Some(role)) => agent(role),
                    (None, None) => "nothing to run".to_string(),
                };
                let what = format!(
                    "for each item of {}: {by}, up to {max_items} times, {} at once",
                    code(items),
                    parallel.unwrap_or(1)
                );
                (what, run.as_ref())
            }
            Step::Team {
                blueprint, model, ..
            } => {
                let model = model.as_deref().map(|m| format!(" on {}", code(m)));
                let what = format!(
                    "team of blueprint {}{}",
                    code(blueprint),
                    model.unwrap_or_default()
                );
                (what, None)
            }
            Step::Desktop { goal, app, .. } => {
                let what = format!(
                    "acts in the shared window {}, asking you before each action, until",
                    code(app)
                );
                (what, Some(goal))
            }
            Step::Condition {
                value,
                field,
                compare,
                with,
            } => {
                let words = condition_words(value, field.as_deref(), *compare, with);
                (format!("goes on by whether {}", code(&words)), None)
            }
            Step::Ask { message, fields } => {
                let what = format!("asks you for {}", code(&asked_for(fields)));
                (what, Some(message))
            }
            Step::Approval { message } => ("asks you to approve".to_string(), Some(message)),
        };
        let end = if text.is_some() { ":" } else { "" };
        let _ = writeln!(out, "Step {}, {what}{end}\n", code(id));
        if let Some(text) = text {
            let _ = writeln!(out, "{}", block(text));
        }
    }
    out
}

/// What the cost limit of a workflow does and does not cover, or nothing when it
/// has none.
///
/// # Arguments
///
/// * `unpriced` - the models it uses that have no known price.
#[must_use]
pub fn cost_limit(workflow: &Workflow, unpriced: &[String]) -> String {
    let Some(limit) = workflow.limits.cost_usd else {
        return String::new();
    };
    let mut out = format!(
        "Cost limit: {}. The cost of an agent is known only after a turn, so a run can end \
         above it.\n",
        dollars(limit)
    );
    if !unpriced.is_empty() {
        let names: Vec<String> = unpriced.iter().map(|model| code(model)).collect();
        let _ = writeln!(
            out,
            "It does not cover models with no known price: {}.",
            names.join(", ")
        );
    }
    out.push('\n');
    out
}

/// What something has cost, as plain text. It says so when the sum is too low.
#[must_use]
pub fn cost_text(cost: &TreeCost) -> String {
    if cost.unpriced.is_empty() {
        return dollars(cost.usd);
    }
    let models: Vec<String> = cost.unpriced.iter().map(|model| visible(model)).collect();
    format!(
        "at least ${:.2}; no price for {}",
        cost.usd,
        models.join(", ")
    )
}

/// An amount with cents; what is less than one cent is not called nothing.
fn dollars(usd: f64) -> String {
    if usd > 0.0 && usd < 0.01 {
        "less than $0.01".to_string()
    } else {
        format!("${usd:.2}")
    }
}

/// The warnings of a workflow that can run, or nothing.
#[must_use]
pub fn warnings(loaded: &LoadedWorkflow) -> String {
    if loaded.warnings.is_empty() {
        return String::new();
    }
    format!("Warnings:\n\n{}\n", issues(&loaded.warnings))
}

/// Validation errors and warnings, one per line.
#[must_use]
pub fn issues(issues: &[Issue]) -> String {
    let lines: Vec<String> = issues
        .iter()
        .map(|issue| {
            let severity = match issue.severity {
                Severity::Error => "error",
                Severity::Warning => "warning",
            };
            let step = issue.step.as_ref().map(|step| format!("step {step}: "));
            let line = format!("{severity}: {}{}", step.unwrap_or_default(), issue.message);
            line.split_whitespace().collect::<Vec<_>>().join(" ")
        })
        .collect();
    block(&lines.join("\n"))
}

/// Why a request failed.
#[must_use]
pub fn error(error: &WorkflowError) -> String {
    match error {
        WorkflowError::Invalid(found) => {
            format!("The workflow has errors:\n\n{}", issues(found))
        }
        WorkflowError::Internal(cause) => {
            format!("Something went wrong:\n\n{}", block(&format!("{cause:#}")))
        }
        WorkflowError::NotFound(_)
        | WorkflowError::InvalidName(_)
        | WorkflowError::Io { .. }
        | WorkflowError::Parse { .. }
        | WorkflowError::Input(_)
        | WorkflowError::UnknownRun(_)
        | WorkflowError::AmbiguousRun(_)
        | WorkflowError::Refused(_) => {
            format!("This cannot be done:\n\n{}", block(&error.to_string()))
        }
    }
}

/// An approval that waits for a person, with the commands that answer it.
///
/// # Arguments
///
/// * `run_id` - the whole id of the run.
/// * `message` - the text of the approval, with its templates filled in.
/// * `prefix` - the command to type, such as `/workflow`.
#[must_use]
pub fn approval(workflow: &str, run_id: &str, step: &str, message: &str, prefix: &str) -> String {
    let run = short_run_id(run_id);
    format!(
        "Workflow {} (run `{run}`) waits for your decision on {}:\n\n{}\n\
         Approve with `{prefix} approve {run} {step} [note]`, or reject with \
         `{prefix} reject {run} {step} [note]`.\n",
        code(workflow),
        code(step),
        block(message)
    )
}

/// A form that waits for a person, with the commands that answer and decline it.
///
/// # Arguments
///
/// * `fields` - what it asks for.
/// * The others are as in [`approval`].
#[must_use]
pub fn form(
    workflow: &str,
    run_id: &str,
    step: &str,
    message: &str,
    fields: &[Field],
    prefix: &str,
) -> String {
    let run = short_run_id(run_id);
    let mut out = format!(
        "Workflow {} (run `{run}`) waits for your answers in {}:\n\n{}\nIt asks for:\n\n",
        code(workflow),
        code(step),
        block(message)
    );
    for field in fields {
        let needed = if field.required { " (required)" } else { "" };
        let label = code(field.shown_label());
        let _ = writeln!(out, "- {}: {label}{needed}", code(&field.name));
    }
    let _ = writeln!(
        out,
        "\nAnswer with `{prefix} answer {run} {step}`, or decline with \
         `{prefix} decline {run} {step}`."
    );
    out
}

/// The runs of `reports`, one per line.
///
/// # Arguments
///
/// * `prefix` - the command to type, such as `/workflow`.
#[must_use]
pub fn runs(reports: &[RunReport], prefix: &str) -> String {
    if reports.is_empty() {
        return "No workflow has been started yet.\n".to_string();
    }
    let mut out = String::from("Runs, newest first:\n\n");
    for report in reports {
        let _ = write!(
            out,
            "- `{}` {}: {}, started {}",
            short_run_id(&report.run.id),
            code(&report.run.name),
            report.status.as_str(),
            time(report.run.started_ms)
        );
        if !report.waiting.is_empty() {
            let steps: Vec<String> = report.waiting.iter().map(|w| code(&w.step)).collect();
            let _ = write!(out, ", asks for {}", steps.join(", "));
        }
        out.push('\n');
    }
    let _ = writeln!(out, "\nSee one with `{prefix} status <run>`.");
    out
}

/// Everything known about one run: its state, its steps, and what a person
/// can do now.
///
/// # Arguments
///
/// * `prefix` - the command to type, such as `/workflow`.
#[must_use]
pub fn status(report: &RunReport, prefix: &str) -> String {
    let run = &report.run;
    let id = short_run_id(&run.id);
    let mut out = format!(
        "Workflow {}, run `{}`: **{}**, started {}.\n\n",
        code(&run.name),
        run.id,
        report.status.as_str(),
        time(run.started_ms)
    );
    if run.cancel_requested && !run.status.is_final() {
        out.push_str("It was asked to cancel.\n\n");
    }
    if let Some(reason) = &run.reason {
        let _ = writeln!(out, "Reason:\n\n{}", block(reason));
    }
    let interrupted = report.status == DisplayStatus::Interrupted;
    if !report.steps.is_empty() {
        out.push_str("Steps:\n\n");
        for step in &report.steps {
            out.push_str(&step_line(step, interrupted));
            out.push_str(&item_lines(report, step, interrupted));
        }
        out.push('\n');
    }
    if report.cost != TreeCost::default() {
        let _ = writeln!(out, "Cost so far: {}.\n", code(&cost_text(&report.cost)));
    }
    if interrupted {
        let unfinished: Vec<String> = report
            .steps
            .iter()
            .filter(|step| step.status == WorkflowStepStatus::Running)
            .map(|step| code(&step.step))
            .collect();
        if !unfinished.is_empty() {
            let _ = writeln!(
                out,
                "Interrupted steps may already have changed files: {}. A resume runs them \
                 again.\n",
                unfinished.join(", ")
            );
        }
        let team_running = report
            .steps
            .iter()
            .any(|step| step.status == WorkflowStepStatus::Running && report.is_team(&step.step));
        if team_running {
            out.push_str(
                "A resume starts this step again: the team begins again, with new teammates \
                 and tasks.\n\n",
            );
        }
        let _ = writeln!(out, "Continue the run with `{prefix} resume {id}`.\n");
    }
    for waiting in &report.waiting {
        let (step, message) = (&waiting.step, &waiting.message);
        let text = match form_of(run, step) {
            Some(fields) => form(&run.name, &run.id, step, message, &fields, prefix),
            None => approval(&run.name, &run.id, step, message, prefix),
        };
        let _ = writeln!(out, "{text}");
    }
    out
}

/// One attempt of a step as a list item.
fn step_line(step: &WorkflowStepRow, interrupted: bool) -> String {
    let state = match step.status {
        WorkflowStepStatus::Running if interrupted => "interrupted",
        WorkflowStepStatus::Finished => step.exit.as_deref().unwrap_or("finished"),
        WorkflowStepStatus::Running
        | WorkflowStepStatus::Waiting
        | WorkflowStepStatus::Interrupted
        | WorkflowStepStatus::Cancelled => step.status.as_str(),
    };
    let mut out = format!("- {} attempt {}: {state}", code(&step.step), step.attempt);
    // Nobody knows how long an interrupted step ran.
    let until = step
        .ended_ms
        .or_else(|| (step.status == WorkflowStepStatus::Running && !interrupted).then(now_ms));
    if let Some(until) = until {
        let seconds = until.saturating_sub(step.started_ms) / 1000;
        let _ = write!(out, ", {}", format_duration_compact(seconds));
    }
    if let Some(session) = &step.session_id {
        let _ = write!(out, ", session `{session}`");
    }
    if let Some(reason) = &step.reason {
        let _ = write!(out, ", {}", code(reason));
    }
    out.push('\n');
    out
}

/// How far the items of a For each step are, and those that failed or run. Nothing
/// for another step.
fn item_lines(report: &RunReport, step: &WorkflowStepRow, interrupted: bool) -> String {
    let Some(count) = report.part_count(&step.step, step.attempt) else {
        return String::new();
    };
    let running = if interrupted {
        "interrupted"
    } else {
        "running"
    };
    // A team counts its tasks, or its teammates when it has no tasks; see `part_count`.
    let team = report
        .is_team(&step.step)
        .then(|| report.team_parts(&step.step, step.attempt));
    let noun = match &team {
        Some(parts)
            if parts
                .iter()
                .any(|(part, _)| matches!(part, TeamPart::Task { .. })) =>
        {
            "tasks"
        }
        Some(_) => "teammates",
        None => "items",
    };
    let mut out = format!("  - {} of {} {noun} done", count.done, count.total);
    for (number, what) in [(count.failed, "failed"), (count.running, running)] {
        if number > 0 {
            let _ = write!(out, ", {number} {what}");
        }
    }
    out.push('\n');
    if team.is_some() {
        out.push_str(&team_lines(report, step, running));
        return out;
    }
    // What runs comes first: many failures must not hide it.
    let mut parts: Vec<_> = report
        .parts_of(&step.step, step.attempt)
        .filter(|part| is_shown(part))
        .collect();
    parts.sort_by_key(|part| part.status != WorkflowPartStatus::Running);
    for part in parts.iter().take(MAX_ITEM_LINES) {
        out.push_str(&item_line(part, running));
    }
    if let Some(more) = parts.len().checked_sub(MAX_ITEM_LINES).filter(|n| *n > 0) {
        let _ = writeln!(out, "  - and {more} more");
    }
    out
}

/// Whether a part is listed in a status: one that runs or failed.
fn is_shown(part: &WorkflowPartRow) -> bool {
    match part.status {
        WorkflowPartStatus::Running => true,
        WorkflowPartStatus::Finished => part.exit.as_deref() != Some("done"),
        WorkflowPartStatus::Pending
        | WorkflowPartStatus::Interrupted
        | WorkflowPartStatus::Cancelled => false,
    }
}

/// The leader, teammates and tasks of a Team step that run or failed, running
/// first, at most [`MAX_ITEM_LINES`] of them.
fn team_lines(report: &RunReport, step: &WorkflowStepRow, running: &str) -> String {
    let mut parts: Vec<_> = report
        .team_parts(&step.step, step.attempt)
        .into_iter()
        .filter(|(_, row)| is_shown(row))
        .collect();
    parts.sort_by_key(|(_, row)| row.status != WorkflowPartStatus::Running);
    let mut out = String::new();
    for (part, row) in parts.iter().take(MAX_ITEM_LINES) {
        out.push_str(&team_line(part, row, running));
    }
    if let Some(more) = parts.len().checked_sub(MAX_ITEM_LINES).filter(|n| *n > 0) {
        let _ = writeln!(out, "  - and {more} more");
    }
    out
}

/// One part of a Team step as a list item.
fn team_line(part: &TeamPart, row: &WorkflowPartRow, running: &str) -> String {
    let what = match part {
        TeamPart::Leader { agent } => format!("leader, agent {}", code(agent)),
        TeamPart::Teammate { name, agent, .. } => {
            format!("teammate {}, agent {}", code(name), code(agent))
        }
        TeamPart::Task { id, title, .. } => format!("task {} {}", code(id), code(title)),
    };
    let state = row.exit.as_deref().unwrap_or(running);
    let mut out = format!("  - {what}: {state}");
    if let Some(session) = &row.session_id {
        let _ = write!(out, ", session `{session}`");
    }
    if let Some(reason) = &row.reason {
        let _ = write!(out, ", {}", code(reason));
    }
    out.push('\n');
    out
}

/// One item of a For each step; `running` says what one that has not ended is.
fn item_line(part: &WorkflowPartRow, running: &str) -> String {
    let state = part.exit.as_deref().unwrap_or(running);
    // The item is JSON text; one that cannot be read is shown as it is.
    let item = serde_json::from_str(&part.item)
        .map_or_else(|_| part.item.clone(), |item| item_text(&item));
    let mut out = format!("  - item {} {}: {state}", part.number, code(&item));
    let is_live = part.ended_ms.is_none() && running == "running";
    let until = part.ended_ms.or_else(|| is_live.then(now_ms));
    if let (Some(started), Some(until)) = (part.started_ms, until) {
        let seconds = until.saturating_sub(started) / 1000;
        let _ = write!(out, ", {}", format_duration_compact(seconds));
    }
    if let Some(session) = &part.session_id {
        let _ = write!(out, ", session `{session}`");
    }
    if let Some(reason) = &part.reason {
        let _ = write!(out, ", {}", code(reason));
    }
    out.push('\n');
    out
}

/// A stored time, in UTC.
fn time(ms: i64) -> String {
    chrono::DateTime::from_timestamp_millis(ms).map_or_else(
        || "at an unknown time".to_string(),
        |time| time.format("%Y-%m-%d %H:%M UTC").to_string(),
    )
}

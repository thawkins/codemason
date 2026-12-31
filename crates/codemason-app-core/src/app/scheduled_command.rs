//! `/scheduled`: lists the scheduled jobs of both sources, shows their runs,
//! starts them, and adds and changes those of the app.
//!
//! Every rule and refusal is that of the `App::scheduled_*` methods in
//! [`super::scheduled`], which the dialog uses too. This module reads what was
//! typed and lays out the answers. Times are shown on the reader's own clock.
//!
//! Depends on `codemason-agent` (the jobs as listed), `codemason-types` (runs
//! and Markdown tables), [`crate::scheduled_tables`] (the columns, shared with
//! `cdmn scheduled`) and [`crate::scheduled_panel`] (the words for times and
//! sessions).

use std::collections::BTreeMap;

use chrono::{DateTime, Utc};
use codemason_agent::scheduled::{
    AppJobError, JobDefinition, ListedJob, WebhookSecret, load_job_workflow,
};
use codemason_agent::workflow::{InputError, WorkflowError, render, split_inputs};
use codemason_types::{AppJob, JobWork, ScheduledRun};
use codemason_workflow::{Workflow, resolve_inputs};

use super::App;
use super::mdtable::table;
use crate::scheduled_panel::{
    card_zone, display_instant, local_zone, schedule_summary, session_summary,
};
use crate::scheduled_tables::{
    JOB_COLUMNS, JOB_ID_COLUMN, LOG_SHOWN, RUN_COLUMNS, RUN_JOB_COLUMN, empty_log, job_cells,
    next_due, notes, run_cells, work, zone_of,
};
use crate::status_text;

/// The `/scheduled add` flag that keeps a job's session history.
///
/// Without it each run restarts the job's own session, which is what every
/// schedule did before the option existed; the flag names the other choice, so
/// the common case stays unspelled.
const KEEP_SESSION_FLAG: &str = "--keep-session";

/// The `/scheduled add` flag for a job that runs a workflow.
const WORKFLOW_FLAG: &str = "--workflow";

/// What follows `/scheduled add` for a job that runs a workflow.
const WORKFLOW_FORM: &str = "--workflow <workflow> <name> <schedule> [input=value ...]";

const EMPTY_LIST: &str = "No scheduled jobs. Add one with `/scheduled add`. Jobs with webhooks or \
                          notifications are set up in the config.";

const HELP: &str = "## /scheduled - Jobs that run an agent or a workflow on a schedule\n\n\
     | Sub-command | Usage | Description |\n\
     |---|---|---|\n\
     | `list` | `/scheduled` or `/scheduled list` | Show all jobs, of the app and of the config |\n\
     | `add` | `/scheduled add [--keep-session] <name> <agent> <schedule> \"<prompt>\"` | Create a job in the open project |\n\
     | `add` | `/scheduled add --workflow <workflow> <name> <schedule> [input=value ...]` | Create a job that runs a workflow |\n\
     | `remove` | `/scheduled remove <id>` | Delete a job |\n\
     | `enable` | `/scheduled enable <id>` | Resume a paused job |\n\
     | `disable` | `/scheduled disable <id>` | Pause a job |\n\
     | `detail` | `/scheduled detail <id>` | Show everything about a job |\n\
     | `run` | `/scheduled run <id>` | Start a job now; its schedule stays as it is |\n\
     | `log` | `/scheduled log [id]` | Show the newest runs, of all jobs or of one |\n\
     | `help` | `/scheduled help` | Show this help |\n\n\
     When a job of the app and one of the config have the same id, name them \
     `app:<id>` and `config:<id>`.\n\n\
     Jobs with webhooks or notifications are set up in the `scheduled` block of the \
     config. `remove`, `enable` and `disable` are for jobs of the app: change a job \
     of the config in its file.\n\n\
     **`add` parameters (positional):**\n\n\
     | Position | Parameter | Description |\n\
     |---|---|---|\n\
     | 1 | `name` | Sets the id of the job |\n\
     | 2 | `agent` | Agent type to run |\n\
     | 3 | `schedule` | Schedule expression (see forms below) |\n\
     | 4 | `prompt` | Prompt the agent executes (must be double-quoted) |\n\n\
     **Session option:** a job keeps one session, and each run \
     restarts it with an empty history so it pays for no earlier transcript. \
     `--keep-session` (anywhere before the prompt) keeps that history \
     instead, so each run continues the conversation the one before it left. \
     The dialog's **Restart the session before each run** checkbox sets \
     the same option, and changes it on a stored job.\n\n\
     **Workflow jobs:** nobody is asked again when the workflow runs, so \
     the answer to `add` shows all that will run. Each run uses the workflow file \
     as it is then. The schedule ends before the first `input=`. After it \
     the rest of the line belongs to the value, up to the next input that the \
     workflow has. An approval in the workflow waits until a person answers it.\n\n\
     **Schedule forms:**\n\n\
     | Form | Example |\n\
     |---|---|\n\
     | `at <timestamp>` | One-shot at a specific time |\n\
     | `from <timestamp> every <duration>` | Repeating from a start time |\n\
     | `every <duration>` | Repeating from now |\n\n\
     **Schedule examples:**\n\n\
     | Example | Meaning |\n\
     |---|---|\n\
     | `at 2027-01-15T09:00:00Z` | One-shot run at 9am UTC on Jan 15 2027 |\n\
     | `at 5pm` | One-shot at the next 5pm (today or tomorrow) |\n\
     | `every 30m` | Repeat every 30 minutes starting now |\n\
     | `from 5pm tomorrow every 1h` | Repeat hourly, first run at 5pm tomorrow |\n\
     | `every 1d` | Repeat every 24 hours starting now |\n\n\
     **Timestamps** accept ISO-8601 (`2027-01-15T09:00:00Z`) or \
     natural-language shortcuts: `5pm`, `5:30pm`, `17:00`, `5am tomorrow`.\n\n\
     **Durations:** `<int><unit>` where unit is `m` (mins), `h` (hrs), \
     `d` (days), `w` (wks), or `mo` (months).";

/// The words of `/scheduled add`.
#[derive(Debug, PartialEq, Eq)]
struct NewJob<'a> {
    id: &'a str,
    agent: &'a str,
    schedule: String,
    prompt: &'a str,
    keep_session: bool,
}

/// Why the words of `/scheduled add` are not a job.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum AddProblem {
    Prompt,
    Agent,
    Schedule,
}

impl AddProblem {
    /// What to tell, and the status line.
    fn told(self) -> (&'static str, &'static str) {
        match self {
            Self::Prompt => (
                "The prompt must be enclosed in double quotes.",
                status_text::SCHEDULED_ADD_NO_PROMPT,
            ),
            Self::Agent => (
                "Missing agent and schedule expression.",
                status_text::SCHEDULED_ADD_NO_AGENT,
            ),
            Self::Schedule => (
                "Missing schedule expression.",
                status_text::SCHEDULED_ADD_NO_SCHEDULE,
            ),
        }
    }
}

impl App {
    /// Answers `/scheduled` with the arguments `args`.
    pub(super) async fn handle_scheduled_command(&mut self, args: &str) {
        let args = args.trim();
        let (sub, rest) = args.split_once(char::is_whitespace).unwrap_or((args, ""));
        let (sub, rest) = (sub.to_lowercase(), rest.trim());
        match sub.as_str() {
            "" | "list" => self.show_scheduled_list(),
            "add" if names_workflow(rest) => self.scheduled_add_workflow_command(rest).await,
            "add" => self.scheduled_add_command(rest),
            "log" => self.show_scheduled_log(rest),
            "help" | "--help" | "-h" => {
                self.answer_scheduled("help", HELP, status_text::SCHEDULED_HELP)
            }
            "remove" | "enable" | "disable" | "detail" | "run" if rest.is_empty() => self
                .answer_scheduled(
                    &sub,
                    &format!("Usage: `/scheduled {sub} <id>`"),
                    &status_text::scheduled_usage(&sub),
                ),
            "remove" => {
                let removed = self.scheduled_delete(rest);
                self.answer_change("remove", removed, "[ok]", status_text::SCHEDULED_REMOVED);
            }
            "enable" => {
                let enabled = self.scheduled_set_enabled(rest, true);
                self.answer_change("enable", enabled, "[ok]", status_text::SCHEDULED_ENABLED);
            }
            "disable" => {
                let disabled = self.scheduled_set_enabled(rest, false);
                self.answer_change(
                    "disable",
                    disabled,
                    "[pause]",
                    status_text::SCHEDULED_DISABLED,
                );
            }
            "run" => {
                let started = self.scheduled_run_now(rest).await;
                self.answer_change("run", started, "[ok]", &status_text::scheduled_run(rest));
            }
            "detail" => match self.scheduled_job(rest) {
                Ok(job) => self.answer_scheduled(
                    "detail",
                    &detail(&job, Utc::now()),
                    status_text::SCHEDULED_DETAIL,
                ),
                Err(refused) => self.refuse_scheduled("detail", &refused),
            },
            _ => self.answer_scheduled(
                "",
                &format!("[warn] Unknown sub-command '{sub}'. Use `/scheduled help` for usage."),
                status_text::SCHEDULED_UNKNOWN,
            ),
        }
    }

    /// Shows `text` as the answer to the sub-command `sub`, and `status` in the
    /// status line.
    fn answer_scheduled(&mut self, sub: &str, text: &str, status: &str) {
        let command = format!("/scheduled {sub}");
        self.append_assistant_text(&format!("From: {}\n\n{text}", command.trim_end()));
        self.status = status.to_string();
    }

    /// Shows why the sub-command `sub` was not carried out.
    fn refuse_scheduled(&mut self, sub: &str, refused: &str) {
        self.answer_scheduled(
            sub,
            &format!("[warn] {refused}"),
            &status_text::scheduled_refused(sub),
        );
    }

    /// Shows the outcome of a sub-command that changes or starts a job: its
    /// line after `mark`, or why it was refused.
    fn answer_change(
        &mut self,
        sub: &str,
        outcome: Result<String, String>,
        mark: &str,
        status: &str,
    ) {
        match outcome {
            Ok(line) => self.answer_scheduled(sub, &format!("{mark} {line}"), status),
            Err(refused) => self.refuse_scheduled(sub, &refused),
        }
    }

    fn show_scheduled_list(&mut self) {
        let read = self
            .scheduled_jobs()
            .and_then(|jobs| Ok((jobs, self.damaged_scheduled_jobs()?)));
        match read {
            Ok((jobs, damaged)) if jobs.is_empty() && damaged.is_empty() => {
                self.answer_scheduled("list", EMPTY_LIST, status_text::SCHEDULED_LIST_EMPTY);
            }
            Ok((jobs, damaged)) => {
                let mut text = format!("## Scheduled Jobs\n\n{}", jobs_table(&jobs, Utc::now()));
                for warning in damaged {
                    text.push_str(&format!("\n\n[warn] {warning}"));
                }
                self.answer_scheduled("list", &text, status_text::SCHEDULED_LIST);
            }
            Err(refused) => self.refuse_scheduled("list", &refused),
        }
    }

    /// Shows the newest runs of the job `name`, or of all jobs when it is empty.
    fn show_scheduled_log(&mut self, name: &str) {
        let name = Some(name).filter(|name| !name.is_empty());
        match self.scheduled_runs(name, LOG_SHOWN) {
            Ok(runs) if runs.is_empty() => {
                let text = format!("[i]  {}", empty_log(name));
                self.answer_scheduled("log", &text, status_text::SCHEDULED_LOG_EMPTY);
            }
            Ok(runs) => {
                let text = format!("## Execution Log\n\n{}", runs_table(&runs));
                self.answer_scheduled("log", &text, status_text::SCHEDULED_LOG);
            }
            Err(refused) => self.refuse_scheduled("log", &refused),
        }
    }

    /// Creates the job that `typed`, what follows `/scheduled add`, describes.
    fn scheduled_add_command(&mut self, typed: &str) {
        const EXAMPLE: &str = "Example: `/scheduled add nightly general every 30m \"Run tests\"`";
        const FORM: &str = "<name> <agent> <schedule> \"<prompt>\"";
        if typed.is_empty() {
            let text = format!(
                "Usage: `/scheduled add {FORM}`\n\
                 or: `/scheduled add {WORKFLOW_FORM}`\n\n{EXAMPLE}\n\n\
                 Add `{KEEP_SESSION_FLAG}` before the prompt to keep the job's session \
                 history instead of restarting it each run."
            );
            self.answer_scheduled("add", &text, &status_text::scheduled_usage("add"));
            return;
        }
        let new = match parse_new_job(typed) {
            Ok(new) => new,
            Err(problem) => {
                let (told, status) = problem.told();
                let text = format!("[warn] {told}\n\nFormat: `{FORM}`\n{EXAMPLE}");
                self.answer_scheduled("add", &text, status);
                return;
            }
        };
        let added = self.add_job(
            new.id,
            new.agent,
            &new.schedule,
            new.prompt,
            !new.keep_session,
        );
        let (text, status) = match added {
            Ok(job) => (
                format!("[ok] Scheduled job created.\n\n{}", added_table(&job)),
                status_text::SCHEDULED_ADDED,
            ),
            Err(error) => not_added(&error),
        };
        self.answer_scheduled("add", &text, status);
    }

    /// Creates the job that `typed`, which has [`WORKFLOW_FLAG`], describes.
    ///
    /// The answer quotes a workflow file, so it is only shown and never becomes
    /// part of a conversation with a model, as those of `/workflow`.
    async fn scheduled_add_workflow_command(&mut self, typed: &str) {
        let (text, status) = match self.add_typed_workflow(typed).await {
            Ok(text) => (text, status_text::SCHEDULED_ADDED.to_string()),
            Err(refused) => refused,
        };
        self.on_report_block(&format!("From: /scheduled add\n\n{text}"));
        self.status = status;
    }

    /// Adds the job that `typed` describes and returns the answer, or else what
    /// to tell and the status line.
    async fn add_typed_workflow(&mut self, typed: &str) -> Result<String, (String, String)> {
        let refused = |why: String| (why, status_text::scheduled_refused("add"));
        let malformed = |why: &str| {
            let why = format!("[warn] {why}\n\nFormat: `/scheduled add {WORKFLOW_FORM}`");
            (why, status_text::scheduled_usage("add"))
        };
        let new = parse_new_workflow(typed).map_err(malformed)?;
        let (name, folder) = (new.workflow.to_string(), self.folder_of_new_jobs());
        let loaded = tokio::task::spawn_blocking(move || load_job_workflow(&name, &folder))
            .await
            .unwrap_or_else(|e| Err(WorkflowError::Internal(e.into())))
            .map_err(|e| refused(format!("[warn] {}", render::error(&e))))?;
        let workflow = &loaded.workflow;
        let declared: Vec<&str> = workflow.inputs.keys().map(String::as_str).collect();
        let (schedule, inputs) = split_schedule(new.rest, &declared);
        if schedule.is_empty() {
            return Err(malformed("Missing schedule expression."));
        }
        let inputs = read_inputs(schedule, inputs, &declared, workflow)
            .map_err(|e| refused(format!("[warn] {}", render::error(&e.into()))))?;
        let given = inputs_block(&inputs, Some(workflow));
        let job = self
            .add_workflow_job(new.id, &loaded, inputs, schedule)
            .map_err(|e| {
                let (text, status) = not_added(&e);
                (text, status.to_string())
            })?;
        Ok(format!(
            "[ok] Scheduled job created.\n\n{}{}\nThis will run:\n\n{}{}{}",
            added_table(&job),
            given,
            render::steps_of(&loaded),
            render::warnings(&loaded),
            self.unattended(),
        ))
    }
}

/// What to tell when `error` kept a job from being added, and the status line.
fn not_added(error: &AppJobError) -> (String, &'static str) {
    match error {
        AppJobError::BadSchedule { text, reason } => (
            format!("[err] Failed to parse schedule `{text}`:\n  {reason}"),
            status_text::SCHEDULED_ADD_PARSE_ERROR,
        ),
        AppJobError::Storage(e) => (
            format!("[err] Failed to store the job: {e}"),
            status_text::SCHEDULED_ADD_STORE_ERROR,
        ),
        AppJobError::BadId(_)
        | AppJobError::NoAgent
        | AppJobError::NoPrompt
        | AppJobError::NoWorkflow
        | AppJobError::Taken { .. }
        | AppJobError::Unknown(_)
        | AppJobError::TimePassed(_) => (
            format!("[err] {error}"),
            status_text::SCHEDULED_ADD_STORE_ERROR,
        ),
    }
}

/// Why [`KEEP_SESSION_FLAG`] is refused for a job that runs a workflow.
const NO_SESSION_TO_KEEP: &str =
    "`--keep-session` is for a job that runs an agent: each run of a workflow has its own session.";

/// The words of `/scheduled add` for a job that runs a workflow.
#[derive(Debug, PartialEq, Eq)]
struct NewWorkflow<'a> {
    workflow: &'a str,
    id: &'a str,
    /// The schedule and the inputs. Only the workflow tells them apart.
    rest: &'a str,
}

/// Whether `typed` has [`WORKFLOW_FLAG`] among its words. One in a quoted prompt
/// does not count.
fn names_workflow(typed: &str) -> bool {
    let (before, _) = typed.split_once('"').unwrap_or((typed, ""));
    before.split_whitespace().any(|word| word == WORKFLOW_FLAG)
}

/// `text` split after its first word.
fn first_word(text: &str) -> (&str, &str) {
    let text = text.trim_start();
    text.split_once(char::is_whitespace).unwrap_or((text, ""))
}

/// Reads `--workflow <workflow> <name> <rest>`, or tells what is wrong.
fn parse_new_workflow(typed: &str) -> Result<NewWorkflow<'_>, &'static str> {
    // Anywhere, as after an input it would else become part of the value.
    if typed.split_whitespace().any(|it| it == KEEP_SESSION_FLAG) {
        return Err(NO_SESSION_TO_KEEP);
    }
    let (flag, rest) = first_word(typed);
    let (workflow, rest) = first_word(rest);
    let (id, rest) = first_word(rest);
    if flag != WORKFLOW_FLAG {
        return Err("`--workflow` comes first.");
    }
    if id.is_empty() {
        return Err("Missing workflow or job name.");
    }
    Ok(NewWorkflow {
        workflow,
        id,
        rest: rest.trim(),
    })
}

/// Splits `text` into the schedule, which ends before the first `input=` of an
/// input in `declared`, and the text of the inputs.
fn split_schedule<'a>(text: &'a str, declared: &[&str]) -> (&'a str, &'a str) {
    match split_inputs(text, declared) {
        Err(InputError::LeadingText(schedule)) => text.split_at(schedule.len()),
        Ok(_) | Err(_) => ("", text),
    }
}

/// Reads the inputs in `text`, which follow `schedule`, and checks them: a run
/// does so too, but nobody may look at it then.
fn read_inputs(
    schedule: &str,
    text: &str,
    declared: &[&str],
    workflow: &Workflow,
) -> Result<BTreeMap<String, String>, InputError> {
    // No schedule has a `=`, so a word with one is an input that is not declared.
    let unknown = |word: &str| word.split_once('=').map(|(name, _)| name.to_string());
    let unknown: Vec<_> = schedule.split_whitespace().filter_map(unknown).collect();
    if !unknown.is_empty() {
        return Err(InputError::Unknown(unknown));
    }
    let inputs = split_inputs(text, declared)?;
    resolve_inputs(workflow, inputs.clone())?;
    Ok(inputs)
}

/// Reads `[--keep-session] <name> <agent> <schedule> "<prompt>"`.
fn parse_new_job(typed: &str) -> Result<NewJob<'_>, AddProblem> {
    let (before, prompt) = split_prompt(typed).ok_or(AddProblem::Prompt)?;
    // The session option is a flag among the positional words, so it is taken
    // out wherever it sits rather than being a position of its own.
    let (flags, words): (Vec<&str>, Vec<&str>) = before
        .split_whitespace()
        .partition(|word| *word == KEEP_SESSION_FLAG);
    match words.as_slice() {
        [] | [_] => Err(AddProblem::Agent),
        [_, _] => Err(AddProblem::Schedule),
        [id, agent, schedule @ ..] => Ok(NewJob {
            id,
            agent,
            schedule: schedule.join(" "),
            prompt,
            keep_session: !flags.is_empty(),
        }),
    }
}

/// Splits `typed` into the text before the first double quote and what stands
/// between it and the last one; `None` when there are no two quotes.
fn split_prompt(typed: &str) -> Option<(&str, &str)> {
    let (before, rest) = typed.split_once('"')?;
    let (prompt, _) = rest.rsplit_once('"')?;
    Some((before, prompt))
}

/// `value` as code, for an id or another word that is typed.
fn code(value: &str) -> String {
    format!("`{value}`")
}

/// A two-column table of `fields`.
fn field_table(fields: Vec<(&str, String)>) -> String {
    let rows = fields
        .into_iter()
        .map(|(field, value)| vec![field.to_string(), value]);
    table(&["Field", "Value"], rows)
}

/// What `/scheduled add` tells of the new `job`.
fn added_table(job: &AppJob) -> String {
    let zone = card_zone(job);
    let (runs, prompt) = match &job.work {
        JobWork::Agent { agent, prompt } => (("Agent", code(agent)), Some(prompt)),
        JobWork::Workflow(workflow) => (("Workflow", code(&workflow.name)), None),
    };
    let mut fields = vec![
        ("ID", code(&job.id)),
        runs,
        (
            "Schedule",
            format!("{} ({})", code(&job.schedule), schedule_summary(job, zone)),
        ),
    ];
    // Only an agent has a session that goes on from run to run.
    if prompt.is_some() {
        fields.push(("Session", session_summary(job).to_string()));
    }
    fields.push(("Next due", display_instant(job.next_due, zone)));
    fields.extend(prompt.map(|prompt| ("Prompt", format!("\"{prompt}\""))));
    field_table(fields)
}

/// The inputs that a job gives its workflow, to follow its table, or nothing. With
/// the workflow at hand also the defaults of those left out, as they are now.
fn inputs_block(given: &BTreeMap<String, String>, workflow: Option<&Workflow>) -> String {
    let mut lines: Vec<_> = given
        .iter()
        .map(|(name, value)| format!("{name} = {value}"))
        .collect();
    let declared = workflow.into_iter().flat_map(|workflow| &workflow.inputs);
    lines.extend(
        declared
            .filter(|(name, _)| !given.contains_key(*name))
            .filter_map(|(name, input)| Some((name, input.default.as_ref()?)))
            .map(|(name, default)| format!("{name} (default) = {default}")),
    );
    if lines.is_empty() {
        return String::new();
    }
    format!("\nInputs:\n\n{}", render::block(&lines.join("\n")))
}

/// The table of `/scheduled list`.
fn jobs_table(jobs: &[ListedJob], now: DateTime<Utc>) -> String {
    let rows = jobs.iter().map(|job| {
        let mut cells = job_cells(job, now);
        cells[JOB_ID_COLUMN] = code(&cells[JOB_ID_COLUMN]);
        cells.to_vec()
    });
    table(&JOB_COLUMNS, rows)
}

/// What `/scheduled detail` tells of `job`.
fn detail(job: &ListedJob, now: DateTime<Utc>) -> String {
    let zone = zone_of(job, now);
    let mut fields = vec![
        ("ID", code(job.id())),
        ("Source", job.source().to_string()),
        match job.definition.workflow() {
            Some(workflow) => ("Workflow", code(&workflow.name)),
            None => ("Agent", code(&work(job))),
        },
        ("Starts", job.starts_on(zone)),
        ("State", job.state().to_string()),
        ("Next due", next_due(job, now, zone)),
        ("Folder", job.directory.clone()),
        ("Notes", notes(job)),
    ];
    match &job.definition {
        JobDefinition::App(definition) => {
            let shown = |at| display_instant(at, local_zone(at));
            let last_run = job.last_run.map_or_else(|| "never".to_string(), shown);
            if job.definition.workflow().is_none() {
                fields.push(("Session", session_summary(definition).to_string()));
            }
            fields.extend([
                ("Created", shown(definition.created_at)),
                ("Last run", last_run),
            ]);
        }
        JobDefinition::Config(definition) => {
            fields.push(("Name", definition.display_name().to_string()));
            if let Some(secret) = &job.webhook_secret {
                fields.push(("Webhook secret", secret_text(secret)));
            }
            let kinds = job.notifications();
            if !kinds.is_empty() {
                fields.push(("Notifications", kinds.join(", ")));
            }
        }
    }
    let told = format!("## Job `{}`\n\n{}", job.id(), field_table(fields));
    if let Some(workflow) = job.definition.workflow() {
        return told + &inputs_block(&workflow.inputs, None);
    }
    let Some(prompt) = job.definition.prompt() else {
        return told;
    };
    let fence = fence_around(prompt);
    format!("{told}\n**Prompt:**\n\n{fence}\n{prompt}\n{fence}")
}

/// The fence of a code block that `text` cannot end early: longer than every
/// run of backticks in it.
fn fence_around(text: &str) -> String {
    let runs = text.split(|c| c != '`').map(str::len);
    "`".repeat(runs.max().unwrap_or(0).max(2) + 1)
}

/// The variable of a webhook's secret and whether it is set, never its value.
fn secret_text(secret: &WebhookSecret) -> String {
    match secret {
        WebhookSecret::NotNamed => "no variable named".to_string(),
        WebhookSecret::Missing(name) => format!("`{name}` (not set)"),
        WebhookSecret::Set(name) => format!("`{name}` (set)"),
    }
}

/// The table of `/scheduled log`.
fn runs_table(runs: &[ScheduledRun]) -> String {
    let rows = runs.iter().map(|run| {
        let mut cells = run_cells(run);
        cells[RUN_JOB_COLUMN] = code(&cells[RUN_JOB_COLUMN]);
        cells.to_vec()
    });
    table(&RUN_COLUMNS, rows)
}

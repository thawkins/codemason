//! `/scheduled`: lists the scheduled jobs of both sources, shows their runs,
//! starts them, and adds and changes those of the app.
//!
//! Every rule and refusal is that of the `App::scheduled_*` methods in
//! [`super::scheduled`], which the dialog uses too. This module reads what was
//! typed and lays out the answers. Times are shown on the reader's own clock.
//!
//! Depends on `codemason-agent` (the jobs as listed), `codemason-types` (runs
//! and Markdown tables) and [`crate::scheduled_panel`] (the words for times and
//! sessions).

use chrono::{DateTime, FixedOffset, Utc};
use codemason_agent::scheduled::{AppJobError, JobDefinition, ListedJob, WebhookSecret, run_state};
use codemason_types::{AppJob, ScheduledRun};

use super::App;
use super::mdtable::table;
use crate::scheduled_panel::{
    card_zone, display_instant, due_in_words, local_zone, schedule_summary, session_summary,
};

/// How many runs `/scheduled log` shows.
const LOG_SHOWN: usize = 100;

/// The `/scheduled add` flag that keeps a job's session history.
///
/// Without it each run restarts the job's own session, which is what every
/// schedule did before the option existed; the flag names the other choice, so
/// the common case stays unspelled.
const KEEP_SESSION_FLAG: &str = "--keep-session";

const EMPTY_LIST: &str = "No scheduled jobs. Add one with `/scheduled add`. Jobs with webhooks or \
                          notifications are set up in the config.";

const HELP: &str = "## /scheduled - Jobs that run an agent on a schedule\n\n\
     | Sub-command | Usage | Description |\n\
     |---|---|---|\n\
     | `list` | `/scheduled` or `/scheduled list` | Show all jobs, of the app and of the config |\n\
     | `add` | `/scheduled add [--keep-session] <name> <agent> <schedule> \"<prompt>\"` | Create a job in the open project |\n\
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
     **Schedule forms:**\n\n\
     | Form | Example |\n\
     |---|---|\n\
     | `at <timestamp>` | One-shot at a specific time |\n\
     | `from <timestamp> every <duration>` | Repeating from a start time |\n\
     | `every <duration>` | Repeating from now |\n\n\
     **Schedule examples:**\n\n\
     | Example | Meaning |\n\
     |---|---|\n\
     | `at 2025-01-15T09:00:00Z` | One-shot run at 9am UTC on Jan 15 2025 |\n\
     | `at 5pm` | One-shot at the next 5pm (today or tomorrow) |\n\
     | `every 30m` | Repeat every 30 minutes starting now |\n\
     | `from 5pm tomorrow every 1h` | Repeat hourly, first run at 5pm tomorrow |\n\
     | `every 1d` | Repeat every 24 hours starting now |\n\n\
     **Timestamps** accept ISO-8601 (`2025-01-15T09:00:00Z`) or \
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
    /// What to tell, and the end of the status line.
    fn told(self) -> (&'static str, &'static str) {
        match self {
            Self::Prompt => (
                "The prompt must be enclosed in double quotes.",
                "missing prompt",
            ),
            Self::Agent => ("Missing agent and schedule expression.", "missing agent"),
            Self::Schedule => ("Missing schedule expression.", "missing schedule"),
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
            "add" => self.scheduled_add_command(rest),
            "log" => self.show_scheduled_log(rest),
            "help" | "--help" | "-h" => self.answer_scheduled("help", HELP, "help"),
            "remove" | "enable" | "disable" | "detail" | "run" if rest.is_empty() => self
                .answer_scheduled(
                    &sub,
                    &format!("Usage: `/scheduled {sub} <id>`"),
                    &format!("{sub} usage"),
                ),
            "remove" => {
                let removed = self.scheduled_delete(rest);
                self.answer_change("remove", removed, "[ok]", "removed");
            }
            "enable" => {
                let enabled = self.scheduled_set_enabled(rest, true);
                let enabled = enabled.map(|_| format!("Job `{rest}` enabled."));
                self.answer_change("enable", enabled, "[ok]", "enabled");
            }
            "disable" => {
                let disabled = self.scheduled_set_enabled(rest, false);
                let disabled = disabled.map(|_| format!("Job `{rest}` disabled."));
                self.answer_change("disable", disabled, "[pause]", "disabled");
            }
            "run" => {
                let started = self.scheduled_run_now(rest).await;
                self.answer_change("run", started, "[ok]", &format!("run {rest}"));
            }
            "detail" => match self.scheduled_job(rest) {
                Ok(job) => self.answer_scheduled("detail", &detail(&job, Utc::now()), "detail"),
                Err(refused) => self.refuse_scheduled("detail", &refused),
            },
            _ => self.answer_scheduled(
                "",
                &format!("[warn] Unknown sub-command '{sub}'. Use `/scheduled help` for usage."),
                "unknown",
            ),
        }
    }

    /// Shows `text` as the answer to the sub-command `sub`, and `status` in the
    /// status line.
    fn answer_scheduled(&mut self, sub: &str, text: &str, status: &str) {
        let command = format!("/scheduled {sub}");
        self.append_assistant_text(&format!("From: {}\n\n{text}", command.trim_end()));
        self.status = format!("scheduled: {status}");
    }

    /// Shows why the sub-command `sub` was not carried out.
    fn refuse_scheduled(&mut self, sub: &str, refused: &str) {
        self.answer_scheduled(sub, &format!("[warn] {refused}"), &format!("{sub} refused"));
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
        match self.scheduled_jobs() {
            Ok(jobs) if jobs.is_empty() => {
                self.answer_scheduled("list", EMPTY_LIST, "list empty");
            }
            Ok(jobs) => {
                let text = format!("## Scheduled Jobs\n\n{}", jobs_table(&jobs, Utc::now()));
                self.answer_scheduled("list", &text, "list");
            }
            Err(refused) => self.refuse_scheduled("list", &refused),
        }
    }

    /// Shows the newest runs of the job `name`, or of all jobs when it is empty.
    fn show_scheduled_log(&mut self, name: &str) {
        let name = Some(name).filter(|name| !name.is_empty());
        match self.scheduled_runs(name, LOG_SHOWN) {
            Ok(runs) if runs.is_empty() => {
                let of_job = name.map_or_else(String::new, |name| format!(" for job `{name}`"));
                let text = format!("[i]  No execution log entries{of_job}.");
                self.answer_scheduled("log", &text, "log empty");
            }
            Ok(runs) => {
                let text = format!("## Execution Log\n\n{}", runs_table(&runs));
                self.answer_scheduled("log", &text, "log");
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
                "Usage: `/scheduled add {FORM}`\n\n{EXAMPLE}\n\n\
                 Add `{KEEP_SESSION_FLAG}` before the prompt to keep the job's session \
                 history instead of restarting it each run."
            );
            self.answer_scheduled("add", &text, "add usage");
            return;
        }
        let new = match parse_new_job(typed) {
            Ok(new) => new,
            Err(problem) => {
                let (told, status) = problem.told();
                let text = format!("[warn] {told}\n\nFormat: `{FORM}`\n{EXAMPLE}");
                self.answer_scheduled("add", &text, &format!("add {status}"));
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
                "added",
            ),
            Err(AppJobError::BadSchedule { text, reason }) => (
                format!("[err] Failed to parse schedule `{text}`:\n  {reason}"),
                "add parse error",
            ),
            Err(AppJobError::Storage(e)) => (
                format!("[err] Failed to store the job: {e}"),
                "add store error",
            ),
            Err(
                error @ (AppJobError::BadId(_)
                | AppJobError::NoAgent
                | AppJobError::NoPrompt
                | AppJobError::Taken { .. }
                | AppJobError::Unknown(_)
                | AppJobError::TimePassed(_)),
            ) => (format!("[err] {error}"), "add store error"),
        };
        self.answer_scheduled("add", &text, status);
    }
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
    field_table(vec![
        ("ID", code(&job.id)),
        ("Agent", code(&job.agent)),
        (
            "Schedule",
            format!("{} ({})", code(&job.schedule), schedule_summary(job, zone)),
        ),
        ("Session", session_summary(job).to_string()),
        ("Next due", display_instant(job.next_due, zone)),
        ("Prompt", format!("\"{}\"", job.prompt)),
    ])
}

/// The table of `/scheduled list`.
fn jobs_table(jobs: &[ListedJob], now: DateTime<Utc>) -> String {
    const HEADERS: [&str; 8] = [
        "Id", "Source", "Agent", "Starts", "State", "Next due", "Folder", "Notes",
    ];
    let rows = jobs.iter().map(|job| {
        let zone = zone_of(job, now);
        vec![
            code(job.id()),
            job.source().to_string(),
            agent(job).to_string(),
            job.starts_on(zone),
            job.state().to_string(),
            next_due(job, now, zone),
            job.directory.clone(),
            notes(job),
        ]
    });
    table(&HEADERS, rows)
}

/// The reader's own zone at the time that is shown for `job`.
fn zone_of(job: &ListedJob, now: DateTime<Utc>) -> FixedOffset {
    local_zone(job.next_due.unwrap_or(now))
}

/// The agent of `job`; `default` when a job of the config names none.
fn agent(job: &ListedJob) -> &str {
    match &job.definition {
        JobDefinition::App(job) => &job.agent,
        JobDefinition::Config(job) => job.agent.as_deref().unwrap_or("default"),
    }
}

/// When `job` runs next, or `-` when no schedule will start it.
fn next_due(job: &ListedJob, now: DateTime<Utc>, zone: FixedOffset) -> String {
    job.upcoming()
        .map_or_else(|| "-".to_string(), |due| due_in_words(due, now, zone))
}

/// What is special about `job`, or `-`.
fn notes(job: &ListedJob) -> String {
    let mut notes = Vec::new();
    if let Some(backend) = job.shown_backend() {
        notes.push(format!("backend {backend}"));
    }
    let kinds = job.notifications();
    if !kinds.is_empty() {
        notes.push(format!("notifies {}", kinds.join(", ")));
    }
    if job.running {
        notes.push("running".to_string());
    }
    notes.extend(job.warnings());
    if notes.is_empty() {
        return "-".to_string();
    }
    notes.join("; ")
}

/// What `/scheduled detail` tells of `job`.
fn detail(job: &ListedJob, now: DateTime<Utc>) -> String {
    let zone = zone_of(job, now);
    let mut fields = vec![
        ("ID", code(job.id())),
        ("Source", job.source().to_string()),
        ("Agent", code(agent(job))),
        ("Starts", job.starts_on(zone)),
        ("State", job.state().to_string()),
        ("Next due", next_due(job, now, zone)),
        ("Folder", job.directory.clone()),
        ("Notes", notes(job)),
    ];
    let prompt = match &job.definition {
        JobDefinition::App(job) => {
            let shown = |at| display_instant(at, local_zone(at));
            let last_run = job.last_fired.map_or_else(|| "never".to_string(), shown);
            fields.extend([
                ("Session", session_summary(job).to_string()),
                ("Created", shown(job.created_at)),
                ("Last run", last_run),
            ]);
            &job.prompt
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
            &definition.prompt
        }
    };
    format!(
        "## Job `{}`\n\n{}\n**Prompt:**\n\n```\n{prompt}\n```",
        job.id(),
        field_table(fields)
    )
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
    const HEADERS: [&str; 7] = [
        "Started", "Job", "Source", "Trigger", "Outcome", "Backend", "Reason",
    ];
    let rows = runs.iter().map(|run| {
        vec![
            display_instant(run.started_at, local_zone(run.started_at)),
            code(&run.job_id),
            run.source.to_string(),
            run.trigger.as_str().to_string(),
            run_state(run).to_string(),
            run.backend.clone(),
            run.detail.clone().unwrap_or_else(|| "-".to_string()),
        ]
    });
    table(&HEADERS, rows)
}

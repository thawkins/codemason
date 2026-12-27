//! What the dialog of scheduled jobs lists, and the rules it applies.
//!
//! The dialog (`codemason_gui::dialogs::scheduled`) is a frontend view of
//! the scheduled jobs: it lists them, adds one, pauses or resumes one, runs
//! one now, shows the runs of one and deletes one. Every one of those is a
//! backend method on [`App`](crate::app::App) (`App::scheduled_jobs`,
//! `App::scheduled_add`, `App::scheduled_set_enabled`,
//! `App::scheduled_set_reset_session`, `App::scheduled_run_now`,
//! `App::scheduled_runs`, `App::scheduled_delete`), so the dialog parses no
//! command text and the entries and their state are the ones `/scheduled list`
//! reports.
//!
//! What lives here is the text the cards show and the rules that decide whether
//! a new job may be created, kept out of the frontend so a second frontend can
//! render the same facts and refuse the same names:
//!
//! - [`valid_job_id`] - the name rule (`/scheduled add`'s `<name>`);
//! - [`schedule_problem`] - why a typed schedule cannot be scheduled, which is
//!   the schedule grammar's own error (`codemason_types::parse_schedule`), so
//!   the dialog and the command refuse the same expressions;
//! - [`schedule_in_words`], [`schedule_summary`], [`due_summary`],
//!   [`next_run_summary`], [`last_run_summary`] - a job's schedule, its next
//!   or overdue instant and when it last ran;
//! - [`session_summary`] - what a job's runs do with the session they share:
//!   restart it from an empty history, or continue the one the last run left;
//! - [`prompt_summary`] - the prompt as a card line, whitespace collapsed.
//!
//! # Local times in, UTC stored
//!
//! A person schedules a job against their own clock, so the dialog accepts and
//! shows local wall-clock times while every instant it stores and compares is
//! UTC:
//!
//! - [`local_start`] turns a typed start time that names no zone into the same
//!   wall-clock time with its local offset spelled out, so the grammar never
//!   has to guess a zone - and refuses, in
//!   [`nonexistent_start_message`]'s words, a wall clock the machine's zone
//!   skips over a daylight-saving change, rather than scheduling another
//!   instant;
//! - [`local_zone`] and [`card_zone`] say which zone a card is drawn in, and
//!   the summary functions write their instants at the zone they are given.
//!
//! Dependencies: `chrono` (instants and the machine's own zone),
//! `codemason-agent` (the jobs as listed), `codemason-config` (their triggers)
//! and `codemason-types` (the job, the schedule grammar and its description).

use chrono::{DateTime, FixedOffset, Local, LocalResult, NaiveDateTime, TimeZone, Utc};
use codemason_agent::scheduled::{JobDefinition, JobStart, ListedJob};
use codemason_config::JobTrigger;
use codemason_types::AppJob;
use codemason_types::schedule::{Schedule, ScheduleForm};

/// Longest job name [`valid_job_id`] accepts, in characters.
pub const MAX_ID_LEN: usize = codemason_types::JOB_ID_MAX_LEN;

/// Longest prompt [`prompt_summary`] returns, in characters, before it is cut
/// and ended with `...`.
pub const PROMPT_PREVIEW_CHARS: usize = 120;

/// What [`last_run_summary`] returns for a job that has never run.
pub const NEVER_RUN: &str = "never";

/// What [`next_run_summary`] returns for a config job with a schedule that will
/// not start it.
pub const NO_NEXT_RUN: &str = "none";

/// The line [`session_summary`] returns for a run that deletes its session's
/// history before each run.
pub const RESET_SESSION: &str = "restarts its session each run";

/// The line [`session_summary`] returns for a run that continues the session
/// its last run left.
pub const KEEP_SESSION: &str = "continues its session each run";

/// The line [`schedule_problem`] returns for a blank schedule.
pub const SCHEDULE_REQUIRED: &str = "A schedule is required.";

/// Whether `id` is usable as the name of a scheduled job.
///
/// The name is the job id `/scheduled add` takes and `/scheduled remove` names, so it
/// is kept to what a person can read back and retype: letters, digits, `-`,
/// `_` and `.`, at most [`MAX_ID_LEN`] characters. Surrounding whitespace is
/// not part of the name, so a name padded with spaces is accepted and stored
/// trimmed.
///
/// # Arguments
///
/// * `id` - the name as typed.
///
/// # Returns
///
/// `true` when the name can be stored.
#[must_use]
pub fn valid_job_id(id: &str) -> bool {
    codemason_types::valid_job_id(id)
}

/// Why `expr` cannot be scheduled, or `None` when it parses.
///
/// The expression is handed to [`codemason_types::parse_schedule`] - the same
/// parser `/scheduled add` uses - so the dialog's answer and the command's refusal
/// are one rule. `now` is the instant a repeat-without-a-start schedule starts
/// from, passed in so a caller (and a test) owns the clock.
///
/// # Arguments
///
/// * `expr` - the typed schedule, e.g. `every 30m`.
/// * `now` - the instant `expr` is parsed against.
///
/// # Returns
///
/// The parser's message when the expression is not a schedule, or `None` when
/// it is.
#[must_use]
pub fn schedule_problem(expr: &str, now: DateTime<Utc>) -> Option<String> {
    let expr = expr.trim();
    if expr.is_empty() {
        return Some(SCHEDULE_REQUIRED.to_string());
    }
    codemason_types::parse_schedule(expr, now)
        .err()
        .map(|error| error.to_string())
}

/// The schedule a stored row describes, in words.
///
/// It is the schedule's own description
/// ([`Schedule::human_readable_at`](codemason_types::Schedule::human_readable_at)),
/// so the dialog and `/scheduled list` name a schedule the same way. One that cannot
/// be read is shown as typed.
///
/// # Arguments
///
/// * `row` - the stored event.
/// * `zone` - the offset the start time is written at ([`card_zone`] is the
///   zone a card shows its own instants in).
///
/// # Returns
///
/// The description, e.g. `every 30m` or `at 2026-01-02T09:00:00+01:00`.
#[must_use]
pub fn schedule_summary(row: &AppJob, zone: FixedOffset) -> String {
    row.parsed_schedule().map_or_else(
        |_| row.schedule.clone(),
        |schedule| schedule.human_readable_at(zone),
    )
}

/// When the row runs next, in words.
///
/// A paused run says it is paused and when it *would* run: the scheduler skips
/// it, so "next" would claim a run that does not happen. A live run names the
/// instant and how far away it is, counting an instant already in the past as
/// overdue rather than as a negative wait. The instant is written at `zone`; the
/// wait is the same in every zone.
///
/// # Arguments
///
/// * `row` - the stored event.
/// * `now` - the instant the wait is measured from.
/// * `zone` - the offset the instant is written at.
///
/// # Returns
///
/// The line, e.g. `next 2026-01-02 10:00 +01:00 (in 5h30m)` or
/// `paused - would run 2026-01-02 10:00 +01:00`.
#[must_use]
pub fn due_summary(row: &AppJob, now: DateTime<Utc>, zone: FixedOffset) -> String {
    if !row.enabled {
        return format!("paused - would run {}", display_instant(row.next_due, zone));
    }
    format!("next {}", due_in_words(row.next_due, now, zone))
}

/// When `job` runs next, in words, for a line that is labelled so.
///
/// # Arguments
///
/// * `job` - the job as listed.
/// * `now` - the instant the wait is measured from.
/// * `zone` - the offset the instant is written at.
///
/// # Returns
///
/// The time and the wait, [`due_summary`] for a paused job of the app,
/// [`NO_NEXT_RUN`] for a job of the config whose schedule will not
/// start it, or `None` for one that a webhook starts.
#[must_use]
pub fn next_run_summary(job: &ListedJob, now: DateTime<Utc>, zone: FixedOffset) -> Option<String> {
    let definition = match &job.definition {
        JobDefinition::App(row) if row.enabled => {
            return Some(due_in_words(row.next_due, now, zone));
        }
        JobDefinition::App(row) => return Some(due_summary(row, now, zone)),
        JobDefinition::Config(definition) => definition,
    };
    match definition.trigger {
        JobTrigger::Webhook => None,
        JobTrigger::Schedule { .. } => Some(job.upcoming().map_or_else(
            || NO_NEXT_RUN.to_string(),
            |due| due_in_words(due, now, zone),
        )),
    }
}

/// The instant `due` at `zone` and how far it is from `now`, e.g.
/// `2026-01-02 10:00 +01:00 (in 5h30m)` or `... (overdue 5m)`.
pub(crate) fn due_in_words(due: DateTime<Utc>, now: DateTime<Utc>, zone: FixedOffset) -> String {
    let stamp = display_instant(due, zone);
    let wait = (due - now).num_seconds();
    if due > now {
        format!("{stamp} (in {})", compact_duration(wait))
    } else {
        format!("{stamp} (overdue {})", compact_duration(-wait))
    }
}

/// The schedule of `job` in full words, for a line that is labelled so.
///
/// `/scheduled` shows the short form instead ([`ListedJob::starts_on`]). Both
/// take the schedule from [`ListedJob::start`].
///
/// # Arguments
///
/// * `job` - the job as listed.
/// * `zone` - the offset a start time is written at.
///
/// # Returns
///
/// For example `every 2 weeks`, `every day, starting 2026-01-02 10:00 +01:00`,
/// `once, at 2026-01-02 10:00 +01:00` or `none, runs on webhook <path>`. A
/// schedule that cannot be read is returned as typed, and so is one of the config
/// that starts at a clock time, such as `from 5pm every 1d`.
#[must_use]
pub fn schedule_in_words(job: &ListedJob, zone: FixedOffset) -> String {
    let typed = match &job.definition {
        JobDefinition::App(row) => row.schedule.as_str(),
        JobDefinition::Config(definition) => match &definition.trigger {
            JobTrigger::Schedule { schedule } => schedule,
            JobTrigger::Webhook => "",
        },
    };
    match job.start() {
        JobStart::Webhook(path) => format!("none, runs on webhook {path}"),
        // Its stored time is that of the next run, not what was asked for.
        JobStart::ClockTime { typed, .. } => typed.to_string(),
        JobStart::AsTyped(text) => text.to_string(),
        JobStart::Schedule(schedule) => {
            describe(&schedule, zone).unwrap_or_else(|| typed.to_string())
        }
    }
}

/// `schedule` in full words, or `None` when it lacks a part that its form needs,
/// which a changed database can cause.
fn describe(schedule: &Schedule, zone: FixedOffset) -> Option<String> {
    let start = schedule.start_at.map(|at| display_instant(at, zone));
    let every = schedule.positive_duration_secs().map(interval_in_words);
    match schedule.form {
        ScheduleForm::OneShot => Some(format!("once, at {}", start?)),
        ScheduleForm::RepeatFrom => Some(format!("{}, starting {}", every?, start?)),
        ScheduleForm::RepeatNow => every,
    }
}

/// `every` and the length `secs`, e.g. `every day` or `every 1 day 12 hours`.
///
/// Months and weeks are used only for a whole number of them: `10 days` says
/// more than `1 week 3 days`.
fn interval_in_words(secs: i64) -> String {
    const DAY: i64 = 86_400;
    const WHOLE: [(&str, i64); 2] = [("month", 30 * DAY), ("week", 7 * DAY)];
    const PARTS: [(&str, i64); 4] = [("day", DAY), ("hour", 3_600), ("minute", 60), ("second", 1)];

    let mut parts = Vec::new();
    if let Some((unit, length)) = WHOLE.into_iter().find(|(_, length)| secs % length == 0) {
        parts.push((secs / length, unit));
    } else {
        let mut rest = secs;
        for (unit, length) in PARTS {
            if rest >= length {
                parts.push((rest / length, unit));
                rest %= length;
            }
        }
    }
    if let [(1, unit)] = parts.as_slice() {
        return format!("every {unit}");
    }
    let parts: Vec<String> = parts
        .into_iter()
        .map(|(count, unit)| format!("{count} {unit}{}", if count == 1 { "" } else { "s" }))
        .collect();
    format!("every {}", parts.join(" "))
}

/// When a job last ran, in words.
///
/// # Arguments
///
/// * `last_run` - when its newest run started ([`ListedJob::last_run`]).
/// * `zone` - the offset the instant is written at.
///
/// # Returns
///
/// The instant, or [`NEVER_RUN`] for a job without a run.
#[must_use]
pub fn last_run_summary(last_run: Option<DateTime<Utc>>, zone: FixedOffset) -> String {
    last_run.map_or_else(|| NEVER_RUN.to_string(), |at| display_instant(at, zone))
}

/// The zone a card's instants are written in: the machine's own, as it applies
/// at the run's next due time.
///
/// Taken per card rather than once for the window so a run across a
/// daylight-saving change reads at the wall clock it will actually fire at, and
/// taken from the next-due instant rather than from "now" so a card's schedule,
/// its next run and its last run are written in one zone.
///
/// # Arguments
///
/// * `row` - the stored event.
///
/// # Returns
///
/// The offset the card is drawn at.
#[must_use]
pub fn card_zone(row: &AppJob) -> FixedOffset {
    local_zone(row.next_due)
}

/// The machine's own offset at `at`.
///
/// # Arguments
///
/// * `at` - the instant whose offset is wanted.
///
/// # Returns
///
/// The offset the reader's clock is at then, e.g. `+01:00`.
#[must_use]
pub fn local_zone(at: DateTime<Utc>) -> FixedOffset {
    *at.with_timezone(&Local).offset()
}

/// What a run's runs do with the session they share, in words.
///
/// A schedule keeps one session (titled with the event id), so the option is
/// what that session's history means from one run to the next. It is written on
/// the run's own card and named in `/scheduled detail`, because it changes what a run
/// is handed: a fresh history, or the transcript of the run before it.
///
/// # Arguments
///
/// * `reset_session` - the event's stored option.
///
/// # Returns
///
/// [`RESET_SESSION`] when each run restarts the session, [`KEEP_SESSION`] when
/// it continues the one its last run left.
#[must_use]
pub fn session_behaviour(reset_session: bool) -> &'static str {
    if reset_session {
        RESET_SESSION
    } else {
        KEEP_SESSION
    }
}

/// [`session_behaviour`] for a stored event.
///
/// # Arguments
///
/// * `row` - the stored event.
///
/// # Returns
///
/// [`RESET_SESSION`] or [`KEEP_SESSION`].
#[must_use]
pub fn session_summary(row: &AppJob) -> &'static str {
    session_behaviour(row.reset_session)
}

/// The prompt as one card line: whitespace runs collapsed, and cut at
/// [`PROMPT_PREVIEW_CHARS`] with `...` when it is longer.
///
/// A scheduled prompt is often several lines and always the longest field of
/// the card, so it is drawn as a preview: the card says what will be sent
/// without the pane growing to the prompt's own height.
///
/// # Arguments
///
/// * `prompt` - the stored prompt.
///
/// # Returns
///
/// The single-line preview.
#[must_use]
pub fn prompt_summary(prompt: &str) -> String {
    let collapsed = prompt.split_whitespace().collect::<Vec<_>>().join(" ");
    if collapsed.chars().count() <= PROMPT_PREVIEW_CHARS {
        return collapsed;
    }
    let cut: String = collapsed.chars().take(PROMPT_PREVIEW_CHARS).collect();
    format!("{}...", cut.trim_end())
}

/// A stored instant as it reads at `zone`, e.g. `2026-01-02 10:00 +01:00`.
pub(crate) fn display_instant(at: DateTime<Utc>, zone: FixedOffset) -> String {
    at.with_timezone(&zone)
        .format("%Y-%m-%d %H:%M %:z")
        .to_string()
}

/// The start time `text` names, written so the zone it means is explicit.
///
/// A start time that names no zone is the reader's own clock: `2026-01-02
/// 09:00` and `2026-01-02T09:00:00` both mean nine in the morning where they
/// are, and are written back as that wall-clock time with the local offset
/// attached (`2026-01-02T09:00:00+01:00`) so the grammar reads the instant the
/// person meant instead of assuming UTC. Anything else is returned as typed:
///
/// - a time that names its own offset (`...Z`, `...+05:00`) is already explicit;
/// - a natural-language time (`09:00`, `5pm tomorrow`) is the grammar's own and
///   it resolves those against the local zone itself;
/// - text that is not a time at all is left for [`schedule_problem`] to refuse,
///   in the grammar's words.
///
/// A wall clock the machine's zone has no instance of - the hour a
/// daylight-saving change skips, e.g. `2027-03-14 02:30` in a zone that moves
/// its clock forward then - is *refused* rather than moved to the nearest
/// instant that does exist: a run the person did not ask for is worse than being
/// told the time is not there. The refusal is
/// [`nonexistent_start_message`]'s line, naming the text they typed.
///
/// # Arguments
///
/// * `text` - the start time as typed.
///
/// # Returns
///
/// The start time as the schedule expression should carry it, or the refusal to
/// show the person who typed it.
///
/// # Errors
///
/// [`nonexistent_start_message`] for a wall-clock time this machine's zone skips
/// over a daylight-saving change.
///
/// # Examples
///
/// ```
/// # use codemason_app_core::scheduled_panel::local_start;
/// // An explicit offset is carried through untouched.
/// assert_eq!(local_start("2026-01-02T09:00:00Z"), Ok("2026-01-02T09:00:00Z".to_string()));
/// // Text that is not a time is left for the grammar to refuse.
/// assert_eq!(local_start(""), Ok(String::new()));
/// ```
#[must_use]
pub fn local_start(text: &str) -> Result<String, String> {
    let text = text.trim();
    if text.is_empty() || DateTime::parse_from_rfc3339(text).is_ok() {
        return Ok(text.to_string());
    }
    for format in NAIVE_START_FORMATS {
        if let Ok(naive) = NaiveDateTime::parse_from_str(text, format) {
            // The same wall-clock time in the machine's own zone, with its
            // offset made explicit. A time the zone skips (the hour a
            // daylight-saving change removes) has no instant to be written as,
            // so it is refused in words rather than moved to a neighbouring
            // instant the person never asked for.
            return match Local.from_local_datetime(&naive) {
                LocalResult::Single(at) | LocalResult::Ambiguous(at, _) => Ok(at.to_rfc3339()),
                LocalResult::None => Err(nonexistent_start_message(text)),
            };
        }
    }
    Ok(text.to_string())
}

/// The wall-clock spellings [`local_start`] reads as local time.
///
/// The date and time may be separated by `T` or a space, and the seconds may be
/// left off - the two shapes a person types and the shape the grammar's own
/// naive timestamp takes.
const NAIVE_START_FORMATS: [&str; 4] = [
    "%Y-%m-%dT%H:%M:%S",
    "%Y-%m-%dT%H:%M",
    "%Y-%m-%d %H:%M:%S",
    "%Y-%m-%d %H:%M",
];

/// A duration in seconds as up to two units, e.g. `45s`, `5h30m`, `3d4h`.
///
/// The dialog and `/scheduled list` both describe a wait through it, so the two
/// surfaces say the same wait the same way rather than in two vocabularies.
///
/// # Arguments
///
/// * `secs` - the duration in seconds.
///
/// # Returns
///
/// The compact form: `12m`, `5h30m`, `3d4h`, `45s` or `1w2d` (`0s` for zero).
#[must_use]
pub fn compact_duration(secs: i64) -> String {
    const SECS_PER_MIN: i64 = 60;
    const SECS_PER_HOUR: i64 = 3_600;
    const SECS_PER_DAY: i64 = 86_400;
    const SECS_PER_WEEK: i64 = 604_800;

    let weeks = secs / SECS_PER_WEEK;
    let rem = secs % SECS_PER_WEEK;
    let days = rem / SECS_PER_DAY;
    let rem = rem % SECS_PER_DAY;
    let hours = rem / SECS_PER_HOUR;
    let rem = rem % SECS_PER_HOUR;
    let mins = rem / SECS_PER_MIN;
    let seconds = rem % SECS_PER_MIN;

    // Build up to two significant units.
    let parts: [(&str, i64); 5] = [
        ("w", weeks),
        ("d", days),
        ("h", hours),
        ("m", mins),
        ("s", seconds),
    ];
    let mut result: Vec<String> = Vec::new();
    for (label, val) in &parts {
        if *val > 0 {
            result.push(format!("{val}{label}"));
        }
        if result.len() == 2 {
            break;
        }
    }
    if result.is_empty() {
        "0s".to_string()
    } else {
        result.join("")
    }
}

/// The line [`ScheduleDraft::problem`] returns while a repeating draft has no
/// interval.
pub const INTERVAL_REQUIRED: &str = "An interval is required.";

/// The line [`ScheduleDraft::problem`] returns while a draft that starts at a
/// time has none.
pub const START_REQUIRED: &str = "A start time is required.";

/// The refusal [`local_start`] returns for a wall clock this machine's zone
/// never shows.
///
/// A daylight-saving change moves the clock forward, and the hour it moves over
/// does not exist that day: `2027-03-14 02:30` in a zone that moves at 02:00 has
/// no instant to schedule. The message names the text as typed, so it is the one
/// place the wording lives - the dialog and the tests both read it from
/// here.
///
/// # Arguments
///
/// * `text` - the wall-clock time as the person typed it.
///
/// # Returns
///
/// The line to show them, naming their text and the two ways forward.
#[must_use]
pub fn nonexistent_start_message(text: &str) -> String {
    format!(
        "{text} does not exist in this machine's time zone: a daylight-saving change skips that \
         wall clock. Give another time, or one with an explicit offset such as \
         2027-03-14T02:30:00+01:00."
    )
}

/// Which of the schedule grammar's three forms a [`ScheduleDraft`] writes.
///
/// The three are `codemason_types::ScheduleForm`'s forms as a person sees them: a
/// form's reader picks the shape first and fills in the parts it has, instead of
/// learning the keyword grammar's spelling.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Default)]
pub enum ScheduleKind {
    /// `every <duration>` - repeats from now (`ScheduleForm::RepeatNow`).
    #[default]
    Every,
    /// `at <timestamp>` - runs once (`ScheduleForm::OneShot`).
    At,
    /// `from <timestamp> every <duration>` - repeats from a start time
    /// (`ScheduleForm::RepeatFrom`).
    From,
}

impl ScheduleKind {
    /// Every kind, in the order the form offers them.
    pub const ALL: [Self; 3] = [Self::Every, Self::At, Self::From];

    /// The kind's label in the form.
    #[must_use]
    pub const fn label(self) -> &'static str {
        match self {
            Self::Every => "Repeat every",
            Self::At => "Once, at a time",
            Self::From => "Repeat from a start",
        }
    }

    /// The grammar keyword the kind's expression opens with.
    #[must_use]
    pub const fn keyword(self) -> &'static str {
        match self {
            Self::Every => "every",
            Self::At => "at",
            Self::From => "from",
        }
    }

    /// Whether the kind takes an interval.
    #[must_use]
    pub const fn repeats(self) -> bool {
        matches!(self, Self::Every | Self::From)
    }

    /// Whether the kind takes a start time.
    #[must_use]
    pub const fn needs_start(self) -> bool {
        matches!(self, Self::At | Self::From)
    }
}

/// A repeat interval's unit: the duration units the grammar accepts.
///
/// One entry per unit, carrying the grammar's canonical spelling
/// ([`DurationUnit::token`]) and the label the form offers
/// ([`DurationUnit::label`]), so the two cannot drift apart.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Default)]
pub enum DurationUnit {
    /// Minutes, `m`.
    #[default]
    Minutes,
    /// Hours, `h`.
    Hours,
    /// Days, `d`.
    Days,
    /// Weeks, `w`.
    Weeks,
    /// Months, `mo` (the parser's 30-day approximation).
    Months,
}

impl DurationUnit {
    /// Every unit, in the order the form offers them.
    pub const ALL: [Self; 5] = [
        Self::Minutes,
        Self::Hours,
        Self::Days,
        Self::Weeks,
        Self::Months,
    ];

    /// The unit's grammar token, e.g. `m`.
    #[must_use]
    pub const fn token(self) -> &'static str {
        match self {
            Self::Minutes => "m",
            Self::Hours => "h",
            Self::Days => "d",
            Self::Weeks => "w",
            Self::Months => "mo",
        }
    }

    /// The unit's label in the form, e.g. `Minutes`.
    #[must_use]
    pub const fn label(self) -> &'static str {
        match self {
            Self::Minutes => "Minutes",
            Self::Hours => "Hours",
            Self::Days => "Days",
            Self::Weeks => "Weeks",
            Self::Months => "Months",
        }
    }
}

/// A schedule being built from the form's parts rather than typed as an
/// expression.
///
/// It is the same schedule a typed expression describes: [`Self::expression`]
/// writes the exact text the grammar accepts, so the form hands `/scheduled add` (and
/// the `schedule_raw` column) the command's own spelling, and
/// [`Self::problem`] judges it with [`schedule_problem`] - one parser, so the
/// form cannot accept a schedule the command refuses.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct ScheduleDraft {
    /// Which of the three forms is being filled in.
    pub kind: ScheduleKind,
    /// The interval's number, as typed.
    pub amount: String,
    /// The interval's unit.
    pub unit: DurationUnit,
    /// The start or single-run time, as typed.
    pub start: String,
}

impl ScheduleDraft {
    /// The schedule expression the draft describes, e.g. `every 30m`.
    ///
    /// The parts that do not apply to the draft's kind are left out, so a draft
    /// that has not been filled in still writes a well-formed expression and
    /// [`Self::problem`] (not the parser) is what reports the missing part.
    ///
    /// A start time that names no zone goes through [`local_start`], so the
    /// expression names the local instant it means and the stored row is that
    /// instant in UTC. A wall clock this machine's zone skips is written as it
    /// was typed, so the expression stays well formed and [`Self::problem`] is
    /// what refuses it ([`nonexistent_start_message`]'s line).
    #[must_use]
    pub fn expression(&self) -> String {
        let amount = self.amount.trim();
        let interval = format!("{amount}{}", self.unit.token());
        let start = match local_start(&self.start) {
            Ok(start) => start,
            Err(_refusal) => self.start.trim().to_string(),
        };
        match self.kind {
            ScheduleKind::Every => format!("every {interval}"),
            ScheduleKind::At => format!("at {start}"),
            ScheduleKind::From => format!("from {start} every {interval}"),
        }
    }

    /// Why the draft cannot be scheduled, or `None` when it can.
    ///
    /// A part the kind needs but does not have is reported in the form's own
    /// words ([`INTERVAL_REQUIRED`], [`START_REQUIRED`]); a start time the local
    /// zone skips is refused in [`nonexistent_start_message`]'s words, ahead of
    /// the grammar, so the field is marked and Start stays refused instead of the
    /// run being scheduled for an instant nobody asked for; anything else is the
    /// grammar's own message for [`Self::expression`].
    ///
    /// # Arguments
    ///
    /// * `now` - the instant the expression is parsed against.
    ///
    /// # Returns
    ///
    /// The reason, or `None` when the draft makes a schedule.
    #[must_use]
    pub fn problem(&self, now: DateTime<Utc>) -> Option<String> {
        if self.kind.repeats() && self.amount.trim().is_empty() {
            return Some(INTERVAL_REQUIRED.to_string());
        }
        if self.kind.needs_start() && self.start.trim().is_empty() {
            return Some(START_REQUIRED.to_string());
        }
        if self.kind.needs_start()
            && let Err(refusal) = local_start(&self.start)
        {
            return Some(refusal);
        }
        schedule_problem(&self.expression(), now)
    }
}

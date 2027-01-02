//! The Agent tab's **Scheduled** dialog: every scheduled job, its history, and
//! adding, pausing, running and deleting one.
//!
//! The last entry of the ribbon's Agent tab opens it ([`open`]). It is a modal,
//! not a dock pane, because it manages the jobs rather than showing a live part
//! of the session.
//!
//! It shows one card for each job of the app and of the config, of all projects
//! ([`App::scheduled_jobs`]), as `/scheduled list` does. Both kinds have:
//!
//! - **Run now** - asks first ([`RUN_QUESTION`]), because it starts an agent
//!   at once and costs tokens; the answer runs the job once without moving its
//!   schedule ([`App::scheduled_run_now`]);
//! - **History** - the newest runs of the job in a table, a view of its own.
//!
//! A job of the config is changed only in its file, which its card names. The
//! card of a job of the app also has:
//!
//! - **Pause** / **Resume** ([`App::scheduled_set_enabled`]), which act
//!   at once: they are reversible, and the card they change is on screen;
//! - **Restart the session before each run** ([`SESSION_LABEL`],
//!   [`App::scheduled_set_reset_session`]), at once too: it takes effect at the
//!   next run and deletes nothing now. A job that runs a workflow keeps no
//!   session, so its card does not have this;
//! - **Delete** - asks first ([`DELETE_QUESTION`]), because it removes the job
//!   and its prompt for good ([`App::scheduled_delete`]).
//!
//! **New job** opens the form for a job of the open project: its name, the
//! agent, the schedule in the three forms of its grammar, the prompt and the
//! session option. What has a fixed set of values is chosen, not typed, and the
//! parts are composed into the expression that `/scheduled add` takes
//! ([`ScheduleDraft::expression`](codemason_app_core::scheduled_panel::ScheduleDraft::expression)).
//! Create stays disabled until every field would be accepted, and
//! [`App::scheduled_add`] applies the rules again.
//!
//! The job can run a workflow in place of an agent ([`super::scheduled_workflow`]). Its
//! file is read once more before the job is stored, in the background: the shell
//! gives the check to [`await_check`], and [`settle_check`] ends it in a later frame.
//! Leaving the form drops it.
//!
//! In the history, **Show run** opens the workflow run of a row
//! ([`App::request_run_reveal`]). The dialog closes first, because no run is shown
//! while one is open.
//!
//! Two jobs may have one id, one in the app and one in the config. So every
//! request and view names its job by [`ListedJob::key`].
//!
//! Stored times are UTC. The cards write them on the reader's own clock, and a
//! start time that names no zone is read on it
//! ([`local_start`](codemason_app_core::scheduled_panel::local_start)).
//!
//! The dialog's own state is in egui memory, not in the App: no other frontend
//! draws this dialog. The shell answers each request and then calls [`reload`].
//! While the dialog is open it also reads the jobs again once a second
//! (`COUNTER_TICK`), so the waits count down and a run that the engine started
//! shows up. When the job of the open view is gone by then, the dialog says so
//! and returns to the cards.
//!
//! The headline's close ("X") button, `Esc` and a click outside are one action:
//! leave the view that is showing. Only the cards themselves close the dialog,
//! so a stray click cannot drop a half-typed form.
//!
//! Dependencies: `egui`, `codemason-app-core` (the backend and the rules) and
//! this crate's Material components and palette.

use std::collections::BTreeMap;
use std::path::Path;
use std::time::{Duration, Instant};

use chrono::FixedOffset;
use codemason_agent::scheduled::handler::RESEARCH_AGENT;
use codemason_agent::scheduled::{JobDefinition, ListedJob, NameError};
use codemason_app_core::app::App;
use codemason_app_core::app::research_schedule::parse_research_job_prompt;
use codemason_app_core::app::scheduled::same_folder;
use codemason_app_core::app::scheduled_workflow::{WorkflowJobCheck, WorkflowJobRefusal};
use codemason_app_core::scheduled_panel::{
    DurationUnit, MAX_ID_LEN, ScheduleDraft, ScheduleKind, last_run_summary, next_run_summary,
    prompt_summary, schedule_in_words, valid_job_id,
};
use codemason_app_core::scheduled_tables::{RUN_COLUMNS, empty_log, run_cells, work, zone_of};
use codemason_types::{JobSource, ScheduledRun};
use egui::{Align, Id, Response, RichText};

use crate::dialogs::job_notice::{SHOW_RUN, is_key_held};
use crate::dialogs::research_create::scrolled;
use crate::dialogs::research_review::GRACE_SECS;
use crate::dialogs::scheduled_workflow::{self, FormKeys, WorkflowForm};
use crate::dialogs::{Headline, material_modal_closable, material_modal_framed};
use crate::material::badge::{BadgeTone, badge};
use crate::material::button::{ButtonKind, button};
use crate::material::card::{CardKind, card_frame};
use crate::material::checkbox::checkbox_row;
use crate::material::dialog::{dialog_actions, dialog_body, dialog_error, dialog_error_bounded};
use crate::material::radio::radio_group;
use crate::material::select::{select, select_sized};
use crate::material::table::{
    HEADER_HEIGHT, TableColumn, column_widths, follow_focus, table_header, table_row, table_rows,
};
use crate::material::text_field::{self, outlined_text_field, outlined_text_field_with_id};
use crate::metrics::{space, text_size};
use crate::palette::{Palette, rgb};

/// Title of the dialog, also its accessible name.
pub const SCHEDULED_TITLE: &str = "Scheduled";

/// Shown while nothing is scheduled.
pub const EMPTY_TEXT: &str = "No scheduled jobs";

/// The line under [`EMPTY_TEXT`]: where the jobs are made that the form cannot.
pub const EMPTY_HINT: &str = "Jobs with webhooks or notifications are set up in the config.";

/// The button that opens the form for a new job.
pub const NEW_JOB: &str = "New job";

/// The accessible name (and hover text) of the dialog's close ("X") button.
pub const CLOSE: &str = "Close";

/// The button that pauses a job of the app.
pub const PAUSE: &str = "Pause";

/// The button that resumes a paused job. The ribbon has one of this name too,
/// but the dialog is modal.
pub const RESUME: &str = "Resume";

/// The button that asks to run a job now.
pub const RUN_NOW: &str = "Run now";

/// The button that shows the newest runs of a job.
pub const HISTORY: &str = "History";

/// The button that asks to delete a job of the app.
pub const DELETE: &str = "Delete";

/// The button that leaves the form or the history for the cards.
pub const BACK: &str = "Back";

/// The button that creates the job the form describes.
pub const CREATE: &str = "Create job";

/// The button that answers a confirmation with "no".
pub const CANCEL: &str = "Cancel";

/// Label of the job name field, also its accessible name.
pub const NAME_LABEL: &str = "Name";

/// Label of the agent field, also its accessible name.
pub const AGENT_LABEL: &str = "Agent";

/// Label of the schedule's radio group, also its accessible name.
pub const SCHEDULE_LABEL: &str = "Schedule";

/// Label of the interval field, also its accessible name.
pub const INTERVAL_LABEL: &str = "Interval";

/// Label of the interval unit's select, also its accessible name.
pub const UNIT_LABEL: &str = "Unit";

/// Label of the start-time field, also its accessible name.
pub const START_LABEL: &str = "Start time";

/// Label of the prompt field, also its accessible name.
pub const PROMPT_LABEL: &str = "Prompt";

/// Label of the session option's checkbox, also its accessible name.
///
/// A job of the app keeps one session, so the option is what that session's
/// history means from one run to the next: each run starts from an empty
/// transcript, or continues the conversation the run before it left. The box is
/// on both the form (where the choice is made) and every card (where it can be
/// changed on a stored job without deleting and recreating it).
pub const SESSION_LABEL: &str = "Restart the session before each run";

/// The line under [`SESSION_LABEL`] when the box is ticked.
pub const SESSION_RESET_HINT: &str = "Each run starts from an empty transcript.";

/// The line under [`SESSION_LABEL`] when the box is clear.
pub const SESSION_KEEP_HINT: &str = "Each run continues the history its last run left.";

/// The supporting line [`SESSION_LABEL`] carries for `reset_session`.
const fn session_hint(reset_session: bool) -> &'static str {
    if reset_session {
        SESSION_RESET_HINT
    } else {
        SESSION_KEEP_HINT
    }
}

/// The heading over the schedule's controls.
///
/// It is not [`SCHEDULE_LABEL`]: that string names the radio group, and a
/// visible label carrying the same words would give the window two nodes with
/// one name.
pub const SCHEDULE_HEADING: &str = "When it runs";

/// Supporting text under the name field.
const NAME_HINT: &str = "The job's name: letters, digits, - _ or .";

/// Supporting text under the interval field: a number, then the unit beside it.
const INTERVAL_HINT: &str = "How many units between runs, e.g. 30";

/// Supporting text under the start-time field.
///
/// The grammar's timestamp forms, with the shortest example of each that a
/// person can type: a full timestamp, then a natural-language time resolved to
/// its next occurrence. A time that names no zone is the reader's own clock -
/// [`local_start`](codemason_app_core::scheduled_panel::local_start) is what makes
/// that explicit - so the hint says so rather than leaving it to be guessed.
const START_HINT: &str =
    "2026-01-02T09:00:00, 09:00, or 5pm tomorrow - no zone means your local time";

/// Supporting text under the prompt field.
const PROMPT_HINT: &str = "What the agent is asked to do";

/// The agent a new job starts with: the built-in agent `/scheduled add`
/// examples use, so the field is never blank for the common case.
pub const DEFAULT_AGENT: &str = "general";

/// The question the delete confirmation asks.
pub const DELETE_QUESTION: &str = "Delete this scheduled job?";

/// The question the run-now confirmation asks.
pub const RUN_QUESTION: &str = "Run this now?";

/// The end of the line under [`RUN_QUESTION`], after the job's id and source:
/// what a manual run does to the schedule.
const RUN_DETAIL: &str = "starts once, now. Its schedule is unchanged.";

/// The badge on a research schedule's card.
pub const RESEARCH_BADGE: &str = "Research";

/// The badge on the card of a job that has a run now.
const RUNNING_BADGE: &str = "running";

/// The badge on the card of a job whose run waits for a person.
const WAITING_BADGE: &str = "waiting for approval";

/// The badge of a job whose run waits for the answers to a form.
const ANSWER_BADGE: &str = "waiting for an answer";

/// A research schedule card's action that opens the item's report.
pub const OPEN_REPORT: &str = "Open report";

/// The keyboard hint of the list view.
const LIST_HINT: &str = "Esc close";

/// The keyboard hint of the form.
const FORM_HINT: &str = "Enter create  Esc back";

/// The keyboard hint of the form while one of its lists has the keyboard.
const FORM_LIST_HINT: &str = "Enter open the list  Esc back";

/// The keyboard hint of the history.
const HISTORY_HINT: &str = "Esc back";

/// The keyboard hint of a confirmation.
const CONFIRM_HINT: &str = "Enter confirm  Esc cancel";

/// The id of the dialog, whichever view it shows.
const MODAL: &str = "codemason_scheduled_modal";

/// Width of the dialog, in points.
const WIDTH: f32 = 720.0;

/// Width of the interval field's unit select, in points.
const UNIT_WIDTH: f32 = 180.0;

/// Narrowest the interval field is drawn, in points, however long the unit
/// beside it is.
const MIN_INTERVAL: f32 = 120.0;

/// Height the card list may take, as a share of the window, so the action row
/// under it stays on screen however many jobs there are.
const LIST_SHARE: f32 = 0.6;

/// Floor under the card list's height, in points: a few cards stay readable on
/// a short window.
const LIST_MIN_HEIGHT: f32 = 160.0;

/// Ceiling over the card list's height, in points.
const LIST_MAX_HEIGHT: f32 = 460.0;

/// How many runs the history shows.
const HISTORY_SHOWN: usize = 50;

/// The columns of the history: those of `/scheduled log` without the job and
/// its source, which the heading names. Their floors fit the smallest window.
const HISTORY_COLUMNS: [TableColumn<'static>; 5] = {
    let [started, _, _, trigger, outcome, backend, reason] = RUN_COLUMNS;
    [
        column(started, 0.0, 156.0),
        column(trigger, 0.0, 64.0),
        column(outcome, 0.0, 72.0),
        column(backend, 0.5, 72.0),
        column(reason, 4.0, 100.0),
    ]
};

/// The place of **Show run** in [`WORKFLOW_HISTORY_COLUMNS`]: beside the outcome, where
/// a window of 640 points still shows it.
const SHOW_RUN_COLUMN: usize = 3;

/// [`HISTORY_COLUMNS`] with one for **Show run**, and room for [`WAITING_BADGE`] as the
/// outcome.
const WORKFLOW_HISTORY_COLUMNS: [TableColumn<'static>; HISTORY_COLUMNS.len() + 1] = {
    let [started, trigger, outcome, backend, reason] = HISTORY_COLUMNS;
    [
        column(started.label, 0.0, 132.0),
        column(trigger.label, 0.0, 52.0),
        column(outcome.label, 0.0, 104.0),
        column("", 0.0, 88.0),
        column(backend.label, 0.5, 48.0),
        reason,
    ]
};

const fn column(label: &'static str, share: f32, min_width: f32) -> TableColumn<'static> {
    TableColumn {
        label,
        share,
        min_width,
        sortable: false,
    }
}

/// Room the dialog's chrome (headline, message, action row, hint) takes, in
/// points, which the card list must leave free.
const CHROME: f32 = 260.0;

/// Height of a card's first line, in points: a line of text or a badge.
const TITLE_HEIGHT: f32 = 20.0;

/// Room for the schedule over the table of the history, in points.
const SCHEDULE_HEIGHT: f32 = 24.0;

/// How often the dialog wakes the window while it is open.
///
/// Every card's wait is counted at the instant it is drawn ("in 3m 20s",
/// "overdue 12s"), so without a wake of its own the dialog only redraws when
/// the pointer moves over it or a click lands, and the counters read as frozen
/// while a schedule fires behind them. One second is the granularity the wait
/// is written at, so the line ticks on the same beat it counts in.
const COUNTER_TICK: Duration = Duration::from_secs(1);

/// Slack between the wake and the re-read of the rows.
///
/// The wake egui schedules for a deadline can arrive a hair before it, and a
/// read skipped on that frame would leave every card a whole second behind, so
/// the read is allowed to land this much early.
const REFRESH_SLACK: Duration = Duration::from_millis(50);

/// What the dialog asks the shell to do, as values rather than command text.
///
/// The dialog itself changes nothing: the shell runs the request through the
/// same `App` method the `/scheduled` command reaches and then calls [`reload`], so
/// one frame's click is one backend call and the cards that follow are the
/// stored rows.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ScheduledRequest {
    /// Create the job the form describes.
    Add {
        /// The job's id.
        id: String,
        /// The agent to run.
        agent: String,
        /// The schedule expression.
        schedule: String,
        /// The initial prompt.
        prompt: String,
        /// Whether each run restarts the job's own session.
        reset_session: bool,
    },
    /// Read and check the workflow of the job the form describes, and then create it
    /// ([`await_check`]).
    AddWorkflow {
        /// The job's id.
        id: String,
        /// The name of the workflow.
        workflow: String,
        /// The values of its inputs, without those that keep their default.
        inputs: BTreeMap<String, String>,
        /// The schedule expression.
        schedule: String,
    },
    /// Read which workflows a new job could run.
    ReadWorkflows,
    /// Pause (`false`) or resume (`true`) a job.
    SetEnabled {
        /// The job, as [`ListedJob::key`] names it.
        key: String,
        /// Whether it should run.
        enabled: bool,
    },
    /// Choose whether a job restarts its own session before each run.
    SetResetSession {
        /// The job, as [`ListedJob::key`] names it.
        key: String,
        /// `true` to restart the session each run, `false` to continue it.
        reset_session: bool,
    },
    /// Run the job with this [`ListedJob::key`] now, once.
    Run(String),
    /// Delete the job with this [`ListedJob::key`].
    Delete(String),
    /// Open the report of the research item a research schedule updates
    /// (gap G3). The dialog closes so the viewer is in front.
    OpenReport(String),
    /// Show the workflow run with this id. The dialog has closed.
    OpenRun(String),
}

/// Which view of the dialog is up.
///
/// One view at a time inside one modal: a confirmation is the same dialog with
/// its body swapped, so two modals never stack and the backdrop cannot be
/// clicked through to the list underneath. A job is named by its
/// [`ListedJob::key`].
#[derive(Debug, Clone, Default, PartialEq, Eq)]
enum View {
    /// The cards.
    #[default]
    List,
    /// The form for a new job.
    Create,
    /// "Delete this scheduled job?" for this job.
    ConfirmDelete(String),
    /// "Run this now?" for this job.
    ConfirmRun(String),
    /// The newest runs of this job.
    History(String),
}

impl View {
    /// The job the view is about, if it is about one.
    fn job(&self) -> Option<&str> {
        match self {
            Self::List | Self::Create => None,
            Self::ConfirmDelete(key) | Self::ConfirmRun(key) | Self::History(key) => Some(key),
        }
    }
}

/// The id in the [`ListedJob::key`] `key`.
fn id_of(key: &str) -> &str {
    key.split_once(':').map_or(key, |(_source, id)| id)
}

/// The fields of the form for a new job.
#[derive(Debug, Clone)]
struct Form {
    /// The job's name.
    name: String,
    /// The workflow to run in place of an agent.
    workflow: WorkflowForm,
    /// The agent to run.
    agent: String,
    /// The schedule, as the parts the form fills in.
    schedule: ScheduleDraft,
    /// The initial prompt.
    prompt: String,
    /// Whether each run restarts the job's own session from an empty history.
    reset_session: bool,
}

impl Default for Form {
    fn default() -> Self {
        Self {
            name: String::new(),
            workflow: WorkflowForm::default(),
            agent: DEFAULT_AGENT.to_string(),
            schedule: ScheduleDraft::default(),
            prompt: String::new(),
            reset_session: true,
        }
    }
}

impl Form {
    /// The trimmed values to create a job from, or `None` while the form holds
    /// something `/scheduled add` would refuse, such as a name that `cards` has
    /// already.
    fn draft(&self, cards: &[Card], app: &App) -> Option<ScheduledRequest> {
        let id = self.name.trim();
        if self.workflow.is_on {
            if self.missing(cards, app).is_some() {
                return None;
            }
            let (workflow, inputs) = self.workflow.values(app)?;
            return Some(ScheduledRequest::AddWorkflow {
                id: id.to_string(),
                workflow,
                inputs,
                schedule: self.schedule.expression(),
            });
        }
        let agent = self.agent.trim();
        let prompt = self.prompt.trim();
        if !valid_job_id(id)
            || is_taken(cards, id)
            || agent.is_empty()
            || prompt.is_empty()
            || self.schedule.problem(chrono::Utc::now()).is_some()
        {
            return None;
        }
        Some(ScheduledRequest::Add {
            id: id.to_string(),
            agent: agent.to_string(),
            schedule: self.schedule.expression(),
            prompt: prompt.to_string(),
            reset_session: self.reset_session,
        })
    }

    /// Why no job that runs a workflow can be created yet, in the order of the
    /// fields.
    fn missing(&self, cards: &[Card], app: &App) -> Option<String> {
        let id = self.name.trim();
        if self.workflow.check.is_some() {
            Some(scheduled_workflow::CHECKING.to_string())
        } else if id.is_empty() {
            Some("Enter a name for the job.".to_string())
        } else if !valid_job_id(id) || is_taken(cards, id) {
            Some("The job needs another name.".to_string())
        } else if let Some(missing) = self.workflow.missing(app) {
            Some(missing)
        } else {
            let problem = self.schedule.problem(chrono::Utc::now());
            problem.map(|_| "Complete the schedule.".to_string())
        }
    }
}

/// One job, as a card shows it.
#[derive(Debug, Clone)]
struct Card {
    /// The job.
    job: ListedJob,
    /// The research item it updates, if it is a research schedule.
    research_item: Option<String>,
    /// Whether it belongs to the open project, so that its report can be opened.
    is_of_open_project: bool,
}

impl Card {
    /// The card of `job`, for the project that `app` has open.
    fn new(job: ListedJob, app: &App) -> Self {
        let research_item = match &job.definition {
            JobDefinition::App(row) if row.agent() == Some(RESEARCH_AGENT) => job
                .definition
                .prompt()
                .and_then(parse_research_job_prompt)
                .map(|(name, _)| name),
            JobDefinition::App(_) | JobDefinition::Config(_) => None,
        };
        Self {
            research_item,
            is_of_open_project: same_folder(Path::new(&job.directory), &app.cwd_path),
            job,
        }
    }
}

/// Whether a job of the app has the id `id`. One of the config may share it.
fn is_taken(cards: &[Card], id: &str) -> bool {
    let mut jobs = cards.iter().map(|card| &card.job);
    jobs.any(|job| job.source() == JobSource::App && job.id() == id)
}

/// One run in the history.
#[derive(Debug, Clone)]
struct HistoryRow {
    /// Its cells under [`HISTORY_COLUMNS`].
    cells: [String; HISTORY_COLUMNS.len()],
    /// The workflow run it started.
    workflow_run: Option<String>,
}

/// The row of `run`, with each cell on one line.
fn history_row(run: &ScheduledRun) -> HistoryRow {
    let [started, _job, _source, trigger, outcome, backend, reason] = run_cells(run);
    let reason = reason.split_whitespace().collect::<Vec<_>>().join(" ");
    HistoryRow {
        cells: [started, trigger, outcome, backend, reason],
        workflow_run: run.workflow_run_id.clone(),
    }
}

/// What the dialog holds while it is open.
#[derive(Debug, Clone)]
struct State {
    /// The jobs as last read.
    rows: Vec<Card>,
    /// Where the jobs of the config are changed.
    config_place: String,
    /// The runs that the history shows, or why they could not be read.
    history: Result<Vec<HistoryRow>, String>,
    /// The workflow run whose **Show run** was pressed, while the key for it is
    /// still held.
    show_run: Option<String>,
    /// Why the last request or read failed, or that the job of the open view is
    /// gone.
    problem: Option<String>,
    /// What to tell about each stored job that cannot be read.
    damaged: Vec<String>,
    /// What the last request did, when it succeeded.
    message: Option<String>,
    /// Which view is up.
    view: View,
    /// The form for a new job.
    form: Form,
    /// The agents the form's agent select offers, as read when the dialog was
    /// opened; never empty, so the field always names one agent.
    agents: Vec<String>,
    /// Set when the form is opened, until its first field takes the keyboard.
    focus: bool,
    /// Set when the form was refused, until it can be sent again: from this time on,
    /// and when no key is held any more.
    refused_until: Option<f64>,
    /// When `rows` was last read, which paces the re-read the cards need so
    /// that a run the engine started while the dialog was open shows up.
    read_at: Instant,
}

impl State {
    /// The state for the agent roster, with the list view up, no jobs read yet
    /// and a blank form.
    fn new(agents: Vec<String>) -> Self {
        Self {
            rows: Vec::new(),
            config_place: String::new(),
            history: Ok(Vec::new()),
            show_run: None,
            problem: None,
            damaged: Vec::new(),
            message: None,
            view: View::List,
            form: Form::default(),
            agents,
            focus: false,
            refused_until: None,
            read_at: Instant::now(),
        }
    }

    /// Reads the jobs, and where those of the config are changed. When that
    /// fails, the rows stay as they are.
    fn read(&mut self, app: &App) -> Result<(), String> {
        self.read_at = Instant::now();
        let jobs = app.scheduled_jobs()?.into_iter();
        self.damaged = app.damaged_scheduled_jobs()?;
        self.rows = jobs.map(|job| Card::new(job, app)).collect();
        self.config_place = app.scheduled_config_place();
        Ok(())
    }

    /// Forgets what was told about the job of the form, which is not wanted any
    /// more. What stands there may also be that the jobs cannot be read: that is still
    /// true in the list, so they are read again.
    fn leave_form(&mut self, app: &App) {
        self.form.workflow.leave();
        self.problem = self.read(app).err();
    }

    /// Read the jobs again once the card clock has come round, so a card says
    /// what is stored rather than what was when the dialog opened: the engine
    /// moves a job's next time and starts runs behind it. The history is read
    /// again on the same beat.
    ///
    /// The pacing is the counter's own tick, because that is when the words are
    /// redrawn; a read failure is logged and the cards keep the rows they have,
    /// rather than blanking the dialog on one bad read.
    ///
    /// # Arguments
    ///
    /// * `app` - the App whose storage the rows are read from.
    fn refresh_if_due(&mut self, app: &App) {
        if self.read_at.elapsed() + REFRESH_SLACK < COUNTER_TICK {
            return;
        }
        match self.read(app) {
            Ok(()) => self.leave_missing_job(),
            Err(problem) => {
                tracing::warn!(problem, "Scheduled dialog could not re-read the jobs");
            }
        }
        self.read_history(app);
    }

    /// Returns to the cards, saying why, when the open view is about a job that
    /// is not in the rows just read.
    fn leave_missing_job(&mut self) {
        let Some(key) = self.view.job() else {
            return;
        };
        if self.rows.iter().any(|card| card.job.key() == key) {
            return;
        }
        self.problem = Some(NameError::Unknown(id_of(key).to_string()).to_string());
        self.message = None;
        self.view = View::List;
    }

    /// Reads the runs of the job whose history is open, if one is.
    fn read_history(&mut self, app: &App) {
        if let View::History(key) = &self.view {
            let runs = app.scheduled_runs(Some(key), HISTORY_SHOWN);
            self.history = runs.map(|runs| runs.iter().map(history_row).collect());
        }
    }
}

/// The egui memory slot of the dialog's state; present while it is open.
fn state_id() -> Id {
    Id::unique("codemason_scheduled_dialog")
}

/// The agents the form offers, as the names `/scheduled add` stores.
///
/// It is the roster the session cycles through, so a new job is asked of an agent
/// this project actually has. A roster with nothing in it still offers
/// [`DEFAULT_AGENT`], because a select needs an option to name.
fn agent_roster(app: &App) -> Vec<String> {
    let names: Vec<String> = app
        .cycleable_agents
        .iter()
        .map(|agent| agent.name.clone())
        .collect();
    if names.is_empty() {
        vec![DEFAULT_AGENT.to_string()]
    } else {
        names
    }
}

/// Open the dialog, listing the jobs as they are now.
///
/// # Arguments
///
/// * `ctx` - the window's context.
/// * `app` - the App whose storage the rows and the agent roster are read from.
pub fn open(ctx: &egui::Context, app: &App) {
    let mut state = State::new(agent_roster(app));
    state.problem = state.read(app).err();
    ctx.data_mut(|data| data.insert_temp(state_id(), state));
}

/// Whether the dialog is open.
///
/// # Arguments
///
/// * `ctx` - the window's context.
#[must_use]
pub fn is_open(ctx: &egui::Context) -> bool {
    ctx.data(|data| data.get_temp::<State>(state_id()))
        .is_some()
}

/// Close the dialog without doing anything, as Escape does.
pub(super) fn close(ctx: &egui::Context) {
    ctx.data_mut(|d| d.remove::<State>(state_id()));
}

/// Re-read the jobs after the shell answered a request, and say what happened.
///
/// A success returns to the list with the message and a blank form, so the card
/// the request changed is on screen with what changed about it. A failure keeps
/// the view it was on - a refused create stays on the form with the reason, so
/// the fields are not lost - and records the reason in the error role. When the
/// job itself is gone, the dialog returns to the cards.
///
/// # Arguments
///
/// * `ctx` - the frame's context.
/// * `app` - the App whose storage the rows are read from.
/// * `outcome` - what the backend said: the message it reports, or why it
///   refused.
pub fn reload(ctx: &egui::Context, app: &App, outcome: Result<String, String>) {
    let Some(mut state) = ctx.data(|data| data.get_temp::<State>(state_id())) else {
        return;
    };
    let problem = state.read(app).err();
    if problem.is_some() {
        state.rows = Vec::new();
    }
    state.agents = agent_roster(app);
    match outcome {
        Ok(message) => {
            state.message = Some(message);
            state.problem = None;
            state.view = View::List;
            state.form = Form::default();
        }
        Err(problem) => {
            state.message = None;
            state.problem = Some(problem);
        }
    }
    if problem.is_none() {
        state.leave_missing_job();
    }
    // A successful read clears the read error; a failed one is the problem.
    if state.problem.is_none() {
        state.problem = problem;
    }
    ctx.data_mut(|data| data.insert_temp(state_id(), state));
    ctx.request_repaint();
}

/// Wait for `check` with the form that asked for it, which cannot be changed or
/// sent again until then.
///
/// # Arguments
///
/// * `ctx` - the window's context.
/// * `check` - the check of the job that the form describes.
pub fn await_check(ctx: &egui::Context, check: WorkflowJobCheck) {
    let Some(mut state) = ctx.data(|data| data.get_temp::<State>(state_id())) else {
        return;
    };
    state.message = None;
    state.problem = None;
    state.form.workflow.await_check(check);
    ctx.data_mut(|data| data.insert_temp(state_id(), state));
}

/// Create the job whose check ([`await_check`]) is over, and say in the dialog what
/// happened. A refused one stays in the form, which gives the keyboard to the field
/// that it is about.
///
/// # Arguments
///
/// * `ctx` - the window's context.
/// * `app` - the App that has the project of the job.
pub fn settle_check(ctx: &egui::Context, app: &mut App) {
    let Some(mut state) = ctx.data(|data| data.get_temp::<State>(state_id())) else {
        return;
    };
    let workflow = &mut state.form.workflow;
    let Some(check) = workflow.check.take_if(|check| check.is_over()) else {
        return;
    };
    let before = workflow.shown(app);
    let mut outcome = app.finish_workflow_job(&check);
    if matches!(outcome, Some(Err(_))) {
        state.refused_until = Some(ctx.input(|i| i.time));
    }
    match &outcome {
        Some(Err(WorkflowJobRefusal::Workflow(why))) => {
            let now = workflow.shown(app);
            if workflow.refuse(why.clone(), before.as_ref(), now.as_ref()) {
                // The second click of a double click was meant for what was there before.
                state.refused_until = state.refused_until.map(|time| time + GRACE_SECS);
            }
            outcome = None;
        }
        Some(Err(WorkflowJobRefusal::Job(_))) => state.focus = true,
        Some(Ok(_)) | None => {}
    }
    ctx.data_mut(|data| data.insert_temp(state_id(), state));
    if let Some(outcome) = outcome {
        reload(ctx, app, outcome.map_err(|e| e.to_string()));
    }
    ctx.request_repaint();
}

/// Draw the dialog while it is open.
///
/// # Arguments
///
/// * `ctx` - the frame's context.
/// * `app` - the App whose storage the cards are re-read from once the card
///   clock comes round, so a run the engine started while the dialog was open
///   is on screen.
/// * `palette` - the colours.
///
/// # Returns
///
/// The request to run when the person answered an action this frame, else
/// `None`. The dialog stays open: the shell answers the request and calls
/// [`reload`], so several jobs can be managed without reopening it.
#[must_use = "the request must be run"]
pub fn show(ctx: &egui::Context, app: &App, palette: &Palette) -> Option<ScheduledRequest> {
    let mut state = ctx.data(|data| data.get_temp::<State>(state_id()))?;
    // The wait under each card is counted at the instant it is drawn, so the
    // dialog asks for its own frames: without this the window only redraws on
    // input and the counters stand still until the pointer moves.
    ctx.request_repaint_after(COUNTER_TICK);
    state.refresh_if_due(app);
    let mut request: Option<ScheduledRequest> = None;
    let view = state.view.clone();
    let shown = view.clone();
    let (should_close, close) = if view == View::Create {
        create_view(ctx, app, palette, &mut state, &mut request)
    } else {
        let (modal, close) =
            material_modal_closable(ctx, palette, MODAL, SCHEDULED_TITLE, WIDTH, CLOSE, |ui| {
                message_lines(ui, palette, &state);
                match view {
                    View::List => {
                        list_ui(ui, palette, &mut state, &mut request);
                    }
                    // It has a layout of its own.
                    View::Create => {}
                    View::ConfirmDelete(key) => {
                        let detail = delete_detail(&state, &key);
                        confirm_ui(
                            ui,
                            palette,
                            &mut state,
                            DELETE_QUESTION,
                            &detail,
                            DELETE,
                            ScheduledRequest::Delete(key),
                            &mut request,
                        );
                    }
                    View::ConfirmRun(key) => {
                        // The same id can be that of a job of each source.
                        let job = key
                            .split_once(':')
                            .map(|(source, id)| format!("`{id}` ({source})"))
                            .unwrap_or_else(|| format!("`{key}`"));
                        confirm_ui(
                            ui,
                            palette,
                            &mut state,
                            RUN_QUESTION,
                            &format!("{job} {RUN_DETAIL}"),
                            RUN_NOW,
                            ScheduledRequest::Run(key),
                            &mut request,
                        );
                    }
                    View::History(key) => history_ui(ui, palette, &mut state, &key),
                }
            });
        (modal.should_close(), close)
    };
    // The runs are read once the view has been chosen, and a message about an
    // earlier request does not belong over them.
    if matches!(state.view, View::History(_)) && state.view != shown {
        state.message = None;
        state.problem = None;
        state.read_history(app);
    }
    // The headline's X, Esc and a click outside are one action: leave the view
    // that is showing. A confirmation, the history and the form return to the
    // cards, and only the cards themselves close the dialog, so a stray click
    // cannot drop a half-typed form.
    if matches!(request, Some(ScheduledRequest::OpenReport(_))) {
        self::close(ctx);
        return request;
    }
    // A held key would go on in what the run is shown with.
    if state.show_run.is_some() && !is_key_held(ctx) {
        self::close(ctx);
        return state.show_run.map(ScheduledRequest::OpenRun);
    }
    if request.is_none() && (close || should_close) {
        if state.view == View::List {
            self::close(ctx);
            return None;
        }
        if state.view == View::Create {
            state.leave_form(app);
        }
        state.view = View::List;
    }
    ctx.data_mut(|data| data.insert_temp(state_id(), state));
    request
}

/// The line under [`DELETE_QUESTION`] for the job `key`.
fn delete_detail(state: &State, key: &str) -> String {
    let id = id_of(key);
    let card = state.rows.iter().find(|card| card.job.key() == key);
    if card.is_some_and(|card| card.job.definition.workflow().is_some()) {
        return format!("`{id}` stops running. Its workflow stays. This cannot be undone.");
    }
    format!("`{id}` stops running and its prompt is removed. This cannot be undone.")
}

/// Draw the last message, the read error and the create error, if any.
fn message_lines(ui: &mut egui::Ui, palette: &Palette, state: &State) {
    if let Some(problem) = state.problem.as_deref() {
        dialog_error(ui, palette, problem);
        ui.add_space(space::MD);
    } else if let Some(message) = state.message.as_deref() {
        dialog_body(ui, palette, message);
        ui.add_space(space::MD);
    }
}

/// The height that the cards or the rows of the history may take.
fn list_height(ui: &egui::Ui) -> f32 {
    let window = ui.ctx().content_rect().height();
    (window * LIST_SHARE)
        .clamp(LIST_MIN_HEIGHT, LIST_MAX_HEIGHT)
        .min((window - CHROME).max(LIST_MIN_HEIGHT))
}

/// The list view: one card per job, the empty state, and the action row.
///
/// The headline's X is the dialog's only close affordance, so the action row
/// holds just the form's opener.
fn list_ui(
    ui: &mut egui::Ui,
    palette: &Palette,
    state: &mut State,
    request: &mut Option<ScheduledRequest>,
) {
    for warning in &state.damaged {
        dialog_error(ui, palette, warning);
        ui.add_space(space::MD);
    }
    if state.rows.is_empty() {
        dialog_body(ui, palette, EMPTY_TEXT);
        ui.label(
            RichText::new(EMPTY_HINT)
                .size(text_size::SMALL)
                .color(rgb(palette.m3.on_surface_variant)),
        );
    } else {
        // The cards scroll on their own, so the action row under them is
        // reachable however many jobs there are.
        let height = list_height(ui);
        // A card asking a question reports the view to show rather than
        // changing it, so the rows stay borrowed for reading while the cards
        // draw.
        let mut pending: Option<View> = None;
        egui::ScrollArea::vertical()
            .id_salt("codemason_scheduled_cards")
            .max_height(height)
            .show(ui, |ui| {
                for card in &state.rows {
                    card_ui(
                        ui,
                        palette,
                        card,
                        &state.config_place,
                        request,
                        &mut pending,
                    );
                    ui.add_space(space::MD);
                }
            });
        if let Some(view) = pending {
            state.view = view;
        }
    }
    ui.add_space(space::SM);
    dialog_actions(ui, |ui| {
        if button(ui, palette, ButtonKind::Filled, None, NEW_JOB).clicked() {
            state.view = View::Create;
            // The first field takes the keyboard, so a name can be typed
            // without finding the field first.
            state.focus = true;
            // The form keeps what was typed when it is left with Esc.
            if state.form.workflow.is_on {
                *request = Some(ScheduledRequest::ReadWorkflows);
            }
        }
    });
    ui.add_space(space::MD);
    crate::dialogs::material_hint(ui, palette, LIST_HINT);
}

/// The first line of a card and of the history: `title` at the left, cut when
/// it is too long, and what `badges` draws at the right.
fn title_row(
    ui: &mut egui::Ui,
    palette: &Palette,
    title: &str,
    badges: impl FnOnce(&mut egui::Ui),
) {
    let size = egui::vec2(ui.available_width(), TITLE_HEIGHT);
    let badges_first = egui::Layout::right_to_left(Align::Center);
    ui.allocate_ui_with_layout(size, badges_first, |ui| {
        badges(ui);
        ui.with_layout(egui::Layout::left_to_right(Align::Center), |ui| {
            let title = RichText::new(title)
                .size(text_size::BODY)
                .strong()
                .color(rgb(palette.m3.on_surface));
            ui.add(egui::Label::new(title).truncate());
        });
    });
}

/// The badge that says where a job is defined. The neutral tone would have the
/// fill of the dialog, on which the history draws it.
fn source_badge(ui: &mut egui::Ui, palette: &Palette, source: &str) {
    badge(ui, palette, BadgeTone::Secondary, source);
}

/// One job as a Material card: what it is, when it runs, and its actions.
///
/// Pause and Resume act at once - they are reversible and the card says what
/// changed. The other actions show a view of their own, so they report it
/// through `pending` rather than sending a request.
fn card_ui(
    ui: &mut egui::Ui,
    palette: &Palette,
    card: &Card,
    config_place: &str,
    request: &mut Option<ScheduledRequest>,
    pending: &mut Option<View>,
) {
    let m3 = &palette.m3;
    let job = &card.job;
    let small = |ui: &mut egui::Ui, text: String, colour| {
        ui.label(RichText::new(text).size(text_size::SMALL).color(colour));
    };
    let quiet = rgb(m3.on_surface_variant);
    card_frame(CardKind::Outlined, palette).show(ui, |ui| {
        ui.set_width(ui.available_width());
        title_row(ui, palette, job.id(), |ui| {
            let tone = if job.switched_on {
                BadgeTone::Success
            } else {
                BadgeTone::Neutral
            };
            badge(ui, palette, tone, job.state());
            if job.waits_for_answer {
                badge(ui, palette, BadgeTone::Tertiary, ANSWER_BADGE);
            } else if job.waiting {
                badge(ui, palette, BadgeTone::Tertiary, WAITING_BADGE);
            } else if job.running {
                badge(ui, palette, BadgeTone::Success, RUNNING_BADGE);
            }
            source_badge(ui, palette, job.source().as_str());
            // A research schedule re-runs `/research update`, not an agent.
            if work(job) == RESEARCH_AGENT && job.source() == JobSource::App {
                badge(ui, palette, BadgeTone::Secondary, RESEARCH_BADGE);
            }
        });
        let now = chrono::Utc::now();
        // Every time on the card is written at the reader's own clock, taken
        // at the next due time, so a schedule across a daylight-saving change
        // reads at the wall clock it will start at.
        let zone = zone_of(job, now);
        schedule_line(ui, palette, job, zone);
        // A workflow is named by `work` with its own word in front.
        let runs = match job.definition.workflow() {
            Some(_) => work(job),
            None => format!("Agent: {}", work(job)),
        };
        small(ui, runs, quiet);
        if let Some(next) = next_run_summary(job, now, zone) {
            small(ui, format!("Next run: {next}"), quiet);
        }
        let last = last_run_summary(job.last_run, zone);
        small(ui, format!("Last run: {last}"), quiet);
        small(ui, format!("Folder: {}", job.directory), quiet);
        if let Some(backend) = job.shown_backend() {
            small(ui, format!("Backend: {backend}"), quiet);
        }
        let kinds = job.notifications();
        if !kinds.is_empty() {
            small(ui, format!("Notifies: {}", kinds.join(", ")), quiet);
        }
        // A research schedule's prompt is the `/research update` it replays;
        // the item it updates says more, and its report is one click away.
        let preview = match &card.research_item {
            Some(name) => format!("Updates research/{name}"),
            None => job
                .definition
                .prompt()
                .map(prompt_summary)
                .unwrap_or_default(),
        };
        if !preview.is_empty() {
            let preview = RichText::new(preview).size(text_size::SMALL).italics();
            ui.label(preview.color(rgb(m3.on_surface)));
        }
        for warning in job.warnings() {
            small(ui, warning, palette.error);
        }
        ui.add_space(space::SM);
        match &job.definition {
            // Each run of a workflow has a session of its own.
            JobDefinition::App(row) if row.agent().is_none() => {}
            JobDefinition::App(row) => {
                session_box(ui, palette, row.reset_session, job.key(), request)
            }
            JobDefinition::Config(_) => {
                small(
                    ui,
                    format!("Set up in {config_place}. Edit it there."),
                    quiet,
                );
            }
        }
        ui.add_space(space::SM);
        // Right to left, so the first button added sits at the card's right
        // edge.
        crate::material::dialog::dialog_actions_wrapped(ui, |ui| {
            if let JobDefinition::App(row) = &job.definition {
                if button(ui, palette, ButtonKind::Text, None, DELETE).clicked() {
                    *pending = Some(View::ConfirmDelete(job.key()));
                }
                let (label, enabled) = if row.enabled {
                    (PAUSE, false)
                } else {
                    (RESUME, true)
                };
                if button(ui, palette, ButtonKind::Text, None, label).clicked() {
                    *request = Some(ScheduledRequest::SetEnabled {
                        key: job.key(),
                        enabled,
                    });
                }
            }
            if button(ui, palette, ButtonKind::Tonal, None, RUN_NOW).clicked() {
                *pending = Some(View::ConfirmRun(job.key()));
            }
            if button(ui, palette, ButtonKind::Text, None, HISTORY).clicked() {
                *pending = Some(View::History(job.key()));
            }
            if let Some(name) = &card.research_item
                && card.is_of_open_project
                && button(ui, palette, ButtonKind::Text, None, OPEN_REPORT).clicked()
            {
                *request = Some(ScheduledRequest::OpenReport(name.clone()));
            }
        });
    });
}

/// The schedule that was asked for, in the colour of the text it leads.
fn schedule_line(ui: &mut egui::Ui, palette: &Palette, job: &ListedJob, zone: FixedOffset) {
    let schedule = format!("Schedule: {}", schedule_in_words(job, zone));
    let schedule = RichText::new(schedule).size(text_size::SMALL);
    ui.label(schedule.color(rgb(palette.m3.on_surface)));
}

/// The session option of the job `key`, set to `reset_session`. It is drawn as
/// the tick box it is and acts at once: like Pause it is reversible, and the
/// card that changes is on screen.
fn session_box(
    ui: &mut egui::Ui,
    palette: &Palette,
    reset_session: bool,
    key: String,
    request: &mut Option<ScheduledRequest>,
) {
    let hint = session_hint(reset_session);
    if checkbox_row(ui, palette, reset_session, SESSION_LABEL, hint).clicked() {
        *request = Some(ScheduledRequest::SetResetSession {
            key,
            reset_session: !reset_session,
        });
    }
}

/// The history view: the newest runs of the job `key`, and the way back.
fn history_ui(ui: &mut egui::Ui, palette: &Palette, state: &mut State, key: &str) {
    let id = id_of(key);
    title_row(ui, palette, &format!("Runs of {id}"), |ui| {
        if let Some((source, _id)) = key.split_once(':') {
            source_badge(ui, palette, source);
        }
    });
    if let Some(card) = state.rows.iter().find(|card| card.job.key() == key) {
        let zone = zone_of(&card.job, chrono::Utc::now());
        schedule_line(ui, palette, &card.job, zone);
    }
    ui.add_space(space::SM);
    match &state.history {
        Err(problem) => {
            dialog_error(ui, palette, problem);
        }
        Ok(rows) if rows.is_empty() => dialog_body(ui, palette, &empty_log(Some(id))),
        Ok(rows) => {
            if let Some(run) = history_table(ui, palette, rows) {
                state.show_run = Some(run);
            }
        }
    }
    ui.add_space(space::MD);
    dialog_actions(ui, |ui| {
        if button(ui, palette, ButtonKind::Text, None, BACK).clicked() {
            state.view = View::List;
        }
    });
    ui.add_space(space::MD);
    crate::dialogs::material_hint(ui, palette, HISTORY_HINT);
}

/// The table of the history. A window too narrow for every column scrolls it
/// sideways.
///
/// Returns the workflow run whose **Show run** was pressed.
fn history_table(ui: &mut egui::Ui, palette: &Palette, rows: &[HistoryRow]) -> Option<String> {
    let has_runs = rows.iter().any(|row| row.workflow_run.is_some());
    let columns: &[_] = if has_runs {
        &WORKFLOW_HISTORY_COLUMNS
    } else {
        &HISTORY_COLUMNS
    };
    let widths = column_widths(columns, ui.available_width());
    let height = list_height(ui) - HEADER_HEIGHT - SCHEDULE_HEIGHT;
    let mut pressed = None;
    egui::ScrollArea::horizontal()
        .id_salt("codemason_scheduled_history")
        .show(ui, |ui| {
            table_header(ui, palette, columns, &widths, None);
            let id = "codemason_scheduled_history_rows";
            table_rows(ui, id, height, rows.len(), |ui, index| {
                let Some(row) = rows.get(index) else {
                    return;
                };
                table_row(ui, palette, &widths, false, |ui, column| {
                    if has_runs && column == SHOW_RUN_COLUMN {
                        let Some(run) = &row.workflow_run else {
                            return;
                        };
                        let show = button(ui, palette, ButtonKind::Text, None, SHOW_RUN);
                        follow_focus(ui, &show);
                        if show.clicked() {
                            pressed = Some(run.clone());
                        }
                        return;
                    }
                    let cell = column - usize::from(has_runs && column > SHOW_RUN_COLUMN);
                    let text = row.cells.get(cell).map_or("", String::as_str);
                    let text = RichText::new(text)
                        .size(text_size::SMALL)
                        .color(rgb(palette.m3.on_surface));
                    ui.add(egui::Label::new(text).truncate());
                });
            });
        });
    pressed
}

/// The form view: the `/scheduled add` options, and Create once they are usable.
///
/// Every field with a fixed set of values is chosen from that set - the agent
/// from the roster, the interval's unit from the grammar's units, the schedule's
/// form from the three the grammar has - so the schedule cannot be spelled in a
/// way `/scheduled add` refuses. Only the parts the chosen form needs are drawn: an
/// interval for the two repeating forms, a start time for the two that name one.
///
/// Returns what Enter does in its fields.
fn create_ui(
    ui: &mut egui::Ui,
    app: &App,
    palette: &Palette,
    state: &mut State,
    request: &mut Option<ScheduledRequest>,
) -> FormKeys {
    let cards = state.rows.clone();
    let agents = state.agents.clone();
    let mut form = state.form.clone();
    let duplicate = is_taken(&cards, form.name.trim());
    let bad_name = !form.name.trim().is_empty() && (!valid_job_id(&form.name) || duplicate);
    // The label of the first field rises over its outline.
    ui.add_space(space::SM);
    let name = outlined_text_field(
        ui,
        palette,
        NAME_LABEL,
        &mut form.name,
        Some(NAME_HINT),
        bad_name,
    );
    // The key that opened or sent the form would go on in the field, and send it.
    if state.focus && !is_key_held(ui.ctx()) {
        name.request_focus();
        state.focus = false;
    }
    if bad_name {
        let reason = if duplicate {
            "A scheduled job already has this name."
        } else {
            "Use letters, digits, - _ or . only."
        };
        ui.label(
            RichText::new(format!("{reason} (at most {MAX_ID_LEN} characters)"))
                .size(text_size::SMALL)
                .color(palette.error),
        );
    }
    let mut keys = FormKeys::default();
    keys.fields.push(name);
    ui.add_space(space::SM);
    if scheduled_workflow::kind_choice(ui, palette, &mut form.workflow) && form.workflow.is_on {
        *request = Some(ScheduledRequest::ReadWorkflows);
    }
    // The label of the field rises over its outline.
    ui.add_space(space::MD);
    if form.workflow.is_on {
        let is_asked = matches!(request, Some(ScheduledRequest::ReadWorkflows));
        if form.workflow.show(ui, app, palette, is_asked, &mut keys) {
            *request = Some(ScheduledRequest::ReadWorkflows);
        }
    } else {
        keys.on_list |= agent_field(ui, palette, &agents, &mut form.agent).has_focus();
    }
    ui.add_space(space::SM);
    ui.label(
        RichText::new(SCHEDULE_HEADING)
            .size(text_size::SMALL)
            .color(rgb(palette.m3.on_surface_variant)),
    );
    ui.add_space(space::XS);
    let kinds: Vec<&str> = ScheduleKind::ALL.iter().map(|kind| kind.label()).collect();
    let mut kind_index = ScheduleKind::ALL
        .iter()
        .position(|kind| *kind == form.schedule.kind)
        .unwrap_or(0);
    radio_group(ui, palette, SCHEDULE_LABEL, &kinds, &mut kind_index);
    if let Some(kind) = ScheduleKind::ALL.get(kind_index) {
        form.schedule.kind = *kind;
    }
    if form.schedule.kind.repeats() {
        ui.add_space(space::SM);
        ui.horizontal_top(|ui| {
            let room = ui.available_width();
            ui.spacing_mut().item_spacing.x = space::MD;
            // The unit sits beside the interval at a fixed width, and the
            // interval keeps at least MIN_INTERVAL however narrow the dialog is.
            let unit_width = UNIT_WIDTH.min((room - MIN_INTERVAL).max(MIN_INTERVAL));
            let interval_width = (room - unit_width - space::MD).max(MIN_INTERVAL);
            ui.allocate_ui_with_layout(
                egui::vec2(interval_width, text_field::HEIGHT),
                egui::Layout::top_down(Align::Min),
                |ui| {
                    keys.fields.push(outlined_text_field_with_id(
                        ui,
                        palette,
                        Id::unique("codemason_scheduled_form_interval"),
                        INTERVAL_LABEL,
                        &mut form.schedule.amount,
                        Some(INTERVAL_HINT),
                        false,
                    ));
                },
            );
            let units: Vec<&str> = DurationUnit::ALL.iter().map(|unit| unit.label()).collect();
            let mut unit_index = DurationUnit::ALL
                .iter()
                .position(|unit| *unit == form.schedule.unit)
                .unwrap_or(0);
            let unit = select_sized(
                ui,
                palette,
                Id::unique("codemason_scheduled_form_unit"),
                UNIT_LABEL,
                unit_width,
                &units,
                &mut unit_index,
            );
            keys.on_list |= unit.has_focus();
            if let Some(unit) = DurationUnit::ALL.get(unit_index) {
                form.schedule.unit = *unit;
            }
        });
    }
    if form.schedule.kind.needs_start() {
        ui.add_space(space::SM);
        keys.fields.push(outlined_text_field_with_id(
            ui,
            palette,
            Id::unique("codemason_scheduled_form_start"),
            START_LABEL,
            &mut form.schedule.start,
            Some(START_HINT),
            false,
        ));
    }
    // The schedule as `/scheduled add` will read it, or why the parts do not make
    // one, in the grammar's own words.
    ui.add_space(space::MD);
    match form.schedule.problem(chrono::Utc::now()) {
        Some(reason) => {
            ui.label(
                RichText::new(reason)
                    .size(text_size::SMALL)
                    .color(palette.error),
            );
        }
        None => {
            ui.label(
                RichText::new(format!("Schedule: {}", form.schedule.expression()))
                    .size(text_size::SMALL)
                    .color(rgb(palette.m3.on_surface_variant)),
            );
        }
    }
    ui.add_space(space::SM);
    if !form.workflow.is_on {
        prompt_and_session(ui, palette, &mut form, &mut keys.fields);
    }
    state.form = form;
    keys
}

/// The two parts of the form that only a job with an agent has.
fn prompt_and_session(
    ui: &mut egui::Ui,
    palette: &Palette,
    form: &mut Form,
    fields: &mut Vec<Response>,
) {
    let prompt_missing = form.prompt.trim().is_empty();
    fields.push(outlined_text_field_with_id(
        ui,
        palette,
        Id::unique("codemason_scheduled_form_prompt"),
        PROMPT_LABEL,
        &mut form.prompt,
        Some(PROMPT_HINT),
        prompt_missing,
    ));
    ui.add_space(space::SM);
    // The session option: one session per job, and this is what its history
    // means from one run to the next. It defaults to restarting, which is the
    // behaviour a job created by `/scheduled add` without `--keep-session` has.
    let session = checkbox_row(
        ui,
        palette,
        form.reset_session,
        SESSION_LABEL,
        session_hint(form.reset_session),
    );
    if session.clicked() {
        form.reset_session = !form.reset_session;
    }
    ui.add_space(space::SM);
}

/// The buttons of the form, and under them its keys or, for a workflow, what is
/// still missing.
fn create_actions(ui: &mut egui::Ui, app: &App, palette: &Palette, frame: &mut CreateFrame<'_>) {
    let CreateFrame {
        state,
        request,
        entered,
        on_list,
    } = frame;
    let workflow = &state.form.workflow;
    let refusal = workflow.is_on.then(|| workflow.refusal(ui, app)).flatten();
    // Not among the fields, where it could be scrolled out of sight.
    if let Some(problem) = refusal.as_deref().or(state.problem.as_deref()) {
        ui.add_space(space::SM);
        dialog_error_bounded(ui, palette, "codemason_scheduled_form_error", problem);
    }
    let is_refused = state.refused_until.is_some_and(|until| {
        let wait = until - ui.input(|i| i.time);
        if wait > 0.0 {
            ui.ctx()
                .request_repaint_after(Duration::from_secs_f64(wait));
        }
        wait > 0.0 || is_key_held(ui.ctx())
    });
    if !is_refused {
        state.refused_until = None;
    }
    let form = &state.form;
    let draft = form.draft(&state.rows, app).filter(|_| !is_refused);
    let ready = draft.is_some();
    let missing = form
        .workflow
        .is_on
        .then(|| form.missing(&state.rows, app))
        .flatten();
    ui.add_space(space::SM);
    dialog_actions(ui, |ui| {
        if button(ui, palette, ButtonKind::Text, None, BACK).clicked() {
            state.leave_form(app);
            state.view = View::List;
            state.form = Form::default();
        }
        let create = ui
            .add_enabled_ui(ready, |ui| {
                button(ui, palette, ButtonKind::Filled, None, CREATE)
            })
            .inner;
        if (create.clicked() || *entered)
            && let Some(draft) = draft
        {
            **request = Some(draft);
        }
    });
    ui.add_space(space::MD);
    let keys = if *on_list { FORM_LIST_HINT } else { FORM_HINT };
    crate::dialogs::material_hint(ui, palette, missing.as_deref().unwrap_or(keys));
}

/// What the body and the buttons of the form change in a frame.
struct CreateFrame<'a> {
    state: &'a mut State,
    request: &'a mut Option<ScheduledRequest>,
    /// Whether Enter was pressed in a field.
    entered: bool,
    /// Whether a list has the keyboard.
    on_list: bool,
}

/// Draw the form with its headline and buttons in place, and the fields scrolling
/// between them: a workflow can have many inputs and steps.
///
/// Returns whether the person leaves it: by a key or a click outside, and by the
/// close button.
fn create_view(
    ctx: &egui::Context,
    app: &App,
    palette: &Palette,
    state: &mut State,
    request: &mut Option<ScheduledRequest>,
) -> (bool, bool) {
    let mut frame = CreateFrame {
        state,
        request,
        entered: false,
        on_list: false,
    };
    let (modal, close) = material_modal_framed(
        ctx,
        palette,
        MODAL,
        SCHEDULED_TITLE,
        WIDTH,
        Headline::Close(CLOSE),
        &mut frame,
        |ui, frame| {
            scrolled(ui, "codemason_scheduled_form", |ui| {
                if let Some(message) = frame.state.message.as_deref() {
                    dialog_body(ui, palette, message);
                    ui.add_space(space::MD);
                }
                if frame.state.form.workflow.check.is_some() {
                    ui.disable();
                }
                let keys = create_ui(ui, app, palette, frame.state, frame.request);
                frame.on_list = keys.on_list;
                // Enter in any field submits, as `spec_create` does: each field is a
                // single-line editor, so Enter ends its edit rather than inserting a
                // newline. The selects and radio buttons are the keyboard's own stops
                // and are not asked here.
                frame.entered = keys.fields.iter().any(Response::lost_focus)
                    && ui.input(|i| i.key_pressed(egui::Key::Enter));
            });
        },
        |ui, frame| create_actions(ui, app, palette, frame),
    );
    (modal.should_close(), close)
}

/// The select that names the agent of the job.
fn agent_field(
    ui: &mut egui::Ui,
    palette: &Palette,
    agents: &[String],
    agent: &mut String,
) -> Response {
    // The agent is one of the roster's names. The shown option is written back
    // every frame, so the field and the value a job is created from cannot
    // disagree - even if the roster changed under a form that was already open.
    let agent_names: Vec<&str> = agents.iter().map(String::as_str).collect();
    let mut agent_index = agents.iter().position(|name| name == agent).unwrap_or(0);
    let field = select(
        ui,
        palette,
        Id::unique("codemason_scheduled_form_agent"),
        AGENT_LABEL,
        &agent_names,
        &mut agent_index,
    );
    if let Some(chosen) = agents.get(agent_index) {
        *agent = chosen.clone();
    }
    field
}

/// The confirmation views: the question, what it costs, and the two answers.
///
/// Cancel (or Esc) returns to the cards rather than closing the dialog: the
/// question is one step of managing the jobs, and answering it "no" leaves
/// the reader where they were.
fn confirm_ui(
    ui: &mut egui::Ui,
    palette: &Palette,
    state: &mut State,
    question: &str,
    detail: &str,
    accept_label: &str,
    accept: ScheduledRequest,
    request: &mut Option<ScheduledRequest>,
) {
    ui.label(
        RichText::new(question)
            .size(text_size::BODY)
            .color(rgb(palette.m3.on_surface)),
    );
    ui.add_space(space::SM);
    dialog_body(ui, palette, detail);
    ui.add_space(space::LG);
    // A confirmation holds no field, so Enter is free to answer it: the hint
    // under the buttons says it does, and a hint that names a key must not
    // lie.
    let entered = ui.input(|i| i.key_pressed(egui::Key::Enter));
    dialog_actions(ui, |ui| {
        // Right to left: the confirming answer keeps the right edge.
        let accept_clicked = button(ui, palette, ButtonKind::Filled, None, accept_label).clicked()
            && !crate::dialogs::is_multiple_click(ui.ctx());
        if accept_clicked || entered {
            *request = Some(accept);
        }
        if button(ui, palette, ButtonKind::Text, None, CANCEL).clicked() {
            state.view = View::List;
        }
    });
    ui.add_space(space::MD);
    crate::dialogs::material_hint(ui, palette, CONFIRM_HINT);
}

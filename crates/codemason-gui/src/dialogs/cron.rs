//! The Agent tab's **Cron** dialog: the scheduled agent runs, and adding,
//! pausing, running and deleting one.
//!
//! The Agent tab's **Cron** entry (the last group of the ribbon's Agent tab)
//! opens it ([`open`]). It is a modal, not a dock pane, because it manages the
//! run set rather than showing a live part of the session: the cards, the form
//! and the confirmations are read once and answered, then the dialog closes
//! back to the transcript.
//!
//! It lists what `/cron list` reports, from the same stored rows
//! ([`App::scheduled_jobs`]), and each card carries the run's name, its state as a
//! badge, its schedule and agent, when it next runs (or that it is paused and
//! when it would run), when it last ran, its prompt as a preview, and the
//! **Restart the session before each run**
//! ([`SESSION_LABEL`]) tick box. A card's actions are its own:
//!
//! - **Pause** / **Resume** - the enabled flag `/cron disable` and
//!   `/cron enable` write ([`App::scheduled_set_enabled`]). It acts at once: it is
//!   reversible, and the card it changes is on screen;
//! - **Restart the session before each run** - whether each run starts from an
//!   empty transcript or continues the one its last run left
//!   ([`App::scheduled_set_reset_session`]). It acts at once too: it is the run's own
//!   stored option, and it takes effect at the next run rather than deleting
//!   anything now;
//! - **Run now** - asks first ([`RUN_QUESTION`]), because it starts an agent
//!   run immediately and costs tokens; the answer runs it once without moving
//!   the schedule ([`App::scheduled_run_now`]);
//! - **Delete** - asks first ([`DELETE_QUESTION`]), because it removes the run
//!   and its prompt for good ([`App::scheduled_delete`]).
//!
//! **New run** opens the same modal on the form the command takes as arguments,
//! built from Material controls rather than typed command text: the name, the
//! agent as an exposed dropdown over the agent roster, the schedule as a radio
//! group over the grammar's three forms with the parts the chosen form needs (an
//! interval and its unit, or a start time), the prompt, and the same session
//! option as a tick box (on by default, as `/cron add` without
//! `--keep-session` creates one). Every field with a
//! fixed set of values is chosen from that set, so a schedule cannot be spelled
//! in a way the grammar refuses; the parts are still composed into the exact
//! expression `/cron add` takes
//! ([`ScheduleDraft::expression`](codemason_app_core::scheduled_panel::ScheduleDraft::expression))
//! and judged by that command's own parser, so a draft that gets past the form is
//! one the command accepts. Its Create button stays disabled until every field
//! would be accepted: the name passes [`valid_job_id`] and is not already taken,
//! the schedule has every part its form needs and parses, and the prompt is
//! filled. Creating it is [`App::scheduled_add`], which applies those same rules
//! again, so a dialog bug cannot store a run the commands would refuse.
//!
//! Everything the dialog changes is a stored job of the app, so the entries and
//! their state - enabled, next due, last fired - are already persistent: they
//! are the columns the job engine keeps current, and nothing about them lives in
//! this dialog.
//!
//! Times are the reader's own. A stored instant is UTC and stays UTC, but the
//! cards write it at the local zone
//! ([`card_zone`]) and the form reads
//! a start time that names no zone as local
//! ([`local_start`](codemason_app_core::scheduled_panel::local_start)), so the run is
//! created for the wall-clock time that was meant and fires when the writer's own
//! clock says so.
//!
//! The dialog's own state (the rows it is showing, the form, which view is up,
//! the last message) is GUI state in egui memory, not App state: no other
//! frontend draws this dialog. The shell answers each request and then calls
//! [`reload`], which re-reads the rows and records what happened, so the cards
//! never disagree with the stored table.
//!
//! The headline's close ("X") button, `Esc` and a click outside are one action:
//! leave the view that is showing, exactly as the project's dialog contract
//! requires. A confirmation and the form return to the cards, and only the cards
//! themselves close the dialog, so a stray click cannot drop a half-typed form.
//!
//! While it is open the dialog also keeps itself current on its own: it wakes
//! the window once a second (`COUNTER_TICK`) and re-reads the rows on the same
//! beat (`State::refresh_if_due`), so the wait under each card counts down and
//! a run the scheduler fired behind the dialog shows up without the pointer
//! being moved to force a redraw.
//!
//! Dependencies: `egui`, `codemason-app-core` (the backend and the rules) and
//! this crate's Material components and palette.

use std::path::Path;
use std::time::{Duration, Instant};

use codemason_agent::scheduled::JobDefinition;
use codemason_agent::scheduled::handler::RESEARCH_AGENT;
use codemason_app_core::app::App;
use codemason_app_core::app::research_schedule::parse_research_job_prompt;
use codemason_app_core::app::scheduled::same_folder;
use codemason_app_core::scheduled_panel::{
    DurationUnit, MAX_ID_LEN, ScheduleDraft, ScheduleKind, card_zone, due_summary,
    last_run_summary, prompt_summary, schedule_summary, valid_job_id,
};
use codemason_types::AppJob;
use egui::{Align, Id, Response, RichText};

use crate::dialogs::material_modal_closable;
use crate::material::badge::{BadgeTone, badge};
use crate::material::button::{ButtonKind, button};
use crate::material::card::{CardKind, card_frame};
use crate::material::checkbox::checkbox_row;
use crate::material::dialog::{dialog_actions, dialog_body, dialog_error};
use crate::material::radio::radio_group;
use crate::material::select::{select, select_sized};
use crate::material::text_field::{self, outlined_text_field, outlined_text_field_with_id};
use crate::metrics::{space, text_size};
use crate::palette::{Palette, rgb};

/// Title of the dialog, also its accessible name.
pub const CRON_TITLE: &str = "Scheduled runs";

/// Shown while nothing is scheduled.
pub const EMPTY_TEXT: &str = "No scheduled runs";

/// The line under [`EMPTY_TEXT`]: what a scheduled run is.
pub const EMPTY_HINT: &str = "A scheduled run asks an agent to run a prompt on a schedule.";

/// The button that opens the form for a new run.
pub const NEW_RUN: &str = "New run";

/// The accessible name (and hover text) of the dialog's close ("X") button.
pub const CLOSE: &str = "Close";

/// The button that pauses a live run.
///
/// It names the run in its label ("Pause run") rather than the bare verb,
/// because the ribbon's Agent tab already offers a **Resume** and two controls
/// with one accessible name are ambiguous to a screen reader as well as to a
/// test.
pub const PAUSE: &str = "Pause run";

/// The button that resumes a paused run.
pub const RESUME: &str = "Resume run";

/// The button that asks to run a scheduled run now.
pub const RUN_NOW: &str = "Run now";

/// The button that asks to delete a scheduled run.
pub const DELETE: &str = "Delete";

/// The button that leaves the form and runs nothing.
pub const BACK: &str = "Back";

/// The button that creates the run the form describes.
pub const CREATE: &str = "Create run";

/// The button that answers a confirmation with "no".
pub const CANCEL: &str = "Cancel";

/// Label of the run name field, also its accessible name.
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
/// A scheduled run keeps one session, so the option is what that session's
/// history means from one run to the next: each run starts from an empty
/// transcript, or continues the conversation the run before it left. The box is
/// on both the form (where the choice is made) and every card (where it can be
/// changed on a stored run without deleting and recreating it).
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
const NAME_HINT: &str = "The run's name: letters, digits, - _ or .";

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

/// The agent a new run starts with: the built-in agent `/cron add` examples
/// use, so the field is never blank for the common case.
pub const DEFAULT_AGENT: &str = "general";

/// The question the delete confirmation asks.
pub const DELETE_QUESTION: &str = "Delete this scheduled run?";

/// The question the run-now confirmation asks.
pub const RUN_QUESTION: &str = "Run this now?";

/// The line under [`RUN_QUESTION`]: what a manual run does to the schedule.
const RUN_DETAIL: &str = "It starts once, now. Its schedule is unchanged.";

/// The badge on a live run.
const LIVE_LABEL: &str = "Live";

/// The badge on a research schedule's card.
pub const RESEARCH_BADGE: &str = "Research";

/// A research schedule card's action that opens the item's report.
pub const OPEN_REPORT: &str = "Open report";

/// The badge on a paused run.
const PAUSED_LABEL: &str = "Paused";

/// The keyboard hint of the list view.
const LIST_HINT: &str = "Esc close";

/// The keyboard hint of the form.
const FORM_HINT: &str = "Enter create  Esc back";

/// The keyboard hint of a confirmation.
const CONFIRM_HINT: &str = "Enter confirm  Esc cancel";

/// Width of the dialog, in points.
const WIDTH: f32 = 720.0;

/// Width of the interval field's unit select, in points.
const UNIT_WIDTH: f32 = 180.0;

/// Narrowest the interval field is drawn, in points, however long the unit
/// beside it is.
const MIN_INTERVAL: f32 = 120.0;

/// Height the card list may take, as a share of the window, so the action row
/// under it stays on screen however many runs there are.
const LIST_SHARE: f32 = 0.6;

/// Floor under the card list's height, in points: a few cards stay readable on
/// a short window.
const LIST_MIN_HEIGHT: f32 = 160.0;

/// Ceiling over the card list's height, in points.
const LIST_MAX_HEIGHT: f32 = 460.0;

/// Room the dialog's chrome (headline, message, action row, hint) takes, in
/// points, which the card list must leave free.
const CHROME: f32 = 260.0;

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
/// same `App` method the `/cron` command reaches and then calls [`reload`], so
/// one frame's click is one backend call and the cards that follow are the
/// stored rows.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum CronRequest {
    /// Create the run the form describes.
    Add {
        /// The run's name.
        id: String,
        /// The agent to run.
        agent: String,
        /// The schedule expression.
        schedule: String,
        /// The initial prompt.
        prompt: String,
        /// Whether each run restarts the run's own session.
        reset_session: bool,
    },
    /// Pause (`false`) or resume (`true`) a run.
    SetEnabled {
        /// The run's name.
        id: String,
        /// Whether it should run.
        enabled: bool,
    },
    /// Choose whether a run restarts its own session before each run.
    SetResetSession {
        /// The run's name.
        id: String,
        /// `true` to restart the session each run, `false` to continue it.
        reset_session: bool,
    },
    /// Run a run now, once.
    Run(String),
    /// Delete a run.
    Delete(String),
    /// Open the report of the research item a research schedule updates
    /// (gap G3). The dialog closes so the viewer is in front.
    OpenReport(String),
}

/// Which view of the dialog is up.
///
/// One view at a time inside one modal: a confirmation is the same dialog with
/// its body swapped, so two modals never stack and the backdrop cannot be
/// clicked through to the list underneath.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
enum View {
    /// The cards.
    #[default]
    List,
    /// The new-run form.
    Create,
    /// "Delete this scheduled run?" for the named run.
    ConfirmDelete(String),
    /// "Run this now?" for the named run.
    ConfirmRun(String),
}

/// The new-run form's fields.
#[derive(Debug, Clone, PartialEq, Eq)]
struct Form {
    /// The run's name.
    name: String,
    /// The agent to run.
    agent: String,
    /// The schedule, as the parts the form fills in.
    schedule: ScheduleDraft,
    /// The initial prompt.
    prompt: String,
    /// Whether each run restarts the run's own session from an empty history.
    reset_session: bool,
}

impl Default for Form {
    fn default() -> Self {
        Self {
            name: String::new(),
            agent: DEFAULT_AGENT.to_string(),
            schedule: ScheduleDraft::default(),
            prompt: String::new(),
            reset_session: true,
        }
    }
}

impl Form {
    /// The trimmed values to create a run from, or `None` while the form holds
    /// something `/cron add` would refuse.
    ///
    /// `taken` is the names already scheduled, so a duplicate is the error
    /// state rather than a failed insert.
    fn draft(&self, taken: &[Card]) -> Option<CronRequest> {
        let id = self.name.trim();
        let agent = self.agent.trim();
        let prompt = self.prompt.trim();
        if !valid_job_id(id)
            || taken.iter().any(|card| card.row.id == id)
            || agent.is_empty()
            || prompt.is_empty()
            || self.schedule.problem(chrono::Utc::now()).is_some()
        {
            return None;
        }
        Some(CronRequest::Add {
            id: id.to_string(),
            agent: agent.to_string(),
            schedule: self.schedule.expression(),
            prompt: prompt.to_string(),
            reset_session: self.reset_session,
        })
    }
}

/// One stored run, as a card shows it.
#[derive(Debug, Clone)]
struct Card {
    /// The run.
    row: AppJob,
    /// The research item it updates, if it is a research schedule.
    research_item: Option<String>,
    /// Whether it belongs to the open project, so that its report can be opened.
    is_of_open_project: bool,
}

/// What the dialog holds while it is open.
#[derive(Debug, Clone)]
struct State {
    /// The stored runs as last read.
    rows: Vec<Card>,
    /// Why the runs could not be read, when the last read failed.
    problem: Option<String>,
    /// What the last request did, when it succeeded.
    message: Option<String>,
    /// Which view is up.
    view: View,
    /// The new-run form.
    form: Form,
    /// The agents the form's agent select offers, as read when the dialog was
    /// opened; never empty, so the field always names one agent.
    agents: Vec<String>,
    /// Set when the form is opened, until its first field takes the keyboard.
    focus: bool,
    /// When `rows` was last read, which paces the re-read the cards need so
    /// that a run the scheduler fired while the dialog was open shows up.
    read_at: Instant,
}

impl State {
    /// The state for `rows` and the agent roster, with the list view up and a
    /// blank form.
    fn new(rows: Vec<Card>, agents: Vec<String>) -> Self {
        Self {
            rows,
            problem: None,
            message: None,
            view: View::List,
            form: Form::default(),
            agents,
            focus: false,
            read_at: Instant::now(),
        }
    }

    /// The rows, or an empty list with the reason it could not be read.
    fn read(app: &App) -> (Vec<Card>, Option<String>) {
        match Self::cards(app) {
            Ok(rows) => (rows, None),
            Err(problem) => (Vec::new(), Some(problem)),
        }
    }

    /// A card for every stored run.
    fn cards(app: &App) -> Result<Vec<Card>, String> {
        let card = |row: AppJob| Card {
            research_item: parse_research_job_prompt(&row.prompt)
                .map(|(name, _)| name)
                .filter(|_| row.agent == RESEARCH_AGENT),
            is_of_open_project: same_folder(Path::new(&row.directory), &app.cwd_path),
            row,
        };
        let rows = app.scheduled_jobs()?.into_iter();
        let rows = rows.filter_map(|job| match job.definition {
            JobDefinition::App(row) => Some(row),
            JobDefinition::Config(_) => None,
        });
        Ok(rows.map(card).collect())
    }

    /// Re-read the stored runs once the card clock has come round, so a card
    /// says what the table says rather than what it said when the dialog opened.
    ///
    /// The dialog is the only reader of this table that stays open across a
    /// fire: the engine moves `next_due` and `last_fired` behind it, and a
    /// run it starts appears as a session. Without this the card keeps showing
    /// the instant it was opened at, so a schedule that is firing on time reads
    /// as "overdue" for ever, which is what it looked like when nothing but a
    /// pointer move re-read anything.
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
        self.read_at = Instant::now();
        match Self::cards(app) {
            Ok(rows) => self.rows = rows,
            Err(problem) => {
                tracing::warn!(problem, "Cron dialog could not re-read the scheduled runs");
            }
        }
    }
}

/// The egui memory slot of the dialog's state; present while it is open.
fn state_id() -> Id {
    Id::unique("codemason_cron_dialog")
}

/// The agents the form offers, as the names `/cron add` stores.
///
/// It is the roster the session cycles through, so a new run is asked of an agent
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

/// Open the dialog, listing the runs as they are stored now.
///
/// # Arguments
///
/// * `ctx` - the window's context.
/// * `app` - the App whose storage the rows and the agent roster are read from.
pub fn open(ctx: &egui::Context, app: &App) {
    let (rows, problem) = State::read(app);
    let mut state = State::new(rows, agent_roster(app));
    state.problem = problem;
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

/// Re-read the runs after the shell answered a request, and say what happened.
///
/// A success returns to the list with the message and a blank form, so the card
/// the request changed is on screen with what changed about it. A failure keeps
/// the view it was on - a refused create stays on the form with the reason, so
/// the fields are not lost - and records the reason in the error role.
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
    let (rows, problem) = State::read(app);
    state.rows = rows;
    state.agents = agent_roster(app);
    state.read_at = Instant::now();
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
    // A successful read clears the read error; a failed one is the problem.
    if state.problem.is_none() {
        state.problem = problem;
    }
    ctx.data_mut(|data| data.insert_temp(state_id(), state));
    ctx.request_repaint();
}

/// Draw the dialog while it is open.
///
/// # Arguments
///
/// * `ctx` - the frame's context.
/// * `app` - the App whose storage the cards are re-read from once the card
///   clock comes round, so a run the scheduler fired while the dialog was open
///   is on screen.
/// * `palette` - the colours.
///
/// # Returns
///
/// The request to run when the person answered an action this frame, else
/// `None`. The dialog stays open: the shell answers the request and calls
/// [`reload`], so several runs can be managed without reopening it.
#[must_use = "the request must be run"]
pub fn show(ctx: &egui::Context, app: &App, palette: &Palette) -> Option<CronRequest> {
    let mut state = ctx.data(|data| data.get_temp::<State>(state_id()))?;
    // The wait under each card is counted at the instant it is drawn, so the
    // dialog asks for its own frames: without this the window only redraws on
    // input and the counters stand still until the pointer moves.
    ctx.request_repaint_after(COUNTER_TICK);
    state.refresh_if_due(app);
    let mut request: Option<CronRequest> = None;
    let view = state.view.clone();
    let (modal, close) = material_modal_closable(
        ctx,
        palette,
        "codemason_cron_modal",
        CRON_TITLE,
        WIDTH,
        CLOSE,
        |ui| {
            message_lines(ui, palette, &state);
            match view {
                View::List => {
                    list_ui(ui, palette, &mut state, &mut request);
                }
                View::Create => {
                    create_ui(ui, palette, &mut state, &mut request);
                }
                View::ConfirmDelete(id) => {
                    confirm_ui(
                        ui,
                        palette,
                        &mut state,
                        DELETE_QUESTION,
                        &format!(
                            "`{id}` stops running and its prompt is removed. This cannot be undone."
                        ),
                        DELETE,
                        CronRequest::Delete(id),
                        &mut request,
                    );
                }
                View::ConfirmRun(id) => {
                    confirm_ui(
                        ui,
                        palette,
                        &mut state,
                        RUN_QUESTION,
                        RUN_DETAIL,
                        RUN_NOW,
                        CronRequest::Run(id),
                        &mut request,
                    );
                }
            }
        },
    );
    // The headline's X, Esc and a click outside are one action: leave the view
    // that is showing. A confirmation and the form return to the cards, and only
    // the cards themselves close the dialog, so a stray click cannot drop a
    // half-typed form.
    if matches!(request, Some(CronRequest::OpenReport(_))) {
        ctx.data_mut(|data| data.remove::<State>(state_id()));
        return request;
    }
    if request.is_none() && (close || modal.should_close()) {
        if state.view == View::List {
            ctx.data_mut(|data| data.remove::<State>(state_id()));
            return None;
        }
        state.view = View::List;
    }
    ctx.data_mut(|data| data.insert_temp(state_id(), state));
    request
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

/// The list view: one card per run, the empty state, and the action row.
///
/// The headline's X is the dialog's only close affordance, so the action row
/// holds just the form's opener.
fn list_ui(
    ui: &mut egui::Ui,
    palette: &Palette,
    state: &mut State,
    request: &mut Option<CronRequest>,
) {
    if state.rows.is_empty() {
        dialog_body(ui, palette, EMPTY_TEXT);
        ui.label(
            RichText::new(EMPTY_HINT)
                .size(text_size::SMALL)
                .color(rgb(palette.m3.on_surface_variant)),
        );
    } else {
        // The cards scroll on their own, so the action row under them is
        // reachable however many runs there are.
        let window = ui.ctx().content_rect().height();
        let height = (window * LIST_SHARE)
            .clamp(LIST_MIN_HEIGHT, LIST_MAX_HEIGHT)
            .min((window - CHROME).max(LIST_MIN_HEIGHT));
        // A card asking a question reports the view to show rather than
        // changing it, so the rows stay borrowed for reading while the cards
        // draw.
        let mut pending: Option<View> = None;
        egui::ScrollArea::vertical()
            .id_salt("codemason_cron_cards")
            .max_height(height)
            .show(ui, |ui| {
                for card in &state.rows {
                    card_ui(ui, palette, card, request, &mut pending);
                    ui.add_space(space::MD);
                }
            });
        if let Some(view) = pending {
            state.view = view;
        }
    }
    ui.add_space(space::SM);
    dialog_actions(ui, |ui| {
        if button(ui, palette, ButtonKind::Filled, None, NEW_RUN).clicked() {
            state.view = View::Create;
            // The first field takes the keyboard, so a name can be typed
            // without finding the field first.
            state.focus = true;
        }
    });
    ui.add_space(space::MD);
    crate::dialogs::material_hint(ui, palette, LIST_HINT);
}

/// One run as a Material card: what it is, when it runs, and its three actions.
///
/// Pause and Resume act at once - they are reversible and the card says what
/// changed. Run now and Delete ask first, so they report the confirmation to
/// show through `pending` rather than sending a request.
fn card_ui(
    ui: &mut egui::Ui,
    palette: &Palette,
    card: &Card,
    request: &mut Option<CronRequest>,
    pending: &mut Option<View>,
) {
    let m3 = &palette.m3;
    let row = &card.row;
    card_frame(CardKind::Outlined, palette).show(ui, |ui| {
        ui.set_width(ui.available_width());
        ui.horizontal(|ui| {
            ui.label(
                RichText::new(&row.id)
                    .size(text_size::BODY)
                    .strong()
                    .color(rgb(m3.on_surface)),
            );
            ui.with_layout(egui::Layout::right_to_left(Align::Center), |ui| {
                let (tone, label) = if row.enabled {
                    (BadgeTone::Success, LIVE_LABEL)
                } else {
                    (BadgeTone::Neutral, PAUSED_LABEL)
                };
                badge(ui, palette, tone, label);
                // A research schedule re-runs `/research update`, not an agent.
                if row.agent == RESEARCH_AGENT {
                    badge(ui, palette, BadgeTone::Secondary, RESEARCH_BADGE);
                }
            });
        });
        let now = chrono::Utc::now();
        // Every instant on the card is written at the reader's own clock, taken
        // at the run's next due time so a schedule across a daylight-saving
        // change reads at the wall clock it will fire at. The stored columns
        // stay UTC; only the words change.
        let zone = card_zone(row);
        ui.label(
            RichText::new(format!("{} - {}", schedule_summary(row, zone), row.agent))
                .size(text_size::SMALL)
                .color(rgb(m3.on_surface_variant)),
        );
        ui.label(
            RichText::new(due_summary(row, now, zone))
                .size(text_size::SMALL)
                .color(rgb(m3.on_surface_variant)),
        );
        ui.label(
            RichText::new(last_run_summary(row, zone))
                .size(text_size::SMALL)
                .color(rgb(m3.on_surface_variant)),
        );
        // A research schedule's prompt is the `/research update` it replays;
        // the item it updates says more, and its report is one click away.
        let preview = match &card.research_item {
            Some(name) => format!("Updates research/{name}"),
            None => prompt_summary(&row.prompt),
        };
        ui.label(
            RichText::new(preview)
                .size(text_size::SMALL)
                .italics()
                .color(rgb(m3.on_surface)),
        );
        ui.add_space(space::SM);
        // The session option is a property of the run, so it is drawn as the
        // tick box it is and acts at once - like Pause, it is reversible, and
        // the card that changes is on screen. It takes effect at the next run:
        // nothing is deleted now.
        let session = checkbox_row(
            ui,
            palette,
            row.reset_session,
            SESSION_LABEL,
            session_hint(row.reset_session),
        );
        if session.clicked() {
            *request = Some(CronRequest::SetResetSession {
                id: row.id.clone(),
                reset_session: !row.reset_session,
            });
        }
        ui.add_space(space::SM);
        // Right to left, so the first button added sits at the card's right
        // edge: Run now, then Pause/Resume, then the destructive Delete.
        crate::material::dialog::dialog_actions_wrapped(ui, |ui| {
            if button(ui, palette, ButtonKind::Text, None, DELETE).clicked() {
                *pending = Some(View::ConfirmDelete(row.id.clone()));
            }
            let (label, enabled) = if row.enabled {
                (PAUSE, false)
            } else {
                (RESUME, true)
            };
            if button(ui, palette, ButtonKind::Text, None, label).clicked() {
                *request = Some(CronRequest::SetEnabled {
                    id: row.id.clone(),
                    enabled,
                });
            }
            if button(ui, palette, ButtonKind::Tonal, None, RUN_NOW).clicked() {
                *pending = Some(View::ConfirmRun(row.id.clone()));
            }
            if let Some(name) = &card.research_item
                && card.is_of_open_project
                && button(ui, palette, ButtonKind::Text, None, OPEN_REPORT).clicked()
            {
                *request = Some(CronRequest::OpenReport(name.clone()));
            }
        });
    });
}

/// The form view: the `/cron add` options, and Create once they are usable.
///
/// Every field with a fixed set of values is chosen from that set - the agent
/// from the roster, the interval's unit from the grammar's units, the schedule's
/// form from the three the grammar has - so the schedule cannot be spelled in a
/// way `/cron add` refuses. Only the parts the chosen form needs are drawn: an
/// interval for the two repeating forms, a start time for the two that name one.
fn create_ui(
    ui: &mut egui::Ui,
    palette: &Palette,
    state: &mut State,
    request: &mut Option<CronRequest>,
) {
    let taken = state.rows.clone();
    let agents = state.agents.clone();
    let mut form = state.form.clone();
    let duplicate = taken.iter().any(|card| card.row.id == form.name.trim());
    let bad_name = !form.name.trim().is_empty() && (!valid_job_id(&form.name) || duplicate);
    let name = outlined_text_field(
        ui,
        palette,
        NAME_LABEL,
        &mut form.name,
        Some(NAME_HINT),
        bad_name,
    );
    if state.focus {
        name.request_focus();
        state.focus = false;
    }
    if bad_name {
        let reason = if duplicate {
            "A scheduled run already has this name."
        } else {
            "Use letters, digits, - _ or . only."
        };
        ui.label(
            RichText::new(format!("{reason} (at most {MAX_ID_LEN} characters)"))
                .size(text_size::SMALL)
                .color(palette.error),
        );
    }
    // The fields Enter may submit from, in the order they are drawn.
    let mut fields: Vec<Response> = vec![name];
    ui.add_space(space::LG);
    // The agent is one of the roster's names. The shown option is written back
    // every frame, so the field and the value a run is created from cannot
    // disagree - even if the roster changed under a form that was already open.
    let agent_names: Vec<&str> = agents.iter().map(String::as_str).collect();
    let mut agent_index = agents
        .iter()
        .position(|name| *name == form.agent)
        .unwrap_or(0);
    select(
        ui,
        palette,
        Id::unique("codemason_cron_form_agent"),
        AGENT_LABEL,
        &agent_names,
        &mut agent_index,
    );
    if let Some(chosen) = agents.get(agent_index) {
        form.agent = chosen.clone();
    }
    ui.add_space(space::LG);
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
        ui.horizontal(|ui| {
            let room = ui.available_width();
            // The unit sits beside the interval at a fixed width, and the
            // interval keeps at least MIN_INTERVAL however narrow the dialog is.
            let unit_width = UNIT_WIDTH.min((room - MIN_INTERVAL).max(MIN_INTERVAL));
            let interval_width = (room - unit_width - space::MD).max(MIN_INTERVAL);
            ui.allocate_ui_with_layout(
                egui::vec2(interval_width, text_field::HEIGHT),
                egui::Layout::left_to_right(egui::Align::Center),
                |ui| {
                    fields.push(outlined_text_field_with_id(
                        ui,
                        palette,
                        Id::unique("codemason_cron_form_interval"),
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
            select_sized(
                ui,
                palette,
                Id::unique("codemason_cron_form_unit"),
                UNIT_LABEL,
                unit_width,
                &units,
                &mut unit_index,
            );
            if let Some(unit) = DurationUnit::ALL.get(unit_index) {
                form.schedule.unit = *unit;
            }
        });
    }
    if form.schedule.kind.needs_start() {
        ui.add_space(space::SM);
        fields.push(outlined_text_field_with_id(
            ui,
            palette,
            Id::unique("codemason_cron_form_start"),
            START_LABEL,
            &mut form.schedule.start,
            Some(START_HINT),
            false,
        ));
    }
    // The schedule as `/cron add` will read it, or why the parts do not make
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
    ui.add_space(space::LG);
    let prompt_missing = form.prompt.trim().is_empty();
    fields.push(outlined_text_field_with_id(
        ui,
        palette,
        Id::unique("codemason_cron_form_prompt"),
        PROMPT_LABEL,
        &mut form.prompt,
        Some(PROMPT_HINT),
        prompt_missing,
    ));
    ui.add_space(space::LG);
    // The session option: one session per run, and this is what its history
    // means from one run to the next. It defaults to restarting, which is the
    // behaviour a run created by `/cron add` without `--keep-session` has.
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
    ui.add_space(space::LG);
    let draft = form.draft(&taken);
    let ready = draft.is_some();
    // Enter in any field submits, as `spec_create` does: each field is a
    // single-line editor, so Enter ends its edit rather than inserting a
    // newline. The selects and radio buttons are the keyboard's own stops and
    // are not asked here.
    let entered =
        fields.iter().any(Response::lost_focus) && ui.input(|i| i.key_pressed(egui::Key::Enter));
    dialog_actions(ui, |ui| {
        if button(ui, palette, ButtonKind::Text, None, BACK).clicked() {
            state.view = View::List;
            state.form = Form::default();
        }
        let create = ui
            .add_enabled_ui(ready, |ui| {
                button(ui, palette, ButtonKind::Filled, None, CREATE)
            })
            .inner;
        if (create.clicked() || entered)
            && let Some(draft) = draft
        {
            *request = Some(draft);
        }
    });
    ui.add_space(space::MD);
    crate::dialogs::material_hint(ui, palette, FORM_HINT);
    // Keep what was typed: the dialog is still open whatever the answer.
    if state.view != View::List {
        state.form = form;
    }
}

/// The confirmation views: the question, what it costs, and the two answers.
///
/// Cancel (or Esc) returns to the cards rather than closing the dialog: the
/// question is one step of managing the run set, and answering it "no" leaves
/// the reader where they were.
fn confirm_ui(
    ui: &mut egui::Ui,
    palette: &Palette,
    state: &mut State,
    question: &str,
    detail: &str,
    accept_label: &str,
    accept: CronRequest,
    request: &mut Option<CronRequest>,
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

//! What the workflow pane shows: one workflow run as a graph, a list of steps
//! and the details of one step.
//!
//! Everything a frontend draws is computed here, in [`RunView::new`], so that
//! it can happen off the draw thread. `App::refresh_workflow_pane` reads the
//! run and keeps the [`WorkflowPane`] current. What a person can do with the
//! run is a [`WorkflowPaneAction`], which `App::request_workflow_action` does.
//!
//! Dependencies: `codemason-agent` (run reports), `codemason-storage` (step
//! records), `codemason-workflow` (the file format and step positions).

use std::borrow::Cow;
use std::collections::BTreeMap;
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex, PoisonError};
use std::time::{Duration, Instant};

use codemason_agent::workflow::render::visible_line;
use codemason_agent::workflow::team_step::TeamPart;
use codemason_agent::workflow::{
    DisplayStatus, PartCount, RunHandle, RunHead, RunReport, WorkflowError,
};
use codemason_storage::{
    WorkflowPartRow, WorkflowPartStatus, WorkflowRunRow, WorkflowStepRow, WorkflowStepStatus,
};
use codemason_types::strutil::floor_char_boundary;
use codemason_workflow::items::item_text;
pub use codemason_workflow::{AnswerError, Exit, Field, FieldType, Link, answer_text};
use codemason_workflow::{Step, Workflow, condition_words, layout};
use tokio::task::JoinHandle;

/// How often a shown pane reads its run again. A run that another process
/// advances sends no events.
pub(crate) const WORKFLOW_PANE_REFRESH: Duration = Duration::from_secs(3);

/// The most bytes of a step's output that are shown.
const SHOWN_TEXT: usize = 32 * 1024;

/// The most bytes of an item, and of a reason, in the title of an item.
const TITLE_TEXT: usize = 200;

/// What the Workflow tab shows. Each side keeps its state while the other one is
/// shown.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum WorkflowSide {
    /// The workflow editor.
    #[default]
    Edit,
    /// A run.
    Run,
}

/// Where a step of a run stands.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum StepState {
    /// It has no attempt yet.
    NotStarted,
    /// Its runner is running it.
    Running,
    /// An approval that waits for a decision.
    Waiting,
    /// Its runner disappeared while running it.
    Interrupted,
    /// The run ended before it finished.
    Cancelled,
    /// It finished with this exit.
    Finished(Exit),
}

impl StepState {
    /// The text shown for the state; for a finished step, the exit's name.
    #[must_use]
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::NotStarted => "not started",
            Self::Running => "running",
            Self::Waiting => "waiting",
            Self::Interrupted => "interrupted",
            Self::Cancelled => "cancelled",
            Self::Finished(exit) => exit.as_str(),
        }
    }

    /// The state that `attempt` gives its step in a run that stands at `run`.
    fn of(attempt: &WorkflowStepRow, run: DisplayStatus) -> Self {
        match attempt.status {
            // Stored as running until someone resumes or cancels the run.
            WorkflowStepStatus::Running if run == DisplayStatus::Interrupted => Self::Interrupted,
            WorkflowStepStatus::Running => Self::Running,
            WorkflowStepStatus::Waiting => Self::Waiting,
            WorkflowStepStatus::Interrupted => Self::Interrupted,
            WorkflowStepStatus::Cancelled => Self::Cancelled,
            // An exit this build does not know must not look like a success.
            WorkflowStepStatus::Finished => Self::finished(attempt.exit.as_deref()),
        }
    }

    /// The state of the item `part` in a run that stands at `run`.
    fn of_item(part: &WorkflowPartRow, run: DisplayStatus) -> Self {
        match part.status {
            WorkflowPartStatus::Pending => Self::NotStarted,
            WorkflowPartStatus::Running if run == DisplayStatus::Interrupted => Self::Interrupted,
            WorkflowPartStatus::Running => Self::Running,
            WorkflowPartStatus::Interrupted => Self::Interrupted,
            WorkflowPartStatus::Cancelled => Self::Cancelled,
            WorkflowPartStatus::Finished => Self::finished(part.exit.as_deref()),
        }
    }

    fn finished(exit: Option<&str>) -> Self {
        Self::Finished(exit.and_then(Exit::parse).unwrap_or(Exit::Failed))
    }
}

/// One item of a For each step.
#[derive(Debug, Clone)]
pub struct ItemView {
    /// The item as stored, without its output.
    pub row: WorkflowPartRow,
    /// The item as its agent or command got it.
    pub text: String,
    /// Its number, the start of [`Self::text`] and, when it failed, why.
    pub title: String,
    /// Where it stands.
    pub state: StepState,
}

impl ItemView {
    fn new(row: &WorkflowPartRow, run: DisplayStatus) -> Self {
        // A part of a Team step says what it is; any other item is JSON text, and one
        // that cannot be read is shown as it is.
        let text = serde_json::from_str::<TeamPart>(&row.item).map_or_else(
            |_| {
                serde_json::from_str(&row.item)
                    .map_or_else(|_| row.item.clone(), |item| item_text(&item))
            },
            |part| team_part_text(&part),
        );
        let state = StepState::of_item(row, run);
        let mut title = format!("{} {}", row.number, beginning(&text));
        if state == StepState::Finished(Exit::Failed)
            && let Some(reason) = &row.reason
        {
            title = format!("{title}: {}", beginning(reason));
        }
        Self {
            row: row.clone(),
            text,
            title,
            state,
        }
    }
}

/// A part of a Team step as the text of its item: the leader, a teammate or a task.
fn team_part_text(part: &TeamPart) -> String {
    match part {
        TeamPart::Leader { agent } => format!("leader, agent {agent}"),
        TeamPart::Teammate { name, agent, .. } => format!("teammate {name}, agent {agent}"),
        TeamPart::Task { id, title, .. } => format!("task {id} {title}"),
    }
}

/// The part of `text` that a title has. What is behind it is seen in the details.
fn beginning(text: &str) -> &str {
    &text[..floor_char_boundary(text, TITLE_TEXT)]
}

/// Names one item of the shown run.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ItemKey {
    /// Id of the For each step.
    pub step: String,
    /// The attempt of the step.
    pub attempt: u32,
    /// Its place in the list, from 1.
    pub number: u32,
}

/// What a card says of `step` below its name: its type, or what a condition compares,
/// in words.
#[must_use]
pub fn card_kind(step: &Step) -> Cow<'static, str> {
    comparison(step).map_or(Cow::Borrowed(step.kind()), Cow::Owned)
}

/// What `step` compares, on one line; `None` unless it is a condition with a value.
fn comparison(step: &Step) -> Option<String> {
    match step {
        Step::Condition {
            value,
            field,
            compare,
            with,
        } if !value.is_empty() => {
            let words = condition_words(value, field.as_deref(), *compare, with);
            Some(visible_line(&words))
        }
        Step::Condition { .. }
        | Step::Agent { .. }
        | Step::Command { .. }
        | Step::Check { .. }
        | Step::Foreach { .. }
        | Step::Team { .. }
        | Step::Desktop { .. }
        | Step::Ask { .. }
        | Step::Approval { .. } => None,
    }
}

/// How far the items of a step are, such as `3 of 8, 1 failed`.
fn progress(count: PartCount) -> String {
    let done = format!("{} of {}", count.done, count.total);
    if count.failed == 0 {
        done
    } else {
        format!("{done}, {} failed", count.failed)
    }
}

/// One step of a shown run.
#[derive(Debug, Clone)]
pub struct StepView {
    /// Step id in the workflow.
    pub id: String,
    /// The step's type; `None` when the stored file cannot be parsed.
    pub kind: Option<&'static str>,
    /// Where the latest attempt stands.
    pub state: StepState,
    /// Every attempt, oldest first.
    pub attempts: Vec<WorkflowStepRow>,
    /// How far the items of the latest attempt are; `None` for a step without items.
    pub progress: Option<String>,
    /// What a condition compares, in words; `None` for any other step.
    pub comparison: Option<String>,
    /// What a form asks for; empty for any other step.
    pub fields: Vec<Field>,
    /// The items of each attempt of a For each step, in order.
    items: BTreeMap<u32, Vec<ItemView>>,
}

/// A link drawn between two steps.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct GraphLink {
    /// Id of the step it leaves.
    pub from: String,
    /// Id of the step it leads to.
    pub to: String,
    /// The exit that takes it and, for a repeat, the most attempts.
    pub label: String,
    /// Whether it leads back to a step that runs again.
    pub repeat: bool,
}

/// How a workflow is drawn.
#[derive(Debug, Clone, PartialEq)]
pub struct Graph {
    /// Position of every step by id, in points.
    pub positions: BTreeMap<String, [f64; 2]>,
    /// The links between the steps.
    pub links: Vec<GraphLink>,
}

impl Graph {
    /// The graph of `workflow`. Slow for a file with very many steps.
    pub(crate) fn new(workflow: &Workflow) -> Self {
        let links = workflow.links.iter().map(|link| GraphLink {
            from: link.from.clone(),
            to: link.to.clone(),
            label: link.on.as_str().to_string(),
            repeat: false,
        });
        let repeats = workflow.steps.iter().filter_map(|(id, step)| match step {
            Step::Check {
                repeat: Some(repeat),
                ..
            } => Some(GraphLink {
                from: id.clone(),
                to: repeat.from.clone(),
                label: format!(
                    "{}, max {}",
                    Exit::Contradicted.as_str(),
                    repeat.max_attempts
                ),
                repeat: true,
            }),
            Step::Check { repeat: None, .. }
            | Step::Agent { .. }
            | Step::Command { .. }
            | Step::Foreach { .. }
            | Step::Team { .. }
            | Step::Desktop { .. }
            | Step::Condition { .. }
            | Step::Ask { .. }
            | Step::Approval { .. } => None,
        });
        Self {
            positions: layout(workflow),
            links: links.chain(repeats).collect(),
        }
    }
}

/// One asking of a form, whose draft is kept.
#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord)]
pub struct FormKey {
    /// The session of the run.
    pub run: String,
    /// Id of the step.
    pub step: String,
    /// The attempt that asks.
    pub attempt: u32,
}

/// What is typed in forms that are not sent yet, by the names of their fields. Only what
/// differs from what a field holds at first, so a form without any is not in it.
pub type FormDrafts = BTreeMap<FormKey, BTreeMap<String, String>>;

/// What a person can do with the shown run.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum WorkflowPaneAction {
    /// Approve a waiting step.
    Approve {
        /// Id of the step.
        step: String,
        /// The attempt whose question was shown. Refused when another one waits.
        attempt: u32,
        /// What later steps read as its output; can be empty.
        note: String,
    },
    /// Reject a waiting step.
    Reject {
        /// Id of the step.
        step: String,
        /// The attempt whose question was shown. Refused when another one waits.
        attempt: u32,
        /// What later steps read as its output; can be empty.
        note: String,
    },
    /// Send the answers of a form that waits.
    Answer {
        /// Id of the step.
        step: String,
        /// The attempt whose form was shown. Refused when another one waits.
        attempt: u32,
        /// What was typed, by the names of the fields; one that is not here has what it
        /// holds at first.
        typed: BTreeMap<String, String>,
    },
    /// Decline to fill in a form that waits.
    Decline {
        /// Id of the step.
        step: String,
        /// The attempt whose form was shown. Refused when another one waits.
        attempt: u32,
    },
    /// Stop the run.
    Cancel,
    /// Continue an interrupted run. Its unfinished steps run again.
    Resume,
}

/// A run, ready to be drawn.
#[derive(Debug, Clone)]
pub struct RunView {
    /// The run as stored.
    pub report: RunReport,
    /// Whether the run belongs to the folder of the focused session, or to a job,
    /// whose runs go by the rules of their own folder. Any other run can only be
    /// looked at.
    pub own_folder: bool,
    /// Every step in run order. When the stored file cannot be parsed, only
    /// the steps that have started, in the order they did.
    pub steps: Vec<StepView>,
    /// The drawing, or why the stored file cannot be drawn.
    pub graph: Result<Graph, String>,
}

impl RunView {
    /// Build the view of a run.
    ///
    /// Parses the stored workflow and arranges its steps, so it does not
    /// belong on a draw thread.
    ///
    /// # Arguments
    ///
    /// * `report` - the run and its attempts.
    /// * `own_folder` - see [`Self::own_folder`].
    #[must_use]
    pub fn new(report: RunReport, own_folder: bool) -> Self {
        let workflow = Workflow::parse(&report.run.source);
        let mut steps: Vec<StepView> = match &workflow {
            Ok(workflow) => workflow
                .step_order()
                .into_iter()
                .map(|id| StepView::not_started(id, workflow.steps.get(id)))
                .collect(),
            Err(_) => Vec::new(),
        };
        for attempt in &report.steps {
            let known = steps.iter().position(|step| step.id == attempt.step);
            let at = known.unwrap_or_else(|| {
                steps.push(StepView::not_started(&attempt.step, None));
                steps.len() - 1
            });
            steps[at].attempts.push(attempt.clone());
        }
        for step in &mut steps {
            step.attempts.sort_by_key(|attempt| attempt.attempt);
            if let Some(latest) = step.attempts.last() {
                step.state = StepState::of(latest, report.status);
                let count = report.part_count(&step.id, latest.attempt);
                step.progress = count.map(progress);
            }
        }
        for part in &report.parts {
            if let Some(step) = steps.iter_mut().find(|step| step.id == part.step) {
                let items = step.items.entry(part.attempt).or_default();
                items.push(ItemView::new(part, report.status));
            }
        }
        Self {
            report,
            own_folder,
            steps,
            graph: workflow
                .map(|workflow| Graph::new(&workflow))
                .map_err(|e| e.to_string()),
        }
    }

    /// Whether the run has `item`.
    fn has(&self, item: &ItemKey) -> bool {
        let step = self.steps.iter().find(|step| step.id == item.step);
        let mut items = step
            .map_or(&[][..], |step| step.items_of(item.attempt))
            .iter();
        items.any(|it| it.row.number == item.number)
    }

    /// Whether the run has not ended and one of its steps waits for an approval.
    fn waits(&self) -> bool {
        self.is_unfinished() && self.steps.iter().any(|it| it.state == StepState::Waiting)
    }

    const fn is_unfinished(&self) -> bool {
        match self.report.status {
            DisplayStatus::Running | DisplayStatus::Waiting | DisplayStatus::Interrupted => true,
            DisplayStatus::Completed | DisplayStatus::Failed | DisplayStatus::Cancelled => false,
        }
    }

    /// Whether `action` can be done with the run as it was read. One without
    /// [`Self::own_folder`] can only be looked at.
    #[must_use]
    pub fn allows(&self, action: &WorkflowPaneAction) -> bool {
        let status = self.report.status;
        let possible = match action {
            WorkflowPaneAction::Approve { step, .. } | WorkflowPaneAction::Reject { step, .. } => {
                self.waits_for(step) && !self.is_form(step)
            }
            WorkflowPaneAction::Answer { step, .. } | WorkflowPaneAction::Decline { step, .. } => {
                self.waits_for(step) && self.is_form(step)
            }
            WorkflowPaneAction::Cancel => true,
            WorkflowPaneAction::Resume => status == DisplayStatus::Interrupted,
        };
        self.own_folder && self.is_unfinished() && possible
    }

    /// Whether the step `id` waits for a person, as far as the run was read.
    #[must_use]
    pub fn waits_for(&self, id: &str) -> bool {
        let mut steps = self.steps.iter();
        self.is_unfinished() && steps.any(|step| step.id == id && step.state == StepState::Waiting)
    }

    /// Whether the step `id` is a form.
    fn is_form(&self, id: &str) -> bool {
        let mut steps = self.steps.iter();
        steps.any(|step| step.id == id && !step.fields.is_empty())
    }

    /// Whether this is the run and the attempt that `draft` was typed for, and it
    /// still waits.
    pub(crate) fn still_asks(&self, draft: &FormKey) -> bool {
        let attempt = |step: &StepView| step.attempts.last().map(|latest| latest.attempt);
        let mut steps = self.steps.iter();
        self.report.run.run_session_id == draft.run
            && self.waits_for(&draft.step)
            && steps.any(|step| step.id == draft.step && attempt(step) == Some(draft.attempt))
    }

    /// The step to show first: the first that waits, else the first that
    /// runs, else the first.
    fn step_to_select(&self) -> Option<&StepView> {
        let first = |state| self.steps.iter().find(move |step| step.state == state);
        first(StepState::Waiting)
            .or_else(|| first(StepState::Running))
            .or_else(|| self.steps.first())
    }
}

impl StepView {
    fn not_started(id: &str, step: Option<&Step>) -> Self {
        Self {
            id: id.to_string(),
            kind: step.map(Step::kind),
            state: StepState::NotStarted,
            attempts: Vec::new(),
            progress: None,
            comparison: step.and_then(comparison),
            fields: match step {
                Some(Step::Ask { fields, .. }) => fields.clone(),
                _ => Vec::new(),
            },
            items: BTreeMap::new(),
        }
    }

    /// The items of `attempt`, in order; none for a step without items.
    #[must_use]
    pub fn items_of(&self, attempt: u32) -> &[ItemView] {
        self.items.get(&attempt).map_or(&[], Vec::as_slice)
    }
}

/// The part of `text` that is shown: at most 32 KB (32768 bytes), cut at a
/// character.
///
/// # Returns
///
/// The part, and whether anything was cut off.
#[must_use]
pub fn shown_text(text: &str) -> (&str, bool) {
    let shown = &text[..floor_char_boundary(text, SHOWN_TEXT)];
    (shown, shown.len() < text.len())
}

/// A finished read of the pane.
#[derive(Debug)]
pub(crate) struct PaneRead {
    /// The run that was asked for; `None` for the newest of `folder`.
    pub(crate) asked: Option<String>,
    /// [`WorkflowPane::is_opened`] when the read started.
    pub(crate) is_opened: bool,
    /// The folder of the session that was focused.
    pub(crate) folder: PathBuf,
    /// The newest runs, or why they could not be read.
    pub(crate) runs: Result<Vec<RunHead>, String>,
    /// The run, `None` when `folder` has none, or why it could not be read.
    pub(crate) run: Result<Option<RunView>, String>,
    /// The item that was selected, with its output.
    pub(crate) item: Option<ItemOutput>,
}

/// What is known of the output of the selected item.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ItemText {
    /// It is not read yet.
    NotRead,
    /// The item has not ended.
    Nothing,
    /// All that it wrote.
    Text(Arc<str>),
}

/// What an item wrote, as last read.
#[derive(Debug, Clone)]
pub(crate) struct ItemOutput {
    pub(crate) item: ItemKey,
    /// Shared, so that a frame does not copy it. `None` before the item has ended.
    pub(crate) text: Option<Arc<str>>,
}

/// What the app has to do once an action has succeeded.
#[derive(Debug)]
pub(crate) enum ActionResult {
    /// Nothing: the run's events tell the rest.
    Done,
    /// This process advances the run now, so the run must be followed.
    Continued(RunHandle, Box<WorkflowRunRow>),
    /// Nobody advances the run any more, and no event has to tell so.
    Stopped,
}

/// An action that runs, or whose result is not adopted yet.
#[derive(Debug)]
pub(crate) struct RunningAction {
    /// Id of the run it was requested for.
    pub(crate) run_id: String,
    /// The session of that run.
    pub(crate) run_session: String,
    /// The session that was focused.
    pub(crate) viewer: String,
    /// Whether it can make this process continue the run.
    pub(crate) continues: bool,
    /// Whether the run was seen to end since.
    pub(crate) run_ended: bool,
    /// The note of a decision.
    pub(crate) note: Option<String>,
    /// Does it. Gives a line about what was done.
    pub(crate) task: JoinHandle<Result<(String, ActionResult), WorkflowError>>,
}

/// An action that has ended, while what is shown can be older than its end.
#[derive(Debug)]
pub(crate) struct EndedAction {
    /// Id of the run it was done on.
    pub(crate) run_id: String,
    /// Whether a read has started since. There is one read at a time, so the
    /// next one to land is that read or a later one.
    pub(crate) read_since: bool,
}

/// The state of the workflow pane.
#[derive(Debug, Default)]
pub struct WorkflowPane {
    /// Whether the run is on screen: the Workflow tab is in front and shows it.
    /// A hidden pane reads nothing.
    pub shown: bool,
    /// Set when someone asks for the pane, which can be shown behind another
    /// one. Taken with [`App::take_workflow_tab_request`].
    ///
    /// [`App::take_workflow_tab_request`]: crate::app::App::take_workflow_tab_request
    pub raise: bool,
    /// Set as well when a person has just asked, so that it gets the keyboard.
    pub asked_for: bool,
    /// The 20 newest runs of every folder, newest first.
    pub runs: Vec<RunHead>,
    /// The run to show. `None` until a read has picked one of the focused
    /// session's folder: the newest one, or as long as nobody has opened a run
    /// the newest one in progress.
    pub selected_run: Option<String>,
    /// Whether a run was opened or chosen since the app has started.
    pub(crate) is_opened: bool,
    /// Whether a read has landed since then.
    has_looked: bool,
    /// The selected run as last read.
    pub run: Option<RunView>,
    /// Whether [`Self::run`] waits for an approval: as it was read, or as the app was
    /// told since. Nothing is told of a run that waited before the app was started,
    /// nor of a decision in another process.
    pub(crate) run_waits: bool,
    /// Id of the selected step. Private, so that every change of it goes
    /// through [`Self::select_step`].
    selected_step: Option<String>,
    /// The selected item of that step.
    selected_item: Option<ItemKey>,
    /// The output of an item that is or was selected.
    item_output: Option<ItemOutput>,
    /// The note typed for a decision about the selected step.
    pub note: String,
    /// Why the last read failed. The next successful read clears it.
    pub error: Option<String>,
    /// Why the last read could not refresh [`Self::runs`]. The run itself can
    /// have been read all the same. The next read of the list clears it.
    pub list_error: Option<String>,
    /// Why the last action failed. Kept through reads, until the next action
    /// or until another run is selected.
    pub action_error: Option<String>,
    /// When the last read started. Public so that a test can move it back
    /// instead of waiting for the next read.
    #[doc(hidden)]
    pub read_at: Option<Instant>,
    /// The folder the last read was made for.
    pub(crate) read_folder: PathBuf,
    /// Something changed since the last read started.
    pub(crate) read_again: bool,
    /// Where a read leaves its result. The read holds a clone until then.
    pub(crate) slot: Arc<Mutex<Option<PaneRead>>>,
    /// The action in flight. There is one at a time.
    pub(crate) action: Option<RunningAction>,
    /// The last action, until a read that started after it has succeeded.
    pub(crate) ended_action: Option<EndedAction>,
}

impl WorkflowPane {
    /// Id of the selected step.
    #[must_use]
    pub fn selected_step(&self) -> Option<&str> {
        self.selected_step.as_deref()
    }

    /// Select a step. The note belongs to the step it was typed for, so
    /// selecting another one clears it.
    ///
    /// # Arguments
    ///
    /// * `step` - the step's id; `None` for no step.
    pub fn select_step(&mut self, step: Option<String>) {
        if self.selected_step == step {
            return;
        }
        if self.selected_step.is_some() {
            self.note.clear();
        }
        self.selected_step = step;
        self.select_item(None);
    }

    /// The selected item of the selected step.
    #[must_use]
    pub const fn selected_item(&self) -> Option<&ItemKey> {
        self.selected_item.as_ref()
    }

    /// Select an item of the selected step, whose output is read next.
    ///
    /// # Arguments
    ///
    /// * `item` - the item; `None` for no item.
    pub fn select_item(&mut self, item: Option<ItemKey>) {
        if self.selected_item == item {
            return;
        }
        self.read_again |= item.is_some();
        self.selected_item = item;
        self.item_output = None;
    }

    /// What the selected item wrote.
    #[must_use]
    pub fn item_output(&self) -> ItemText {
        match &self.item_output {
            None => ItemText::NotRead,
            Some(ItemOutput { text: None, .. }) => ItemText::Nothing,
            Some(ItemOutput {
                text: Some(text), ..
            }) => ItemText::Text(Arc::clone(text)),
        }
    }

    /// Whether a read has looked for the run to show, so that without one there
    /// is none.
    #[must_use]
    pub const fn has_looked(&self) -> bool {
        self.has_looked
    }

    /// Whether a person has opened a run, or has asked for the newest and it is not
    /// known yet whether there is one. One that a read has chosen by itself does not
    /// count.
    pub(crate) const fn has_opened_run(&self) -> bool {
        self.is_opened && (self.selected_run.is_some() || !self.has_looked)
    }

    /// Whether a read is on its way or waits to be adopted by
    /// `App::refresh_workflow_pane`.
    #[must_use]
    pub fn is_reading(&self) -> bool {
        Arc::strong_count(&self.slot) > 1
            || self
                .slot
                .lock()
                .unwrap_or_else(PoisonError::into_inner)
                .is_some()
    }

    /// Kill the action in flight, as a panic would, for a test.
    #[doc(hidden)]
    pub fn fail_action(&self) {
        if let Some(action) = &self.action {
            action.task.abort();
        }
    }

    /// Whether the shown run was read before the last action on it ended.
    pub(crate) fn is_outdated(&self) -> bool {
        self.ended_action
            .as_ref()
            .zip(self.run.as_ref())
            .is_some_and(|(ended, view)| ended.run_id == view.report.run.id)
    }

    /// The session that shows the run in `run_session` while an action may be
    /// continuing it. The run can report and ask before its handle is adopted.
    pub(crate) fn continuing_viewer(&self, run_session: &str) -> Option<&str> {
        self.action
            .as_ref()
            .filter(|action| action.continues && action.run_session == run_session)
            .map(|action| action.viewer.as_str())
    }

    /// Remember that the run in `run_session` has ended, so that a handle of
    /// it that is adopted later is not followed.
    pub(crate) fn note_run_end(&mut self, run_session: &str) {
        if let Some(action) = &mut self.action
            && action.run_session == run_session
        {
            action.run_ended = true;
        }
    }

    /// Remember whether the run in `run_session` waits, if that is the one shown.
    pub(crate) fn note_whether_run_waits(&mut self, run_session: &str, waits: bool) {
        let shown = self.run.as_ref().map(|view| &view.report.run);
        if shown.is_some_and(|run| run.run_session_id == run_session) {
            self.run_waits = waits;
        }
    }

    /// When a shown pane reads next, with a session of `folder` focused;
    /// `None` while it is hidden.
    pub(crate) fn next_read(&self, folder: &Path) -> Option<Instant> {
        if !self.shown {
            return None;
        }
        Some(match self.read_at {
            Some(at) if !self.read_again && self.read_folder == folder => {
                at + WORKFLOW_PANE_REFRESH
            }
            Some(_) | None => Instant::now(),
        })
    }

    /// Forget the shown run and select `run` instead.
    pub(crate) fn select(&mut self, run: Option<String>) {
        self.selected_run = run;
        self.is_opened = true;
        self.has_looked = false;
        self.run = None;
        self.run_waits = false;
        self.selected_step = None;
        self.selected_item = None;
        self.item_output = None;
        self.note.clear();
        self.error = None;
        self.action_error = None;
        self.read_again = true;
    }

    /// Show what `read` found, unless something else was selected since it
    /// started or a session of another `folder` is focused now.
    pub(crate) fn adopt(&mut self, read: PaneRead, folder: &Path) {
        let is_same_run = read.asked == self.selected_run;
        if !is_same_run || read.is_opened != self.is_opened || read.folder != folder {
            self.read_again = true;
            return;
        }
        self.has_looked = true;
        self.list_error = match read.runs {
            Ok(runs) => {
                self.runs = runs;
                None
            }
            Err(e) => Some(e),
        };
        let run = match read.run {
            Ok(run) => run,
            Err(e) => {
                self.error = Some(e);
                return;
            }
        };
        self.error = None;
        self.ended_action.take_if(|ended| ended.read_since);
        if let Some(run) = &run {
            // The full id: what was asked for can be only its start.
            self.selected_run = Some(run.report.run.id.clone());
            let selected = self.selected_step.as_deref();
            if !run.steps.iter().any(|step| Some(&*step.id) == selected) {
                self.select_step(run.step_to_select().map(|step| step.id.clone()));
            }
            // A resume moves the items to the next attempt.
            if self.selected_item.as_ref().is_some_and(|it| !run.has(it)) {
                self.select_item(None);
            }
        }
        // Another one can be selected by now.
        if let Some(item) = read.item
            && self.selected_item.as_ref() == Some(&item.item)
        {
            self.item_output = Some(item);
        }
        // What changed since the read started is newer, and is read next.
        if !self.read_again {
            self.run_waits = run.as_ref().is_some_and(RunView::waits);
        }
        self.run = run;
    }
}

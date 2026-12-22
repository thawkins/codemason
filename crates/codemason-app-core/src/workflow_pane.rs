//! What the workflow pane shows: one workflow run as a graph, a list of steps
//! and the details of one step.
//!
//! Everything a frontend draws is computed here, in [`RunView::new`], so that
//! it can happen off the draw thread. `App::refresh_workflow_pane` reads the
//! run and keeps the [`WorkflowPane`] current.
//!
//! Dependencies: `codemason-agent` (run reports), `codemason-storage` (step
//! records), `codemason-workflow` (the file format and step positions).

use std::collections::BTreeMap;
use std::path::PathBuf;
use std::sync::{Arc, Mutex, PoisonError};
use std::time::{Duration, Instant};

use codemason_agent::workflow::{DisplayStatus, RunHead, RunReport};
use codemason_storage::{WorkflowStepRow, WorkflowStepStatus};
use codemason_types::strutil::floor_char_boundary;
use codemason_workflow::{Exit, Step, Workflow, layout};

/// How often a shown pane reads its run again. A run that another process
/// advances sends no events.
pub(crate) const WORKFLOW_PANE_REFRESH: Duration = Duration::from_secs(3);

/// The most bytes of a step's output that are shown.
const SHOWN_TEXT: usize = 32 * 1024;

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
            WorkflowStepStatus::Finished => Self::Finished(
                attempt
                    .exit
                    .as_deref()
                    .and_then(Exit::parse)
                    .unwrap_or(Exit::Failed),
            ),
        }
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
    fn new(workflow: &Workflow) -> Self {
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
            | Step::Approval { .. } => None,
        });
        Self {
            positions: layout(workflow),
            links: links.chain(repeats).collect(),
        }
    }
}

/// A run, ready to be drawn.
#[derive(Debug, Clone)]
pub struct RunView {
    /// The run as stored.
    pub report: RunReport,
    /// Whether the run belongs to the folder of the focused session. Any other
    /// run can only be looked at.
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
                .map(|id| StepView::not_started(id, workflow.steps.get(id).map(Step::kind)))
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
    fn not_started(id: &str, kind: Option<&'static str>) -> Self {
        Self {
            id: id.to_string(),
            kind,
            state: StepState::NotStarted,
            attempts: Vec::new(),
        }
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
    /// The folder of the session that was focused.
    pub(crate) folder: PathBuf,
    /// The newest runs; `None` when they could not be read.
    pub(crate) runs: Option<Vec<RunHead>>,
    /// The run, `None` when `folder` has none, or why it could not be read.
    pub(crate) run: Result<Option<RunView>, String>,
}

/// The state of the workflow pane.
#[derive(Debug, Default)]
pub struct WorkflowPane {
    /// Whether the pane is on screen. A hidden pane reads nothing.
    pub shown: bool,
    /// The 20 newest runs of every folder, newest first.
    pub runs: Vec<RunHead>,
    /// The run to show. `None` until the first read has picked the newest run
    /// of the focused session's folder.
    pub selected_run: Option<String>,
    /// The selected run as last read.
    pub run: Option<RunView>,
    /// Id of the selected step.
    pub selected_step: Option<String>,
    /// The note typed for a decision.
    pub note: String,
    /// Why the last read or action failed.
    pub error: Option<String>,
    /// When the last read started. Public so that a test can move it back
    /// instead of waiting for the next read.
    #[doc(hidden)]
    pub read_at: Option<Instant>,
    /// Something changed since the last read started.
    pub(crate) read_again: bool,
    /// Where a read leaves its result. The read holds a clone until then.
    pub(crate) slot: Arc<Mutex<Option<PaneRead>>>,
}

impl WorkflowPane {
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

    /// When a shown pane reads next; `None` while it is hidden.
    pub(crate) fn next_read(&self) -> Option<Instant> {
        if !self.shown {
            return None;
        }
        Some(match self.read_at {
            Some(at) if !self.read_again => at + WORKFLOW_PANE_REFRESH,
            Some(_) | None => Instant::now(),
        })
    }

    /// Forget the shown run and select `run` instead.
    pub(crate) fn select(&mut self, run: Option<String>) {
        self.selected_run = run;
        self.run = None;
        self.selected_step = None;
        self.note.clear();
        self.error = None;
        self.read_again = true;
    }

    /// Show what `read` found, unless something else was selected since it
    /// started or a session of another `folder` is focused now.
    pub(crate) fn adopt(&mut self, read: PaneRead, folder: &std::path::Path) {
        if read.asked != self.selected_run || read.folder != folder {
            self.read_again = true;
            return;
        }
        if let Some(runs) = read.runs {
            self.runs = runs;
        }
        let run = match read.run {
            Ok(run) => run,
            Err(e) => {
                self.error = Some(e);
                return;
            }
        };
        self.error = None;
        if let Some(run) = &run {
            // The full id: what was asked for can be only its start.
            self.selected_run = Some(run.report.run.id.clone());
            let selected = self.selected_step.as_deref();
            if !run.steps.iter().any(|step| Some(&*step.id) == selected) {
                self.selected_step = run.step_to_select().map(|step| step.id.clone());
            }
        }
        self.run = run;
    }
}

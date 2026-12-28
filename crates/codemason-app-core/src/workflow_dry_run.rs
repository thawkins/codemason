//! The dry run of the open workflow, and what is selected in it.
//!
//! A [`DryRunView`] is what a person walks through instead of editing: the path
//! that they have chosen so far and the row of it that is looked at. It is pure
//! state, and nothing is started by it. A
//! [`Document`](crate::workflow_editor::Document) holds it, so that it ends with
//! the document; the `App` starts, changes and closes it.
//!
//! Dependencies: `codemason-workflow` (the path that a real run would take).

use std::sync::Arc;

pub use codemason_workflow::{DryEnd, DryRun, DryStep};
use codemason_workflow::{Exit, Workflow};

/// What is selected in a dry run: a row of its path, or a step on the canvas.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Shown {
    /// The choice at this index of the path. It shows the step as it was then: take
    /// the step's text and attempt from [`DryRunView::shown_run`].
    Choice(usize),
    /// A step as it is now.
    Step(String),
}

/// A dry run that is open, with what is selected in it.
#[derive(Debug)]
pub struct DryRunView {
    /// The workflow that is walked, as it was when the dry run began.
    workflow: Arc<Workflow>,
    run: DryRun,
    /// Always something that `run` has.
    shown: Option<Shown>,
    /// While a choice is selected, `run` as it was before it. Kept, because each
    /// frame shows it, and it is worked out from all the choices before it.
    before: Option<DryRun>,
}

impl DryRunView {
    /// A dry run of `workflow` at its beginning, with the first open step selected.
    ///
    /// # Arguments
    ///
    /// * `workflow` - a workflow without errors.
    pub(crate) fn new(workflow: Workflow) -> Self {
        let workflow = Arc::new(workflow);
        let mut view = Self {
            run: DryRun::new(Arc::clone(&workflow)),
            workflow,
            shown: None,
            before: None,
        };
        view.select_first_open();
        view
    }

    /// The path so far, and where each step stands.
    #[must_use]
    pub const fn run(&self) -> &DryRun {
        &self.run
    }

    /// The run that the selection is shown in: for a choice as it was before that,
    /// else as it is now.
    #[must_use]
    pub fn shown_run(&self) -> &DryRun {
        self.before.as_ref().unwrap_or(&self.run)
    }

    /// The workflow that is walked.
    #[must_use]
    pub fn workflow(&self) -> &Workflow {
        &self.workflow
    }

    /// What is selected. `None` at the end, until something is selected.
    #[must_use]
    pub const fn shown(&self) -> Option<&Shown> {
        self.shown.as_ref()
    }

    /// The step of what is selected.
    #[must_use]
    pub fn shown_step(&self) -> Option<&str> {
        match self.shown.as_ref()? {
            Shown::Choice(index) => {
                let choice = self.run.choices().get(*index)?;
                Some(&choice.step)
            }
            Shown::Step(step) => Some(step),
        }
    }

    /// Select something. What this dry run does not have is ignored.
    ///
    /// # Arguments
    ///
    /// * `shown` - a row of [`Self::path`], or any step of the workflow.
    pub fn select(&mut self, shown: Shown) {
        let exists = match &shown {
            Shown::Choice(index) => *index < self.run.choices().len(),
            Shown::Step(step) => self.workflow.steps.contains_key(step),
        };
        if exists {
            self.show(Some(shown));
        }
    }

    /// Select what a press on the card of `step` means: the step if it is open or
    /// has not run, else its last choice.
    ///
    /// # Arguments
    ///
    /// * `step` - its id. An unknown one is ignored.
    pub fn select_step(&mut self, step: &str) {
        let last = self.run.choices().iter().rposition(|it| it.step == step);
        let shown = match last {
            Some(index) if !self.run.open_steps().contains(&step) => Shown::Choice(index),
            Some(_) | None => Shown::Step(step.to_string()),
        };
        self.select(shown);
    }

    /// Choose how the selected step ends, and select the first open step.
    ///
    /// # Arguments
    ///
    /// * `exit` - the result.
    ///
    /// # Returns
    ///
    /// Whether it was chosen. Nothing has changed when it was not: an earlier choice
    /// or a step that is not open is selected, or the step cannot end like that.
    pub fn choose(&mut self, exit: Exit) -> bool {
        let Some(Shown::Step(step)) = &self.shown else {
            return false;
        };
        if self.run.choose(step, exit).is_err() {
            return false;
        }
        self.select_first_open();
        true
    }

    /// Take back the last choice, and select the step that it was made for.
    ///
    /// # Returns
    ///
    /// Whether there was one.
    pub fn back(&mut self) -> bool {
        let Some((last, before)) = self.run.choices().split_last() else {
            return false;
        };
        let shown = Shown::Step(last.step.clone());
        self.run = self.run.after(before.len());
        self.show(Some(shown));
        true
    }

    /// Go back to the beginning.
    pub fn restart(&mut self) {
        self.run = self.run.after(0);
        self.select_first_open();
    }

    /// The path: every choice, then every open step.
    #[must_use]
    pub fn path(&self) -> Vec<Shown> {
        let choices = (0..self.run.choices().len()).map(Shown::Choice);
        let open = self.run.open_steps().into_iter();
        choices
            .chain(open.map(|step| Shown::Step(step.to_string())))
            .collect()
    }

    /// Select the first open step, or nothing at the end.
    fn select_first_open(&mut self) {
        let first = self.run.open_steps().first().map(ToString::to_string);
        self.show(first.map(Shown::Step));
    }

    /// Have `shown` selected, which `run` has.
    fn show(&mut self, shown: Option<Shown>) {
        self.before = match shown {
            Some(Shown::Choice(index)) => Some(self.run.after(index)),
            Some(Shown::Step(_)) | None => None,
        };
        self.shown = shown;
    }
}

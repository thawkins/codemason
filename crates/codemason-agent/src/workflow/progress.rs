//! What is known of a run at one moment: the workflow, its inputs and the
//! results so far.
//!
//! The runner builds it up while a run advances; a report rebuilds it from the
//! stored records. Both fill templates through it, so a person who is asked to
//! approve reads the same text before and after a restart.
//!
//! Dependencies: `codemason-workflow` (rules and templates),
//! `codemason-storage` (run records).

use std::collections::BTreeMap;
use std::sync::Arc;

use anyhow::{Context, anyhow};
use codemason_storage::{WorkflowRunRow, WorkflowStepRow};
use codemason_workflow::{
    Exit, OutputView, Reference, RunState, Step, Workflow, references, render, skipped_output,
};

/// A run, as far as its finished steps were fed to it.
pub(super) struct Progress {
    pub(super) workflow: Arc<Workflow>,
    inputs: BTreeMap<String, String>,
    pub(super) state: RunState,
    /// Finish order of the last step fed to `state`.
    pub(super) last_order: i64,
    /// The last finished attempt of each step.
    pub(super) latest: BTreeMap<String, WorkflowStepRow>,
}

impl Progress {
    /// A run of `workflow` with nothing finished.
    pub(super) fn new(workflow: Arc<Workflow>, inputs: BTreeMap<String, String>) -> Self {
        Self {
            state: RunState::new(Arc::clone(&workflow)),
            workflow,
            inputs,
            last_order: 0,
            latest: BTreeMap::new(),
        }
    }

    /// The stored run `run` with nothing finished yet.
    ///
    /// # Errors
    ///
    /// When the stored workflow or inputs cannot be read.
    pub(super) fn from_run(run: &WorkflowRunRow) -> anyhow::Result<Self> {
        let workflow = Workflow::parse(&run.source).context("cannot read the stored workflow")?;
        let inputs =
            serde_json::from_str(&run.inputs_json).context("cannot read the stored inputs")?;
        Ok(Self::new(Arc::new(workflow), inputs))
    }

    /// The stored run `run` with every finished attempt of `steps` fed to it.
    ///
    /// # Errors
    ///
    /// When the stored records cannot be read or do not fit together.
    pub(super) fn replay(run: &WorkflowRunRow, steps: &[WorkflowStepRow]) -> anyhow::Result<Self> {
        let mut finished: Vec<&WorkflowStepRow> = steps
            .iter()
            .filter(|row| row.finish_order.is_some())
            .collect();
        finished.sort_by_key(|row| row.finish_order);
        let mut progress = Self::from_run(run)?;
        for row in finished {
            progress.apply(row.clone())?;
        }
        Ok(progress)
    }

    /// Feed the next finished step, in finish order.
    ///
    /// # Errors
    ///
    /// When the result does not fit the workflow.
    pub(super) fn apply(&mut self, row: WorkflowStepRow) -> anyhow::Result<()> {
        let exit = row
            .exit
            .as_deref()
            .and_then(Exit::parse)
            .ok_or_else(|| anyhow!("step `{}` has no known exit", row.step))
            .and_then(|exit| Ok(self.state.apply(&row.step, exit)?));
        exit.context("the stored results do not fit the workflow")?;
        self.last_order = row.finish_order.unwrap_or(self.last_order);
        self.latest.insert(row.step.clone(), row);
        Ok(())
    }

    /// Fill `template` with the inputs and what each step it reads shows now.
    ///
    /// # Errors
    ///
    /// For a template that validation does not accept.
    pub(super) fn fill(&self, template: &str) -> anyhow::Result<String> {
        let mut outputs = BTreeMap::new();
        for reference in references(template)? {
            let Reference::StepOutput(step) = reference else {
                continue;
            };
            let output = match self.state.output_view(&step) {
                OutputView::Latest => self
                    .latest
                    .get(&step)
                    .and_then(|row| row.output.clone())
                    .unwrap_or_default(),
                OutputView::Skipped => skipped_output(&step),
                OutputView::Empty => String::new(),
            };
            outputs.insert(step, output);
        }
        Ok(render(template, &self.inputs, &outputs)?)
    }

    /// The text that the waiting approval `step` showed when it was asked.
    ///
    /// The steps an approval reads all finished before it and cannot run again
    /// while it waits, so later results of other steps do not change the text.
    ///
    /// # Errors
    ///
    /// When there is no such approval or its text cannot be filled in.
    pub(super) fn approval_text(&self, step: &str) -> anyhow::Result<String> {
        match self.workflow.steps.get(step) {
            Some(Step::Approval { message }) => self.fill(message),
            Some(
                Step::Agent { .. }
                | Step::Command { .. }
                | Step::Check { .. }
                | Step::Foreach { .. },
            )
            | None => Err(anyhow!("the stored workflow has no approval `{step}`")),
        }
    }
}

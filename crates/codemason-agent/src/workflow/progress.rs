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
use codemason_types::sanitize::REDACTION_PLACEHOLDER;
use codemason_workflow::items::ListSource;
use codemason_workflow::{
    Decision, Exit, ItemText, OutputView, Reference, RunState, Step, Value, ValueSource, Workflow,
    answer_key, answer_text, decide, declined_output, references, render, render_item,
    skipped_output,
};

use super::steps::CommandItem;
use crate::team::blueprint::Blueprint;

/// A run, as far as its finished steps were fed to it.
pub(super) struct Progress {
    pub(super) workflow: Arc<Workflow>,
    inputs: BTreeMap<String, String>,
    /// The blueprints that the run was started with, by name.
    pub(super) blueprints: Arc<BTreeMap<String, Blueprint>>,
    pub(super) state: RunState,
    /// Finish order of the last step fed to `state`.
    pub(super) last_order: i64,
    /// The last finished attempt of each step.
    pub(super) latest: BTreeMap<String, WorkflowStepRow>,
}

impl Progress {
    /// A run of `workflow` with nothing finished.
    pub(super) fn new(
        workflow: Arc<Workflow>,
        inputs: BTreeMap<String, String>,
        blueprints: BTreeMap<String, Blueprint>,
    ) -> Self {
        Self {
            state: RunState::new(Arc::clone(&workflow)),
            workflow,
            inputs,
            blueprints: Arc::new(blueprints),
            last_order: 0,
            latest: BTreeMap::new(),
        }
    }

    /// The stored run `run` with nothing finished yet.
    ///
    /// # Errors
    ///
    /// When the stored workflow, inputs or blueprints cannot be read.
    pub(super) fn from_run(run: &WorkflowRunRow) -> anyhow::Result<Self> {
        let workflow = Workflow::parse(&run.source).context("cannot read the stored workflow")?;
        let inputs =
            serde_json::from_str(&run.inputs_json).context("cannot read the stored inputs")?;
        let blueprints = match &run.blueprints_json {
            Some(text) => {
                serde_json::from_str(text).context("cannot read the stored blueprints")?
            }
            None => BTreeMap::new(),
        };
        Ok(Self::new(Arc::new(workflow), inputs, blueprints))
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
        Ok(render(template, &self.inputs, &self.outputs(template)?)?)
    }

    /// Fill the prompt `template` of a For each step for one `item`.
    ///
    /// # Errors
    ///
    /// For a template that validation does not accept.
    pub(super) fn fill_item(&self, template: &str, item: &CommandItem) -> anyhow::Result<String> {
        let outputs = self.outputs(template)?;
        let item = ItemText {
            number: item.number,
            text: &item.text,
        };
        Ok(render_item(template, &self.inputs, &outputs, item)?)
    }

    /// The text of the list that `items` of a For each step names, and what wrote it.
    ///
    /// # Errors
    ///
    /// When `items` is not one placeholder, or its step did not run.
    pub(super) fn list(&self, items: &str) -> anyhow::Result<(String, ListSource)> {
        let reference = references(items)?.pop();
        match reference.context("the list is not a placeholder")? {
            Reference::Input(name) => {
                let text = self.inputs.get(&name);
                let text = text.with_context(|| format!("the input `{name}` has no value"))?;
                Ok((text.clone(), ListSource::Text))
            }
            Reference::StepOutput(step) => {
                let text = match self.state.output_view(&step) {
                    OutputView::Latest => self.latest_output(&step),
                    OutputView::Skipped | OutputView::Empty => {
                        return Err(anyhow!("the step `{step}` with the list did not run"));
                    }
                };
                let source = if self.is_command(&step) {
                    ListSource::Command
                } else {
                    ListSource::Text
                };
                // A path with a hidden part names another file, or none.
                if source == ListSource::Command && text.contains(REDACTION_PLACEHOLDER) {
                    return Err(anyhow!(
                        "the list has a part that was hidden because it looks like a secret \
                         ({REDACTION_PLACEHOLDER}); leave that item out or rename it"
                    ));
                }
                Ok((text, source))
            }
            Reference::Item | Reference::Answer { .. } => {
                Err(anyhow!("the list must be an input or an output"))
            }
        }
    }

    /// The answer of the condition `step`. It is uncertain when the step that it
    /// reads did not run.
    ///
    /// # Errors
    ///
    /// For a step that validation does not accept.
    pub(super) fn decide(&self, step: &str) -> anyhow::Result<Decision> {
        let Some(Step::Condition {
            value,
            field,
            compare,
            with,
        }) = self.workflow.steps.get(step)
        else {
            return Err(anyhow!("step `{step}` is not a condition"));
        };
        let reference = references(value)?.pop();
        let (text, source) = match reference.context("the value is not a placeholder")? {
            Reference::Input(name) => {
                let Some(text) = self.inputs.get(&name) else {
                    let reason = format!("the input `{name}` has no value");
                    return Ok(Decision::uncertain(reason));
                };
                (text.clone(), ValueSource::Input)
            }
            Reference::StepOutput(step) => match self.state.output_view(&step) {
                OutputView::Latest if self.is_command(&step) => {
                    (self.latest_output(&step), ValueSource::Command)
                }
                OutputView::Latest => (self.latest_output(&step), ValueSource::Other),
                OutputView::Skipped | OutputView::Empty => {
                    return Ok(Decision::uncertain(format!(
                        "the step `{step}` did not run"
                    )));
                }
            },
            Reference::Item | Reference::Answer { .. } => {
                return Err(anyhow!("the value must be an input or an output"));
            }
        };
        let value = Value {
            text: &text,
            source,
        };
        let field = field.as_deref();
        Ok(decide(value, field, *compare, with, REDACTION_PLACEHOLDER))
    }

    /// Whether the output of `step` is what the `Bash` tool returned.
    fn is_command(&self, step: &str) -> bool {
        match self.workflow.steps.get(step) {
            Some(Step::Command { .. } | Step::Check { run: Some(_), .. }) => true,
            Some(
                Step::Agent { .. }
                | Step::Check { run: None, .. }
                | Step::Foreach { .. }
                | Step::Team { .. }
                | Step::Desktop { .. }
                | Step::Condition { .. }
                | Step::Ask { .. }
                | Step::Approval { .. },
            )
            | None => false,
        }
    }

    fn latest_output(&self, step: &str) -> String {
        let row = self.latest.get(step);
        row.and_then(|row| row.output.clone()).unwrap_or_default()
    }

    /// What each step that `template` reads shows now.
    fn outputs(&self, template: &str) -> anyhow::Result<BTreeMap<String, String>> {
        let mut outputs = BTreeMap::new();
        for reference in references(template)? {
            let (step, field) = match reference {
                Reference::StepOutput(step) => (step, None),
                Reference::Answer { step, field } => (step, Some(field)),
                Reference::Input(_) | Reference::Item => continue,
            };
            let text = match (self.state.output_view(&step), &field) {
                (OutputView::Latest, None) => self.latest_output(&step),
                (OutputView::Latest, Some(field)) => self.answer(&step, field),
                (OutputView::Skipped, _) => skipped_output(&step),
                (OutputView::Empty, _) => String::new(),
            };
            let key = match field {
                Some(field) => answer_key(&step, &field),
                None => step,
            };
            outputs.insert(key, text);
        }
        Ok(outputs)
    }

    /// The answer `field` of the form `step`, which a person answered or declined.
    fn answer(&self, step: &str, field: &str) -> String {
        let row = self.latest.get(step);
        if row.and_then(|row| row.exit.as_deref()) == Some(Exit::Declined.as_str()) {
            return declined_output(step);
        }
        answer_text(&self.latest_output(step), field).unwrap_or_default()
    }

    /// The text that the waiting approval or form `step` showed when it was asked.
    ///
    /// The steps it reads all finished before it and cannot run again
    /// while it waits, so later results of other steps do not change the text.
    ///
    /// # Errors
    ///
    /// When there is no such step or its text cannot be filled in.
    pub(super) fn approval_text(&self, step: &str) -> anyhow::Result<String> {
        match self.workflow.steps.get(step) {
            Some(Step::Ask { message, .. } | Step::Approval { message }) => self.fill(message),
            Some(
                Step::Agent { .. }
                | Step::Command { .. }
                | Step::Check { .. }
                | Step::Foreach { .. }
                | Step::Team { .. }
                | Step::Desktop { .. }
                | Step::Condition { .. },
            )
            | None => Err(anyhow!("the stored workflow has no approval `{step}`")),
        }
    }
}

//! A dry run: a person chooses how each step ends and sees what would run next.
//!
//! Nothing is started. [`DryRun`] must take the path of the real runner, so it
//! keeps [`RunState`] for what may run and repeats the runner's start rules:
//! the `parallel` limit, the agent limit, and approvals and forms that are asked without
//! taking a place. A condition is decided at once in a real run, so it takes no
//! place either. It does no I/O. Depends on [`crate::model`],
//! [`crate::state`] and [`crate::template`].

use std::collections::{BTreeMap, BTreeSet};
use std::sync::Arc;

use crate::condition::condition_words;
use crate::model::{Exit, MAX_TEAM_AGENTS, Step, Workflow};
use crate::state::{Outcome, OutputView, RunState, StateError};
use crate::template::{
    Reference, TemplateError, answer_key, declined_output, references, render, skipped_output,
};

/// One result chosen by the person.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Choice {
    /// The step.
    pub step: String,
    /// How it ended.
    pub exit: Exit,
}

/// Where one step stands in a dry run.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum DryStep {
    /// It runs; its result can be chosen until the dry run ends.
    Running,
    /// An approval or a form that was asked and can still be answered.
    Waiting,
    /// It may run but waits for a free place.
    Queued,
    /// It ended with this exit.
    Finished(Exit),
    /// No path leads to it any more.
    Skipped,
    /// It has not run, or will not run.
    NotReached,
}

/// How a dry run ended.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum DryEnd {
    /// The run would complete.
    Completed,
    /// A step ended badly and no link handles that.
    Failed {
        /// The step that failed the run.
        step: String,
        /// The exit it ended with.
        exit: Exit,
        /// Steps that would still finish in a real run, in step order.
        running: Vec<String>,
    },
    /// The agent limit was used up.
    AgentLimit {
        /// The agent step for which no start was left.
        step: String,
    },
}

/// The path of a run as far as a person has chosen the results.
#[derive(Debug, Clone)]
pub struct DryRun {
    workflow: Arc<Workflow>,
    state: RunState,
    choices: Vec<Choice>,
    /// Commands, agents and conditions that were started and have no result yet.
    running: BTreeSet<String>,
    /// Approvals and forms that were asked and have no answer yet.
    waiting: BTreeSet<String>,
    agent_starts: u32,
    /// The first agent step that found no start left; nothing starts after it.
    refused: Option<String>,
}

impl DryRun {
    /// A dry run of `workflow` with its first steps started. Expects a
    /// workflow that [`crate::validate()`] accepts.
    pub fn new(workflow: Arc<Workflow>) -> Self {
        let mut run = Self {
            state: RunState::new(Arc::clone(&workflow)),
            workflow,
            choices: Vec::new(),
            running: BTreeSet::new(),
            waiting: BTreeSet::new(),
            agent_starts: 0,
            refused: None,
        };
        run.start_steps();
        run
    }

    /// Record that `step` ended with `exit` and start what may run then.
    ///
    /// # Errors
    /// [`StateError::NotActive`] for a step that is not in [`Self::open_steps`],
    /// for example a queued one, and [`StateError::WrongExit`] for an exit that
    /// the step does not have. The dry run is then unchanged.
    pub fn choose(&mut self, step: &str, exit: Exit) -> Result<(), StateError> {
        if !self.open_steps().contains(&step) {
            return Err(StateError::NotActive(step.to_owned()));
        }
        self.state.apply(step, exit)?;
        self.running.remove(step);
        self.waiting.remove(step);
        self.choices.push(Choice {
            step: step.to_owned(),
            exit,
        });
        self.start_steps();
        Ok(())
    }

    /// The results chosen so far, oldest first.
    pub fn choices(&self) -> &[Choice] {
        &self.choices
    }

    /// This dry run as it was after the first `choices` choices.
    #[must_use]
    pub fn after(&self, choices: usize) -> Self {
        let mut run = Self::new(Arc::clone(&self.workflow));
        for choice in self.choices.iter().take(choices) {
            // The same choices in the same order are accepted again.
            if run.choose(&choice.step, choice.exit).is_err() {
                break;
            }
        }
        run
    }

    /// The steps whose result can be chosen, in step order. Empty at the end.
    pub fn open_steps(&self) -> Vec<&str> {
        if self.end().is_some() {
            return Vec::new();
        }
        self.workflow
            .step_order()
            .into_iter()
            .filter(|id| self.running.contains(*id) || self.waiting.contains(*id))
            .collect()
    }

    /// Where the step `id` stands; [`DryStep::NotReached`] for an unknown one.
    pub fn step(&self, id: &str) -> DryStep {
        if self.running.contains(id) {
            DryStep::Running
        } else if self.waiting.contains(id) && self.end().is_none() {
            DryStep::Waiting
        } else if let Some(exit) = self.state.finished_exit(id) {
            DryStep::Finished(exit)
        } else if self.workflow.steps.contains_key(id)
            && self.state.output_view(id) == OutputView::Skipped
        {
            DryStep::Skipped
        } else if self.refused.is_none() && self.state.active().iter().any(|step| step == id) {
            DryStep::Queued
        } else {
            DryStep::NotReached
        }
    }

    /// For a check that repeats: the present attempt and the most attempts.
    pub fn attempt(&self, check: &str) -> Option<(u32, u32)> {
        match self.workflow.steps.get(check) {
            Some(Step::Check {
                repeat: Some(repeat),
                ..
            }) => {
                let present = self.state.attempts_used(check) + 1;
                Some((present.min(repeat.max_attempts), repeat.max_attempts))
            }
            Some(
                Step::Check { repeat: None, .. }
                | Step::Agent { .. }
                | Step::Command { .. }
                | Step::Foreach { .. }
                | Step::Team { .. }
                | Step::Desktop { .. }
                | Step::Condition { .. }
                | Step::Ask { .. }
                | Step::Approval { .. },
            )
            | None => None,
        }
    }

    /// How many agents a real run would have started, at most: a For each step
    /// counts as many as its list may have items, a Team as many as a team can have,
    /// up to the limit of the run.
    pub fn agent_starts(&self) -> u32 {
        self.agent_starts
    }

    /// How the dry run ended, or `None` while there is something to choose.
    pub fn end(&self) -> Option<DryEnd> {
        match self.state.outcome() {
            Some(Outcome::Completed) => Some(DryEnd::Completed),
            Some(Outcome::Failed { step, exit }) => Some(DryEnd::Failed {
                step,
                exit,
                running: self
                    .workflow
                    .step_order()
                    .into_iter()
                    .filter(|id| self.running.contains(*id))
                    .map(str::to_owned)
                    .collect(),
            }),
            // Waiting approvals do not keep a run over the agent limit alive.
            None if self.running.is_empty() => {
                self.refused.clone().map(|step| DryEnd::AgentLimit { step })
            }
            None => None,
        }
    }

    /// The prompt or message of `step` with `inputs` and placeholders filled
    /// in, its command as it is, or a condition in words. `None` for an unknown step.
    ///
    /// # Errors
    /// [`TemplateError`] for a template that validation does not accept.
    pub fn text(
        &self,
        step: &str,
        inputs: &BTreeMap<String, String>,
    ) -> Result<Option<String>, TemplateError> {
        let template = match self.workflow.steps.get(step) {
            Some(Step::Agent { prompt, .. }) => prompt,
            Some(Step::Team { context, .. }) => context,
            Some(Step::Desktop { goal, .. }) => goal,
            Some(Step::Ask { message, .. } | Step::Approval { message }) => message,
            Some(Step::Condition {
                value,
                field,
                compare,
                with,
            }) => {
                let words = condition_words(value, field.as_deref(), *compare, with);
                return Ok(Some(words));
            }
            Some(
                Step::Command { run, .. }
                | Step::Check { run: Some(run), .. }
                | Step::Foreach { run: Some(run), .. },
            ) => {
                return Ok(Some(run.clone()));
            }
            Some(
                Step::Check {
                    run: None,
                    prompt: Some(prompt),
                    ..
                }
                | Step::Foreach {
                    run: None,
                    prompt: Some(prompt),
                    ..
                },
            ) => prompt,
            Some(
                Step::Check {
                    run: None,
                    prompt: None,
                    ..
                }
                | Step::Foreach {
                    run: None,
                    prompt: None,
                    ..
                },
            )
            | None => return Ok(None),
        };

        let inputs = self
            .workflow
            .inputs
            .iter()
            .map(|(name, input)| {
                let given = inputs.get(name).or(input.default.as_ref());
                let value = match given {
                    Some(value) if !value.is_empty() => value.clone(),
                    Some(_) | None if input.required => format!("(input {name})"),
                    Some(_) | None => String::new(),
                };
                (name.clone(), value)
            })
            .collect();

        let started = self.running.contains(step)
            || self.waiting.contains(step)
            || self.state.finished_exit(step).is_some();
        let mut outputs = BTreeMap::new();
        // The item has no text yet, and nothing marks a stand-in as data.
        let placeholder = Reference::Item.placeholder();
        let is_foreach = matches!(self.workflow.steps.get(step), Some(Step::Foreach { .. }));
        let filled = is_foreach.then(|| template.replace(&placeholder, "(item)"));
        let template = filled.as_ref().unwrap_or(template);
        for reference in references(template)? {
            let (source, field) = match reference {
                Reference::StepOutput(step) => (step, None),
                Reference::Answer { step, field } => (step, Some(field)),
                Reference::Input(_) | Reference::Item => continue,
            };
            let view = if started {
                self.state.output_view(&source)
            } else {
                OutputView::Latest
            };
            let output = match view {
                OutputView::Latest => match &field {
                    None => format!("(output of {source})"),
                    Some(_) if self.state.finished_exit(&source) == Some(Exit::Declined) => {
                        declined_output(&source)
                    }
                    Some(field) => format!("(answer {field} of {source})"),
                },
                OutputView::Skipped => skipped_output(&source),
                OutputView::Empty => String::new(),
            };
            let key = field.map_or_else(|| source.clone(), |field| answer_key(&source, &field));
            outputs.insert(key, output);
        }
        render(template, &inputs, &outputs).map(Some)
    }

    /// How many running steps count towards the `parallel` limit.
    fn places_taken(&self) -> usize {
        let is_condition =
            |id: &&String| matches!(self.workflow.steps.get(*id), Some(Step::Condition { .. }));
        self.running.iter().filter(|id| !is_condition(id)).count()
    }

    /// Start every step that may start now, by the rules of the runner.
    fn start_steps(&mut self) {
        let limits = self.workflow.limits;
        let parallel = usize::try_from(limits.parallel).unwrap_or(usize::MAX);
        for step in self.state.active() {
            if self.refused.is_some() {
                break;
            }
            if self.running.contains(&step) || self.waiting.contains(&step) {
                continue;
            }
            let agents = match self.workflow.steps.get(&step) {
                Some(Step::Ask { .. } | Step::Approval { .. }) => {
                    self.waiting.insert(step);
                    continue;
                }
                // Nothing is started for it, so it needs no free place.
                Some(Step::Condition { .. }) => {
                    self.running.insert(step);
                    continue;
                }
                // The model of a desktop step counts as one.
                Some(Step::Agent { .. } | Step::Desktop { .. }) => 1,
                Some(Step::Check { run, .. }) => u32::from(run.is_none()),
                Some(Step::Foreach { run, max_items, .. }) if run.is_none() => *max_items,
                Some(Step::Foreach { .. }) => 0,
                Some(Step::Team { .. }) => MAX_TEAM_AGENTS,
                Some(Step::Command { .. }) => 0,
                None => continue,
            };
            if agents > 0 && self.agent_starts >= limits.agent_starts {
                self.refused = Some(step);
                break;
            }
            // Later approvals can still be asked.
            if self.places_taken() >= parallel.max(1) {
                continue;
            }
            let left = limits.agent_starts.saturating_sub(self.agent_starts);
            self.agent_starts += agents.min(left);
            self.running.insert(step);
        }
    }
}

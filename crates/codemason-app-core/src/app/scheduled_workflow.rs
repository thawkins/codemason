//! Making a scheduled job that runs a workflow: which workflows there are, what
//! each would run, and storing the job.
//!
//! A person who makes such a job agrees to what its workflow runs: nobody is
//! asked again when it runs ([`App::unattended`]). So both the dialog, by
//! [`App::workflow_choices`], and `/scheduled add --workflow` show all of it.
//! Text from a workflow file is untrusted: hidden characters are written out.
//!
//! A workflow is read and checked as a run of the job does it, with
//! [`load_job_workflow`] in the folder of the open project.
//!
//! Depends on `codemason-agent` (the workflow files and the rules for jobs) and
//! `codemason-workflow` (the steps and inputs).

use std::collections::BTreeMap;
use std::path::{Path, PathBuf};
use std::sync::{Arc, OnceLock};

use chrono::Utc;
use codemason_agent::scheduled::job::canonical;
use codemason_agent::scheduled::{
    AppJobError, NewAppWorkflow, add_app_workflow, load_job_workflow,
};
use codemason_agent::workflow::{LoadedWorkflow, Scope, WorkflowError, list_workflows, render};
use codemason_config::user_dirs::global_workflows_dir;
use codemason_types::{AppJob, JobWorkflow};
use codemason_workflow::{Step, Workflow, resolve_inputs};

use super::scheduled::refusal;
use super::{App, LogLevel};
use crate::scheduled_panel::{display_instant, local_zone};

/// See [`App::unattended`].
const RULES_CHECKED: &str = "Nobody is there to answer: a command step that your permission rules \
                             do not allow fails. Agents can change files and run commands \
                             without asking, unless a rule denies it.";

/// See [`App::unattended`].
const YOLO_ON: &str = "Nobody is there to answer for a command step that your general permission \
                       rules do not allow. YOLO is on: these rules are not checked, so such a \
                       command runs. Agents can change files and run commands without asking. \
                       The deny rules of single agents still hold.";

/// See [`App::unattended`].
const STARTED_WITH_YES: &str = "Nobody is there to answer for a command step that your general \
                                permission rules do not allow. The app was started with `--yes`: \
                                these rules are not checked, so such a command runs. Agents can \
                                change files and run commands without asking. The deny rules of \
                                single agents and the lists of forbidden commands still hold.";

/// An input that a workflow declares.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct InputField {
    /// Its name.
    pub name: String,
    /// Whether it needs a value.
    pub required: bool,
    /// The value it has when none is given, as it is in the file, because the form
    /// sends it back. Show it only through [`render::visible`]: it is untrusted and
    /// may have hidden characters.
    pub default: Option<String>,
}

/// A workflow that a new job could run.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct WorkflowChoice {
    /// The name of its file without `.json`.
    pub name: String,
    /// Whether it is in the user's own folder and not in that of the project.
    pub of_user: bool,
    /// Why it cannot run. Then nothing is known of its inputs and steps.
    pub problem: Option<String>,
    /// Its inputs, by name.
    pub inputs: Vec<InputField>,
    /// What it runs, one line for each step in order, with hidden characters and
    /// line breaks written out.
    pub runs: Vec<String>,
}

/// The workflows last asked for, and the folder they were read for.
///
/// Each read has a cell of its own. One that ends after the next was asked for
/// fills a cell that nobody looks at any more.
#[derive(Debug, Default)]
pub(super) struct WorkflowChoices {
    folder: PathBuf,
    read: Arc<OnceLock<Vec<WorkflowChoice>>>,
}

impl App {
    /// Reads and checks the workflows of the open project and of the user, in the
    /// background. [`Self::workflow_choices`] has them afterwards.
    pub fn read_workflow_choices(&mut self) {
        let read = Arc::new(OnceLock::new());
        *self.workflow_choices = WorkflowChoices {
            folder: self.cwd_path.clone(),
            read: Arc::clone(&read),
        };
        let folder = self.folder_of_new_jobs();
        std::thread::spawn(move || read.get_or_init(|| choices_in(&folder)).len());
    }

    /// The workflows that [`Self::read_workflow_choices`] was asked for, by name.
    ///
    /// # Returns
    ///
    /// `None` while they are read, and when another project was opened since.
    #[must_use]
    pub fn workflow_choices(&self) -> Option<&[WorkflowChoice]> {
        let choices = &self.workflow_choices;
        if choices.folder != self.cwd_path {
            return None;
        }
        choices.read.get().map(Vec::as_slice)
    }

    /// What a person who makes a workflow job agrees to besides its steps, as it is
    /// now. An agent of a step needs no rule that allows its commands, as every
    /// sub-agent. While YOLO or `--yes` is on, the runs of jobs do not check the
    /// general permission rules, those that deny included; the deny rules under
    /// `agent.<name>` hold, and with `--yes` also the lists of forbidden commands.
    #[must_use]
    pub fn unattended(&self) -> &'static str {
        if codemason_config::yolo::is_enabled() {
            YOLO_ON
        } else if self.session_processor.auto_approve {
            STARTED_WITH_YES
        } else {
            RULES_CHECKED
        }
    }

    /// Creates a scheduled job of the open project that runs a workflow, as
    /// `/scheduled add --workflow` does. The file is read and checked now,
    /// whatever [`Self::workflow_choices`] has of it.
    ///
    /// # Arguments
    ///
    /// * `id` - the job's id, unique over the app jobs of all projects.
    /// * `workflow` - the name of the workflow.
    /// * `inputs` - the values of its inputs; one that is left out has its
    ///   default at each run.
    /// * `schedule` - the schedule expression.
    ///
    /// # Returns
    ///
    /// A line naming what was created and when it first runs.
    ///
    /// # Errors
    ///
    /// Returns why the workflow cannot run, which input is missing or unknown,
    /// the first rule of [`add_app_workflow`] the request breaks, or the
    /// database's message.
    pub fn scheduled_add_workflow(
        &mut self,
        id: &str,
        workflow: &str,
        inputs: BTreeMap<String, String>,
        schedule: &str,
    ) -> Result<String, String> {
        let loaded = load_job_workflow(workflow.trim(), &self.folder_of_new_jobs())
            .map_err(|e| problem(&e))?;
        resolve_inputs(&loaded.workflow, inputs.clone())
            .map_err(|e| render::visible(&e.to_string()))?;
        let job = self
            .add_workflow_job(id, &loaded, inputs, schedule)
            .map_err(|e| refusal(&e, "failed to store the scheduled job"))?;
        Ok(format!(
            "Scheduled job `{}` created; first due {}; it runs the workflow `{}`.",
            job.id,
            display_instant(job.next_due, local_zone(job.next_due)),
            loaded.workflow.name,
        ))
    }

    /// Stores a new job of the open project that runs `loaded`, whose inputs were
    /// checked with `inputs`.
    pub(super) fn add_workflow_job(
        &mut self,
        id: &str,
        loaded: &LoadedWorkflow,
        inputs: BTreeMap<String, String>,
        schedule: &str,
    ) -> Result<AppJob, AppJobError> {
        let name = &loaded.workflow.name;
        let new = NewAppWorkflow {
            id,
            schedule,
            folder: &self.cwd_path,
            workflow: JobWorkflow {
                name: name.clone(),
                inputs,
            },
        };
        let job = add_app_workflow(&self.storage, &new, Utc::now())?;
        self.push_log_no_agent(
            LogLevel::Info,
            format!(
                "scheduled add: job {} workflow={name} schedule={}",
                job.id, job.schedule
            ),
        );
        self.status = crate::status_text::SCHEDULED_ADDED.to_string();
        Ok(job)
    }

    /// The folder that a job made now is stored with, in which its workflow is
    /// looked up later.
    pub(super) fn folder_of_new_jobs(&self) -> PathBuf {
        canonical(self.cwd_path.clone())
    }
}

/// Every workflow visible from `folder`, those that cannot run too, by name.
fn choices_in(folder: &Path) -> Vec<WorkflowChoice> {
    let (found, unreadable) = list_workflows(folder);
    let mut choices: Vec<_> = found
        .into_iter()
        .map(|info| {
            let loaded = load_job_workflow(&info.name, folder);
            choice(info.name, info.scope == Scope::User, loaded)
        })
        .collect();
    choices.extend(unreadable.iter().map(|line| unreadable_choice(line)));
    choices.sort_by(|a, b| a.name.cmp(&b.name));
    choices
}

fn choice(
    name: String,
    of_user: bool,
    loaded: Result<LoadedWorkflow, WorkflowError>,
) -> WorkflowChoice {
    let (problem, inputs, runs) = match &loaded {
        Ok(LoadedWorkflow { workflow, .. }) => (None, inputs_of(workflow), runs_of(workflow)),
        Err(e) => (Some(problem(e)), Vec::new(), Vec::new()),
    };
    WorkflowChoice {
        name,
        of_user,
        problem,
        inputs,
        runs,
    }
}

/// The choice for a file that `line`, `<path>: <reason>`, says cannot be read.
/// Left out, a person would look for it in vain.
fn unreadable_choice(line: &str) -> WorkflowChoice {
    let path = Path::new(line.split_once(": ").map_or(line, |(path, _)| path));
    let name = path.file_stem().unwrap_or(path.as_os_str());
    WorkflowChoice {
        name: one_line(&name.to_string_lossy()),
        of_user: global_workflows_dir().is_some_and(|dir| path.starts_with(dir)),
        problem: Some(render::visible(line)),
        inputs: Vec::new(),
        runs: Vec::new(),
    }
}

fn inputs_of(workflow: &Workflow) -> Vec<InputField> {
    let fields = workflow.inputs.iter().map(|(name, input)| InputField {
        name: name.clone(),
        required: input.required,
        default: input.default.clone(),
    });
    fields.collect()
}

/// See [`WorkflowChoice::runs`].
fn runs_of(workflow: &Workflow) -> Vec<String> {
    let command = |run: &str| format!("command: {run}");
    let agent = |role: &str| {
        let agent = workflow.roles.get(role).map_or(role, |role| &role.agent);
        format!("agent \"{agent}\"")
    };
    let steps = workflow.step_order().into_iter().filter_map(|id| {
        let what = match workflow.steps.get(id)? {
            Step::Agent { role, .. } => agent(role),
            Step::Command { run, .. } | Step::Check { run: Some(run), .. } => command(run),
            Step::Check {
                role: Some(role), ..
            } => agent(role),
            // The check of the file refuses it.
            Step::Check { .. } => "nothing to run".to_string(),
            Step::Approval { .. } => "asks you".to_string(),
        };
        Some(one_line(&format!("{id}: {what}")))
    });
    steps.collect()
}

/// Untrusted `text` with hidden characters written out, on one line: a line break
/// in a command could pass for the next step.
fn one_line(text: &str) -> String {
    let text = render::visible(text);
    text.replace('\n', "\\u{a}").replace('\t', "\\u{9}")
}

/// Why a workflow cannot be used, as plain text.
fn problem(error: &WorkflowError) -> String {
    let text = match error {
        // The whole chain, which the text of this variant leaves out.
        WorkflowError::Internal(e) => format!("{e:#}"),
        other => other.to_string(),
    };
    render::visible(&text)
}

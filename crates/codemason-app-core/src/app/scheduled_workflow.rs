//! Making a scheduled job that runs a workflow: which workflows there are, what
//! each would run, and storing the job.
//!
//! A person who makes such a job agrees to what its workflow runs: nobody is
//! asked again when it runs ([`App::unattended`]). So both the dialog, by
//! [`App::workflow_choices`], and `/scheduled add --workflow` show all of it.
//! Text from a workflow file is untrusted: hidden characters are written out.
//!
//! A workflow is read and checked as a run of the job does it, with
//! [`load_job_workflow`] in the folder of the open project. For the dialog that is
//! done in the background, so that no file holds up a frame: the list with
//! [`App::read_workflow_choices`], and the file once more before a job is stored
//! with [`App::check_workflow_job`] and [`App::finish_workflow_job`].
//!
//! Depends on `codemason-agent` (the workflow files and the rules for jobs) and
//! `codemason-workflow` (the steps and inputs).

use std::collections::BTreeMap;
use std::fmt;
use std::path::{Path, PathBuf};
use std::sync::{Arc, OnceLock};
use std::thread::JoinHandle;

use chrono::Utc;
use codemason_agent::scheduled::job::canonical;
use codemason_agent::scheduled::{
    AppJobError, NewAppWorkflow, add_app_workflow, load_job_workflow,
};
use codemason_agent::workflow::{LoadedWorkflow, Scope, WorkflowError, list_workflows, render};
use codemason_config::user_dirs::global_workflows_dir;
use codemason_types::{AppJob, JobWorkflow};
use codemason_workflow::{Step, Workflow, asked_for, condition_words, resolve_inputs};

use super::scheduled::refusal;
use super::{App, LogLevel};
use crate::scheduled_panel::{display_instant, local_zone};

/// See [`App::unattended`].
const RULES_CHECKED: &str = "Nobody is there to answer: a command step that your permission rules \
                             do not allow fails. Agents can change files and run commands \
                             without asking, unless a rule denies it.";

/// See [`App::unattended`].
const YOLO_ON: &str = "Nobody is there to answer for a command step that your permission rules do \
                       not allow. YOLO is on: these rules are not checked, so such a command \
                       runs. Agents can change files and run commands without asking.";

/// See [`App::unattended`].
const STARTED_WITH_YES: &str = "Nobody is there to answer for a command step that your permission \
                                rules do not allow. The app was started with `--yes`: these rules \
                                are not checked, so such a command runs. Agents can change files \
                                and run commands without asking.";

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
    /// line breaks written out. The last line is for a cost limit, if it has one.
    pub runs: Vec<String>,
}

/// Why [`App::finish_workflow_job`] made no job, as plain text.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum WorkflowJobRefusal {
    /// The workflow cannot be used, does not fit the inputs, or is not what was
    /// shown.
    Workflow(String),
    /// Something else about the job, such as its name, or the database failed.
    Job(String),
}

impl fmt::Display for WorkflowJobRefusal {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Workflow(why) | Self::Job(why) => f.write_str(why),
        }
    }
}

/// What a test does before each read of a workflow file in the background.
type BeforeRead = Arc<dyn Fn() + Send + Sync>;

/// Something that a thread reads.
#[derive(Debug)]
struct Background<T> {
    result: Arc<OnceLock<T>>,
    /// `None` when there is nothing to wait for: no thread could be started, or
    /// the result was there from the start.
    thread: Option<JoinHandle<()>>,
}

impl<T: Send + Sync + 'static> Background<T> {
    fn start(before: Option<&BeforeRead>, read: impl FnOnce() -> T + Send + 'static) -> Self {
        let result = Arc::new(OnceLock::new());
        let (cell, before) = (Arc::clone(&result), before.cloned());
        let thread = std::thread::Builder::new().spawn(move || {
            if let Some(before) = before {
                before();
            }
            cell.get_or_init(read);
        });
        let thread = thread
            .inspect_err(|e| tracing::warn!(error = %e, "no thread to read workflows"))
            .ok();
        Self { result, thread }
    }

    /// Whether nothing more will come. The result is missing then if the read
    /// failed, so ask this first.
    fn is_over(&self) -> bool {
        self.thread.as_ref().is_none_or(JoinHandle::is_finished)
    }
}

impl<T> Background<T> {
    fn done(result: OnceLock<T>) -> Self {
        Self {
            result: Arc::new(result),
            thread: None,
        }
    }
}

/// The workflows last asked for, and the folder they were read for.
///
/// Each read has a cell of its own. One that ends after the next was asked for
/// fills a cell that nobody looks at any more.
pub(super) struct WorkflowChoices {
    folder: PathBuf,
    read: Background<Vec<WorkflowChoice>>,
    before_read: Option<BeforeRead>,
}

impl Default for WorkflowChoices {
    fn default() -> Self {
        Self {
            folder: PathBuf::new(),
            read: Background::done(OnceLock::new()),
            before_read: None,
        }
    }
}

/// The values of a new job, whose workflow is read and checked in the background
/// ([`App::check_workflow_job`]). A clone is the same check.
#[derive(Debug, Clone)]
pub struct WorkflowJobCheck(Arc<Checked>);

#[derive(Debug)]
struct Checked {
    folder: PathBuf,
    id: String,
    workflow: String,
    inputs: BTreeMap<String, String>,
    schedule: String,
    /// Whether the file is the user's own one, and what it holds.
    loaded: Background<(bool, Result<LoadedWorkflow, WorkflowError>)>,
}

impl WorkflowJobCheck {
    /// Whether [`App::finish_workflow_job`] can be called.
    #[must_use]
    pub fn is_over(&self) -> bool {
        self.0.loaded.is_over()
    }
}

impl App {
    /// Reads and checks the workflows of the open project and of the user, in the
    /// background. [`Self::workflow_choices`] has them afterwards.
    pub fn read_workflow_choices(&mut self) {
        let folder = self.folder_of_new_jobs();
        let choices = &mut self.workflow_choices;
        choices.folder.clone_from(&self.cwd_path);
        choices.read = Background::start(choices.before_read.as_ref(), move || choices_in(&folder));
    }

    /// Runs `before` in the background before each read that is started from now
    /// on. It may wait, or panic for a read that ends without a result.
    #[doc(hidden)]
    pub fn before_workflow_reads_for_tests(&mut self, before: impl Fn() + Send + Sync + 'static) {
        self.workflow_choices.before_read = Some(Arc::new(before));
    }

    /// Whether there are no [`Self::workflow_choices`] and none will come: the read
    /// failed, or none was asked for in the open project.
    #[must_use]
    pub fn workflow_choices_failed(&self) -> bool {
        let choices = &self.workflow_choices;
        let will_come = choices.folder == self.cwd_path && !choices.read.is_over();
        !will_come && self.workflow_choices().is_none()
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
        choices.read.result.get().map(Vec::as_slice)
    }

    /// What a person who makes a workflow job agrees to besides its steps, as it is
    /// now. An agent of a step needs no rule that allows its commands, as every
    /// sub-agent. While YOLO or `--yes` is on, the runs of jobs do not check the
    /// general permission rules, those that deny included.
    ///
    /// The texts for YOLO and `--yes` leave out what still holds: the deny rules
    /// under `agent.<name>` in the config, and with `--yes` also the lists of
    /// forbidden commands. They may promise less than is checked, never more.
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

    /// Starts to read and check the workflow of a new job of the open project, in
    /// the background. Nothing is stored before [`Self::finish_workflow_job`].
    ///
    /// # Arguments
    ///
    /// * `id` - the job's id, unique over the app jobs of all projects.
    /// * `workflow` - the name of the workflow.
    /// * `inputs` - the values of its inputs; one that is left out has its
    ///   default at each run.
    /// * `schedule` - the schedule expression.
    #[must_use]
    pub fn check_workflow_job(
        &self,
        id: &str,
        workflow: &str,
        inputs: BTreeMap<String, String>,
        schedule: &str,
    ) -> WorkflowJobCheck {
        let (name, folder) = (workflow.to_string(), self.folder_of_new_jobs());
        let before = self.workflow_choices.before_read.as_ref();
        WorkflowJobCheck(Arc::new(Checked {
            folder: self.cwd_path.clone(),
            id: id.to_string(),
            workflow: workflow.to_string(),
            inputs,
            schedule: schedule.to_string(),
            loaded: Background::start(before, move || {
                (
                    is_of_user(&name, &folder),
                    load_job_workflow(&name, &folder),
                )
            }),
        }))
    }

    /// Creates the job of `check`, which is over, as `/scheduled add --workflow`
    /// does.
    ///
    /// The person agreed to what [`Self::workflow_choices`] has of the workflow. If
    /// the file is something else now, no job is made, and the choices have what it
    /// is.
    ///
    /// # Returns
    ///
    /// A line naming what was created and when it first runs. `None` when another
    /// project was opened since; no job is made then.
    ///
    /// # Errors
    ///
    /// Returns why the workflow cannot run, that it changed, which input is missing
    /// or unknown, the first rule of [`add_app_workflow`] the job breaks, or the
    /// database's message.
    pub fn finish_workflow_job(
        &mut self,
        check: &WorkflowJobCheck,
    ) -> Option<Result<String, WorkflowJobRefusal>> {
        let check = &check.0;
        (check.folder == self.cwd_path).then(|| self.add_checked(check))
    }

    fn add_checked(&mut self, check: &Checked) -> Result<String, WorkflowJobRefusal> {
        let name = &check.workflow;
        let refused = WorkflowJobRefusal::Workflow;
        let Some((of_user, loaded)) = check.loaded.result.get() else {
            return Err(refused(format!(
                "The workflow `{name}` could not be checked. Try again."
            )));
        };
        let is_as_shown = self.show_as_read(name, *of_user, loaded);
        let loaded = loaded.as_ref().map_err(|e| refused(problem(e)))?;
        let Some(is_as_shown) = is_as_shown else {
            return Err(refused(format!(
                "What the workflow `{name}` runs was not shown yet, so no job was made."
            )));
        };
        if !is_as_shown {
            return Err(refused(format!(
                "The workflow `{name}` has changed. Look at what it runs now, then create the job \
                 again."
            )));
        }
        resolve_inputs(&loaded.workflow, check.inputs.clone())
            .map_err(|e| refused(render::visible(&e.to_string())))?;
        let job = self
            .add_workflow_job(&check.id, loaded, check.inputs.clone(), &check.schedule)
            .map_err(|e| {
                WorkflowJobRefusal::Job(refusal(&e, "failed to store the scheduled job"))
            })?;
        Ok(format!(
            "Scheduled job `{}` created; first due {}; it runs the workflow `{name}`.",
            job.id,
            display_instant(job.next_due, local_zone(job.next_due)),
        ))
    }

    /// Puts what was just `loaded` of the workflow `name` in its place among the
    /// choices.
    ///
    /// Returns whether that is what they had, or `None` when there are no choices.
    fn show_as_read(
        &mut self,
        name: &str,
        of_user: bool,
        loaded: &Result<LoadedWorkflow, WorkflowError>,
    ) -> Option<bool> {
        let choices = self.workflow_choices()?;
        let at = choices.iter().position(|choice| choice.name == name);
        let now = choice(name.to_string(), of_user, loaded);
        let mut choices = choices.to_vec();
        match at.and_then(|at| choices.get_mut(at)) {
            Some(shown) if *shown == now => return Some(true),
            Some(shown) => *shown = now,
            None => choices.push(now),
        }
        self.workflow_choices.read = Background::done(OnceLock::from(choices));
        Some(false)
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
            choice(info.name, info.scope == Scope::User, &loaded)
        })
        .collect();
    choices.extend(unreadable.iter().map(|line| unreadable_choice(line)));
    choices.sort_by(|a, b| a.name.cmp(&b.name));
    choices
}

/// Whether the workflow `name`, as `folder` sees it, is the user's own and not one of
/// the project.
fn is_of_user(name: &str, folder: &Path) -> bool {
    let (found, unreadable) = list_workflows(folder);
    if let Some(info) = found.iter().find(|info| info.name == name) {
        return info.scope == Scope::User;
    }
    let mut unreadable = unreadable.iter().map(|line| unreadable_choice(line));
    unreadable.any(|choice| choice.name == name && choice.of_user)
}

fn choice(
    name: String,
    of_user: bool,
    loaded: &Result<LoadedWorkflow, WorkflowError>,
) -> WorkflowChoice {
    let (problem, inputs, runs) = match loaded {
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
        name: render::visible_line(&name.to_string_lossy()),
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
            Step::Foreach {
                role,
                run,
                max_items,
                parallel,
                ..
            } => {
                let by = match (run, role) {
                    (Some(run), _) => command(run),
                    (None, Some(role)) => agent(role),
                    (None, None) => "nothing to run".to_string(),
                };
                let at_once = parallel.unwrap_or(1);
                format!("up to {max_items} times, {at_once} at once: {by}")
            }
            Step::Team { blueprint, .. } => format!("team of blueprint \"{blueprint}\""),
            Step::Desktop { app, .. } => {
                format!("acts in the window \"{app}\", which fails in a job: nobody can confirm")
            }
            Step::Condition {
                value,
                field,
                compare,
                with,
            } => {
                let words = condition_words(value, field.as_deref(), *compare, with);
                format!("goes on by whether {words}")
            }
            Step::Ask { fields, .. } => format!("asks you for: {}", asked_for(fields)),
            Step::Approval { .. } => "asks you".to_string(),
        };
        Some(render::visible_line(&format!("{id}: {what}")))
    });
    // The models of a job are known only when it runs, so none is named here.
    let limit = workflow.limits.cost_usd.map(|limit| {
        format!(
            "cost limit: ${limit:.2}, known only after a turn of an agent; a model with no known \
             price does not count"
        )
    });
    steps.chain(limit).collect()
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

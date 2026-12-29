//! What a scheduled job runs, and where its definition comes from.
//!
//! Depends on `codemason-config` for the definitions of config jobs, and on
//! `codemason-types` for the jobs of the app and the schedule grammar.

use std::path::{Path, PathBuf};

use codemason_config::{Config, ConfigJob, DispatchTarget, ScheduledConfig};
use codemason_types::schedule::Schedule;
use codemason_types::{AppJob, JobSource, JobWork, JobWorkflow};

/// Where an engine reads the jobs of the user config from.
#[derive(Debug, Clone)]
pub enum ConfigSource {
    /// The config files as they are now, so an edit applies to the next start.
    Live,
    /// The config the process was started with, as [`service_config`] gives it.
    Fixed(ScheduledConfig),
}

/// The `scheduled` block of `config` as an engine uses it: without the block
/// its jobs are switched off, whereas the defaults of
/// [`Config::scheduled_config`] have it on.
#[must_use]
pub fn service_config(config: &Config) -> ScheduledConfig {
    ScheduledConfig {
        enabled: config.scheduled_enabled(),
        ..config.scheduled_config()
    }
}

/// What a run of a [`Job`] does.
#[derive(Debug, Clone)]
pub enum Work {
    /// An agent is asked to do something.
    Agent {
        /// The agent to run; `None` for the default agent of the folder's
        /// config.
        agent: Option<String>,
        /// What the agent is asked to do. For a config job it is a template
        /// that may contain `{{payload}}`.
        prompt: String,
    },
    /// A workflow runs.
    Workflow(JobWorkflow),
}

/// One job, ready to run.
#[derive(Debug, Clone)]
pub struct Job {
    /// The id, unique within its source.
    pub id: String,
    /// What a run of it does.
    pub work: Work,
    /// The folder the job runs in: canonical, or as given when it does not
    /// exist or is not an absolute path.
    pub directory: PathBuf,
    /// What only a job of its source has.
    pub kind: JobKind,
}

/// The part of a [`Job`] that depends on where it is defined.
///
/// Agents can create jobs in the app, so those have no field for a notification
/// target or a backend: such a job can neither send anything to another service
/// nor leave the sandbox of its project.
#[derive(Debug, Clone)]
pub enum JobKind {
    /// Created in the app.
    App {
        /// Whether each run restarts the job's session.
        reset_session: bool,
        /// Whether it carries loop state from one run to the next.
        stateful: bool,
    },
    /// Declared in the user config.
    Config {
        /// Label of the execution backend its agent works in.
        backend: String,
        /// Who is told when a run has ended.
        notify: Vec<DispatchTarget>,
    },
}

impl Job {
    /// Where the job is defined.
    #[must_use]
    pub fn source(&self) -> JobSource {
        match self.kind {
            JobKind::App { .. } => JobSource::App,
            JobKind::Config { .. } => JobSource::Config,
        }
    }

    /// Builds the job stored as `job`. It runs in the folder stored with it.
    #[must_use]
    pub fn from_app(job: &AppJob) -> Self {
        Self {
            id: job.id.clone(),
            work: match &job.work {
                JobWork::Agent { agent, prompt } => Work::Agent {
                    agent: Some(agent.clone()),
                    prompt: prompt.clone(),
                },
                JobWork::Workflow(workflow) => Work::Workflow(workflow.clone()),
            },
            directory: PathBuf::from(&job.directory),
            kind: JobKind::App {
                reset_session: job.reset_session,
                stateful: job.stateful,
            },
        }
    }

    /// Builds the job `def` declares. It runs in the folder of the definition,
    /// where a leading `~/` means the home folder, or else in `folder`.
    #[must_use]
    pub fn from_config(def: &ConfigJob, folder: &Path) -> Self {
        let directory = def
            .directory
            .as_deref()
            .map_or_else(|| folder.to_path_buf(), expand_home);
        Self {
            id: def.id.clone(),
            work: match &def.workflow {
                None => Work::Agent {
                    agent: def.agent.clone(),
                    prompt: def.prompt.clone(),
                },
                Some(workflow) => Work::Workflow(workflow.clone()),
            },
            directory: canonical(directory),
            kind: JobKind::Config {
                backend: def.backend_label().to_string(),
                notify: def.dispatch.clone(),
            },
        }
    }
}

/// The folder the timer of `job` is stored under. A one-shot has a single timer,
/// stored under no folder, so that it runs once whoever starts it.
pub(super) fn timer_folder(schedule: &Schedule, job: &Job) -> String {
    if schedule.is_one_shot() {
        String::new()
    } else {
        job.directory.display().to_string()
    }
}

/// `path` with a leading `~/` replaced by the home folder.
pub(crate) fn expand_home(path: &Path) -> PathBuf {
    match (
        path.strip_prefix("~"),
        codemason_config::user_dirs::home_dir(),
    ) {
        (Ok(rest), Some(home)) => home.join(rest),
        (Ok(_), None) | (Err(_), _) => path.to_path_buf(),
    }
}

/// The canonical form of `path`, so one folder is stored under one name. A
/// relative path is kept: resolving it would hide the mistake, since it would
/// mean another folder in every process.
#[must_use]
pub fn canonical(path: PathBuf) -> PathBuf {
    if path.is_absolute() {
        dunce::canonicalize(&path).unwrap_or(path)
    } else {
        path
    }
}

/// Render the prompt of a config job with the trigger payload substituted (FR-013).
///
/// `{{payload}}` is replaced with `payload`; other text is passed through. An
/// empty payload leaves the template unchanged apart from removing the
/// placeholder.
#[must_use]
pub fn render_prompt(template: &str, payload: &str) -> String {
    template.replace("{{payload}}", payload)
}

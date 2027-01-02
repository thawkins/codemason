//! What is shown for a scheduled job of either source, and how a job is found
//! by the name a person types.
//!
//! The commands and the dialog show these texts and add only their layout. The
//! dialog has words of its own for a schedule, made from [`ListedJob::start`].
//! The value of a webhook's secret is never kept here, only the name of its
//! variable and whether that is set.
//!
//! Depends on `codemason-config` for config jobs, and on `codemason-types` for
//! app jobs, runs and the schedule grammar.

use chrono::{DateTime, FixedOffset, Utc};
use codemason_config::{ConfigJob, ExecutionBackendKind, JobTrigger};
use codemason_types::schedule::{Schedule, parse_schedule};
use codemason_types::{AppJob, JobSource, JobWork, JobWorkflow, RunStanding, ScheduledRun};

use super::notify::{WAITING, WAITING_FOR_ANSWER};

/// The path segment that the routes of single runs take, so that no config job
/// with this id can be reached there.
const RUNS_SEGMENT: &str = "runs";

/// A job as its source stores or declares it.
#[derive(Debug, Clone)]
pub enum JobDefinition {
    /// Created in the app.
    App(AppJob),
    /// Declared in the user config.
    Config(ConfigJob),
}

impl JobDefinition {
    /// Where the job is defined.
    #[must_use]
    pub fn source(&self) -> JobSource {
        match self {
            Self::App(_) => JobSource::App,
            Self::Config(_) => JobSource::Config,
        }
    }

    /// The id, unique within its source.
    #[must_use]
    pub fn id(&self) -> &str {
        match self {
            Self::App(job) => &job.id,
            Self::Config(job) => &job.id,
        }
    }

    /// What its agent is asked to do; `None` for a job that runs a workflow.
    #[must_use]
    pub fn prompt(&self) -> Option<&str> {
        match self {
            Self::App(job) => match &job.work {
                JobWork::Agent { prompt, .. } => Some(prompt),
                JobWork::Workflow(_) => None,
            },
            Self::Config(job) => job.workflow.is_none().then_some(job.prompt.as_str()),
        }
    }

    /// The workflow it runs, if it runs one.
    #[must_use]
    pub fn workflow(&self) -> Option<&JobWorkflow> {
        match self {
            Self::App(job) => match &job.work {
                JobWork::Agent { .. } => None,
                JobWork::Workflow(workflow) => Some(workflow),
            },
            Self::Config(job) => job.workflow.as_ref(),
        }
    }

    /// Whether `id` names this job. The ids of config jobs ignore case.
    pub(super) fn has_id(&self, id: &str) -> bool {
        match self {
            Self::App(job) => job.id == id,
            Self::Config(job) => job.id.eq_ignore_ascii_case(id),
        }
    }
}

/// Whether the variable that holds a webhook's secret is set in this process.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum WebhookSecret {
    /// The job names no variable.
    NotNamed,
    /// This variable is named, but unset or empty.
    Missing(String),
    /// This variable is named and set.
    Set(String),
}

impl WebhookSecret {
    /// Looks up the variable that `job` names; `None` for a job without a
    /// webhook trigger.
    pub(super) fn of(job: &ConfigJob) -> Option<Self> {
        match job.trigger {
            JobTrigger::Schedule { .. } => return None,
            JobTrigger::Webhook => {}
        }
        let Some(name) = job.webhook_secret_env.clone().filter(|n| !n.is_empty()) else {
            return Some(Self::NotNamed);
        };
        // As the webhook route reads it: what is not text counts as missing.
        let set = std::env::var(&name).is_ok_and(|value| !value.is_empty());
        Some(if set {
            Self::Set(name)
        } else {
            Self::Missing(name)
        })
    }
}

/// A job of either source, as the engine's process sees it.
#[derive(Debug, Clone)]
pub struct ListedJob {
    /// The job as its source has it.
    pub definition: JobDefinition,
    /// The folder a scheduled run of it works in.
    pub directory: String,
    /// When its schedule is next due; `None` when this engine will not start it
    /// by itself: it has no valid schedule, or, for a config job, was due only
    /// once, repeats the id of an earlier job, has no timer yet, or has a stored
    /// schedule that is not the one of this config.
    ///
    /// A switched-off job has a time too, which can stay in the past. To show
    /// when the job runs next, use [`Self::upcoming`].
    pub next_due: Option<DateTime<Utc>>,
    /// When its newest run started, in any folder and by whatever start. A
    /// skipped one did not. Never set for a config job that repeats the id of an
    /// earlier one.
    pub last_run: Option<DateTime<Utc>>,
    /// Its schedule or webhook starts it: the job is on, and for a config job
    /// the `scheduled` block is too.
    pub switched_on: bool,
    /// A run of it holds back a start by hand: of a config job one in
    /// [`Self::directory`], of an app job one in any folder, suspended or not.
    /// Never true for a config job that repeats the id of an earlier one.
    pub running: bool,
    /// The run that holds it back waits for a person.
    /// [`Self::running`] is true as well.
    pub waiting: bool,
    /// It waits for the answers to a form and for no approval. [`Self::waiting`] is
    /// true as well.
    pub waits_for_answer: bool,
    /// An earlier job of the config has the same id. Whatever names this one
    /// then means that one.
    pub repeated: bool,
    /// Label of the execution backend its next run works in. For an app job it
    /// can be as old as [`EngineTiming::folder_backend`](super::EngineTiming),
    /// 30 seconds.
    pub backend: String,
    /// `None` for a job without a webhook trigger.
    pub webhook_secret: Option<WebhookSecret>,
}

/// What starts a job.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum JobStart<'a> {
    /// A request to this path of the server.
    Webhook(String),
    /// Its schedule, whose start is the one the engine keeps to.
    Schedule(Schedule),
    /// The text of a schedule that is shown as typed: one that cannot be read,
    /// and one of the config that starts at a clock time, such as `5pm`.
    AsTyped(&'a str),
}

impl ListedJob {
    /// Where the job is defined.
    #[must_use]
    pub fn source(&self) -> JobSource {
        self.definition.source()
    }

    /// The id, unique within its source.
    #[must_use]
    pub fn id(&self) -> &str {
        self.definition.id()
    }

    /// `app:<id>` or `config:<id>`: names this job whatever else exists.
    #[must_use]
    pub fn key(&self) -> String {
        format!("{}:{}", self.source(), self.id())
    }

    /// When the job runs next; `None` for a switched-off job, which does not.
    #[must_use]
    pub fn upcoming(&self) -> Option<DateTime<Utc>> {
        self.next_due.filter(|_| self.switched_on)
    }

    /// `on`, `paused` (app) or `Off in config` (config).
    #[must_use]
    pub fn state(&self) -> &'static str {
        match (self.switched_on, &self.definition) {
            (true, _) => "on",
            (false, JobDefinition::App(_)) => "paused",
            (false, JobDefinition::Config(_)) => "Off in config",
        }
    }

    /// What starts the job: its schedule in words, with times written at
    /// `zone`, or the path of its webhook. What [`Self::start`] gives as typed
    /// is shown so.
    #[must_use]
    pub fn starts_on(&self, zone: FixedOffset) -> String {
        match self.start() {
            JobStart::Webhook(path) => format!("Runs on webhook {path}"),
            JobStart::Schedule(schedule) => schedule.human_readable_at(zone),
            JobStart::AsTyped(text) => text.to_string(),
        }
    }

    /// What starts the job, for a view with words of its own.
    #[must_use]
    pub fn start(&self) -> JobStart<'_> {
        match &self.definition {
            JobDefinition::App(job) => job
                .parsed_schedule()
                .map_or(JobStart::AsTyped(&job.schedule), JobStart::Schedule),
            JobDefinition::Config(job) => match &job.trigger {
                JobTrigger::Webhook => JobStart::Webhook(format!("/scheduled/{}/webhook", job.id)),
                JobTrigger::Schedule { schedule } => Self::config_schedule(schedule),
            },
        }
    }

    /// The schedule `text` of a config job. A clock time such as `5pm` meant a
    /// certain day when the timer was made. Read again now it would be another,
    /// and the stored time is that of the next run, which each run moves on. So
    /// such a schedule is shown as typed.
    fn config_schedule(text: &str) -> JobStart<'_> {
        let Ok(parsed) = parse_schedule(text, Utc::now()) else {
            return JobStart::AsTyped(text);
        };
        // Only a full date contains a hyphen.
        if parsed.schedule.start_at.is_some() && !text.contains('-') {
            return JobStart::AsTyped(text);
        }
        JobStart::Schedule(parsed.schedule)
    }

    /// The backend when it is not `local`.
    #[must_use]
    pub fn shown_backend(&self) -> Option<&str> {
        let local = ExecutionBackendKind::Local.as_str();
        Some(self.backend.as_str()).filter(|backend| *backend != local)
    }

    /// The kinds of its notification targets, such as `slack`; empty for an app
    /// job, which has none.
    #[must_use]
    pub fn notifications(&self) -> Vec<&str> {
        match &self.definition {
            JobDefinition::App(_) => Vec::new(),
            JobDefinition::Config(job) => job.dispatch.iter().map(|t| t.kind.as_str()).collect(),
        }
    }

    /// What keeps the job from running or from being reached over HTTP, one
    /// sentence each.
    #[must_use]
    pub fn warnings(&self) -> Vec<String> {
        let mut warnings = Vec::new();
        match &self.webhook_secret {
            Some(WebhookSecret::NotNamed) => warnings.push(
                "no webhook secret: every request is refused until `webhook_secret_env` names a \
                 variable"
                    .to_string(),
            ),
            Some(WebhookSecret::Missing(name)) => {
                warnings.push(format!("the webhook secret `{name}` is not set here"));
            }
            Some(WebhookSecret::Set(_)) | None => {}
        }
        if self.repeated {
            let warning = "an earlier job has the same id: only that one runs";
            warnings.push(warning.to_string());
        }
        if let JobDefinition::Config(job) = &self.definition
            && let Some(conflict) = job.conflict()
        {
            warnings.push(format!("it never runs: it {conflict}"));
        }
        if self.source() == JobSource::Config && self.id() == RUNS_SEGMENT {
            warnings.push(format!(
                "the id `{RUNS_SEGMENT}` cannot be reached over HTTP: choose another"
            ));
        }
        warnings
    }
}

/// Why a name does not lead to one job.
#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
pub enum NameError {
    /// No job has this name.
    #[error("no scheduled job `{0}`")]
    Unknown(String),
    /// An app job and a config job have this id.
    #[error("two jobs are named `{0}`: use `app:{0}` or `config:{0}`")]
    Shared(String),
}

/// The job of `jobs` that `name` means: an id, or `app:<id>` or `config:<id>`.
///
/// Config ids ignore case, app ids do not. Of several config jobs with one id
/// the first is meant, which is the one the engine runs.
///
/// # Errors
///
/// Returns [`NameError::Unknown`] when there is none, and
/// [`NameError::Shared`] when `name` is the id of an app job and a config job.
pub fn find_job<'a>(jobs: &'a [ListedJob], name: &str) -> Result<&'a ListedJob, NameError> {
    find_named(jobs, |job| &job.definition, name)
}

/// [`find_job`] over anything that has a definition.
pub(super) fn find_named<'a, T>(
    jobs: &'a [T],
    definition: impl Fn(&T) -> &JobDefinition,
    name: &str,
) -> Result<&'a T, NameError> {
    let named = |source: JobSource, id: &str| {
        jobs.iter().find(|job| {
            let definition = definition(job);
            definition.source() == source && definition.has_id(id)
        })
    };
    if let Some((source, id)) = split_name(name)
        && let Some(job) = named(source, id)
    {
        return Ok(job);
    }
    // Also after a prefix: the id of a config job may contain a colon.
    match (named(JobSource::App, name), named(JobSource::Config, name)) {
        (Some(job), None) | (None, Some(job)) => Ok(job),
        (Some(_), Some(_)) => Err(NameError::Shared(name.to_string())),
        (None, None) => Err(NameError::Unknown(name.to_string())),
    }
}

/// The source that the prefix of `name` picks, and the id after it.
pub(super) fn split_name(name: &str) -> Option<(JobSource, &str)> {
    let (prefix, id) = name.split_once(':')?;
    [JobSource::App, JobSource::Config]
        .into_iter()
        .find(|source| source.as_str() == prefix)
        .map(|source| (source, id))
}

/// How `run` stands: `success`, `error`, `cancelled`, `skipped`, `suspended`,
/// `running`, `waiting for approval`, `waiting for an answer` or `interrupted`.
///
/// Where a reader has filled in how its workflow run stands, that counts: it can
/// have ended since, or have been resumed after the run was closed.
#[must_use]
pub fn run_state(run: &ScheduledRun) -> &'static str {
    match (run.standing, run.outcome) {
        (Some(RunStanding::Waiting), _) => WAITING,
        (Some(RunStanding::WaitingForAnswer), _) => WAITING_FOR_ANSWER,
        (Some(RunStanding::Running), _) => "running",
        (Some(RunStanding::Ended(outcome)), _) => outcome.as_str(),
        (Some(RunStanding::Interrupted) | None, Some(outcome)) => outcome.as_str(),
        (Some(RunStanding::Interrupted), None) => "interrupted",
        (None, None) if run.suspended => "suspended",
        (None, None) => "running",
    }
}

//! What a scheduled job runs, and where its definition comes from.
//!
//! Depends on `codemason-config` for the definitions and on the schedule
//! grammar of `codemason-types`.

use std::path::{Path, PathBuf};

use chrono::{DateTime, Utc};
use codemason_config::{AutomationConfig, AutomationDefinition, DispatchTarget};
use codemason_types::JobSource;
use codemason_types::cron::{CronSchedule, parse_schedule};

/// Where an engine reads the jobs of the user config from.
#[derive(Debug, Clone)]
pub enum ConfigSource {
    /// The config files as they are now, so an edit applies to the next start.
    Live,
    /// The config the process was started with.
    Fixed(AutomationConfig),
}

/// One job, ready to run.
#[derive(Debug, Clone)]
pub struct Job {
    /// Where the job is defined.
    pub source: JobSource,
    /// The id, unique within its source.
    pub id: String,
    /// The agent to run; `None` for the default agent of the folder's config.
    pub agent: Option<String>,
    /// The prompt template, which may contain `{{payload}}`.
    pub prompt: String,
    /// The folder the job runs in: canonical, or as given when it does not
    /// exist or is not an absolute path.
    pub directory: PathBuf,
    /// Label of the execution backend its runs are confined to.
    pub backend: String,
    /// Who is told when a run has ended.
    pub notify: Vec<DispatchTarget>,
}

impl Job {
    /// Builds the job `def` declares. It runs in the folder of the definition,
    /// where a leading `~/` means the home folder, or else in `folder`.
    #[must_use]
    pub fn from_config(def: &AutomationDefinition, folder: &Path) -> Self {
        let directory = def
            .directory
            .as_deref()
            .map_or_else(|| folder.to_path_buf(), expand_home);
        Self {
            source: JobSource::Config,
            id: def.id.clone(),
            agent: def.agent.clone(),
            prompt: def.prompt.clone(),
            directory: canonical(directory),
            backend: def.backend_label().to_string(),
            notify: def.dispatch.clone(),
        }
    }
}

/// The folder the timer of `job` is stored under. A one-shot has a single timer,
/// stored under no folder, so that it runs once whoever starts it.
pub(super) fn timer_folder(schedule: &CronSchedule, job: &Job) -> String {
    if schedule.is_one_shot() {
        String::new()
    } else {
        job.directory.display().to_string()
    }
}

/// `path` with a leading `~/` replaced by the home folder.
fn expand_home(path: &Path) -> PathBuf {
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
fn canonical(path: PathBuf) -> PathBuf {
    if path.is_absolute() {
        dunce::canonicalize(&path).unwrap_or(path)
    } else {
        path
    }
}

/// Render a job prompt with the trigger payload substituted (FR-013).
///
/// `{{payload}}` is replaced with `payload`; other text is passed through. An
/// empty payload leaves the template unchanged apart from removing the
/// placeholder.
#[must_use]
pub fn render_prompt(template: &str, payload: &str) -> String {
    template.replace("{{payload}}", payload)
}

/// Compute the next-due time for a schedule expression (FR-014).
///
/// Returns `None` for an unparseable expression. Used by the run-list surfaces
/// (`/automation`, `codemason automation list`) to show a concrete `next_due`.
#[must_use]
pub fn compute_next_due(expr: &str, now: DateTime<Utc>) -> Option<DateTime<Utc>> {
    parse_schedule(expr, now).ok().map(|parsed| parsed.next_due)
}

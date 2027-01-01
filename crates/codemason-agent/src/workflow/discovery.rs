//! Finds workflow files on disk and loads them.
//!
//! A workflow lives in `.codemason/workflows/<name>.json` of the nearest
//! ancestor of the working folder that has that folder, or in the user config
//! folder's `workflows/`. The project file wins for a name found in both, even
//! when it is broken: loading reports its error rather than quietly using the
//! user's copy.

use std::collections::BTreeMap;
use std::path::{Path, PathBuf};
use std::sync::Arc;

use codemason_config::Config;
use codemason_workflow::{
    InputError, Issue, ParseError, Severity, Workflow, is_valid_id, validate,
};

use super::team_step::load_blueprints;
use crate::team::blueprint::Blueprint;

/// Where a workflow file was found.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Scope {
    /// `.codemason/workflows/` of the project.
    Project,
    /// The user config folder's `workflows/`.
    User,
}

/// A workflow file found by [`list_workflows`].
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct WorkflowInfo {
    /// File stem, which a valid workflow also uses as its `name`.
    pub name: String,
    /// The file's `description`, empty when it has none.
    pub description: String,
    /// Where the file was found.
    pub scope: Scope,
    /// Full path of the file.
    pub path: PathBuf,
}

/// A workflow that parsed and passed every check.
#[derive(Debug, Clone)]
pub struct LoadedWorkflow {
    /// The checked workflow.
    pub workflow: Arc<Workflow>,
    /// The file's text exactly as read, kept so a run records what it ran.
    pub source: String,
    /// Warnings from validation; errors would have failed the load.
    pub warnings: Vec<Issue>,
    /// The blueprints of its Team steps, by name. A run goes by these, whatever
    /// their files hold by then.
    pub blueprints: BTreeMap<String, Blueprint>,
}

/// Why a workflow could not be found, loaded or run.
#[derive(Debug, thiserror::Error)]
pub enum WorkflowError {
    /// No file of that name in the project or the user folder.
    #[error("no workflow named `{0}` was found")]
    NotFound(String),
    /// The name is not a plain workflow name, so no path was built from it.
    #[error("`{0}` is not a valid workflow name: use only lowercase letters, digits, `-` and `_`")]
    InvalidName(String),
    /// The file or folder could not be read.
    #[error("cannot read {}: {source}", path.display())]
    Io {
        /// The path that failed.
        path: PathBuf,
        /// The underlying error.
        source: std::io::Error,
    },
    /// The file is not a valid workflow document.
    #[error("{}: {source}", path.display())]
    Parse {
        /// The file that failed.
        path: PathBuf,
        /// What was wrong with it.
        source: ParseError,
    },
    /// The workflow parsed but has errors; every one is listed.
    #[error("the workflow has {} problem(s):\n{}", .0.len(), format_issues(.0))]
    Invalid(Vec<Issue>),
    /// The inputs given for a run do not fit the workflow.
    #[error("{0}")]
    Input(#[from] InputError),
    /// No run has this id.
    #[error("no workflow run `{0}` was found")]
    UnknownRun(String),
    /// The id given matches more than one run.
    #[error("`{0}` matches more than one run; give more of the id")]
    AmbiguousRun(String),
    /// The request cannot be done in the current state of the run or file.
    #[error("{0}")]
    Refused(String),
    /// An unexpected failure, such as storage.
    #[error("workflow failed: {0}")]
    Internal(#[from] anyhow::Error),
}

/// One line per issue, naming its step when it has one.
pub(crate) fn format_issues(issues: &[Issue]) -> String {
    issues
        .iter()
        .map(|i| match &i.step {
            Some(step) => format!("  - step `{step}`: {}", i.message),
            None => format!("  - {}", i.message),
        })
        .collect::<Vec<_>>()
        .join("\n")
}

/// The nearest ancestor's `.codemason/workflows` folder, if any.
pub(super) fn project_dir(working_dir: &Path) -> Option<PathBuf> {
    working_dir
        .ancestors()
        .map(|a| a.join(".codemason").join("workflows"))
        .find(|d| d.is_dir())
}

/// Search folders in priority order: project first, then the user folder.
fn search_dirs(working_dir: &Path) -> Vec<(Scope, PathBuf)> {
    let mut dirs = Vec::new();
    if let Some(d) = project_dir(working_dir) {
        dirs.push((Scope::Project, d));
    }
    if let Some(d) = codemason_config::user_dirs::global_workflows_dir()
        && d.is_dir()
    {
        dirs.push((Scope::User, d));
    }
    dirs
}

/// List the workflows visible from `working_dir`, sorted by name.
///
/// A name found in both places is listed once, as the project file. A file
/// that cannot be read or parsed does not hide the others; it is described in
/// the second value, one line each.
pub fn list_workflows(working_dir: &Path) -> (Vec<WorkflowInfo>, Vec<String>) {
    let mut found: Vec<WorkflowInfo> = Vec::new();
    let mut unreadable = Vec::new();
    // Names seen in a higher-priority folder, including ones that failed: a
    // broken project file still shadows the user's copy.
    let mut seen: std::collections::HashSet<String> = std::collections::HashSet::new();
    for (scope, dir) in search_dirs(working_dir) {
        let entries = match std::fs::read_dir(&dir) {
            Ok(e) => e,
            Err(e) => {
                unreadable.push(format!("{}: {e}", dir.display()));
                continue;
            }
        };
        let mut seen_here = Vec::new();
        for entry in entries {
            let path = match entry {
                Ok(e) => e.path(),
                Err(e) => {
                    unreadable.push(format!("{}: {e}", dir.display()));
                    continue;
                }
            };
            let Some(name) = json_stem(&path) else {
                continue;
            };
            if !is_valid_id(&name) {
                unreadable.push(format!(
                    "{}: `{name}` is not a valid workflow name (use lowercase letters, digits, `-` and `_`)",
                    path.display()
                ));
                continue;
            }
            if seen.contains(&name) {
                continue;
            }
            seen_here.push(name.clone());
            if !path.is_file() {
                unreadable.push(format!("{}: not a regular file", path.display()));
                continue;
            }
            match read_description(&path) {
                Ok(description) => found.push(WorkflowInfo {
                    name,
                    description,
                    scope,
                    path,
                }),
                Err(why) => unreadable.push(format!("{}: {why}", path.display())),
            }
        }
        seen.extend(seen_here);
    }
    found.sort_by(|a, b| a.name.cmp(&b.name));
    (found, unreadable)
}

/// The file stem of a `.json` file, `None` for anything else.
fn json_stem(path: &Path) -> Option<String> {
    if path.extension()?.to_str()? != "json" {
        return None;
    }
    Some(path.file_stem()?.to_str()?.to_owned())
}

/// Read just the description, so listing works on a file that fails full validation.
fn read_description(path: &Path) -> Result<String, String> {
    let text = std::fs::read_to_string(path).map_err(|e| e.to_string())?;
    let text = text.strip_prefix('\u{feff}').unwrap_or(&text);
    let value: serde_json::Value = serde_json::from_str(text).map_err(|e| e.to_string())?;
    Ok(value
        .get("description")
        .and_then(serde_json::Value::as_str)
        .unwrap_or_default()
        .to_owned())
}

/// Find the file of the workflow called `name`: the project's when it exists,
/// otherwise the user's. The name is checked before any path is built from it.
///
/// # Errors
///
/// [`WorkflowError::InvalidName`], [`WorkflowError::NotFound`], or
/// [`WorkflowError::Io`] when what has that name is not a regular file.
pub(super) fn find_workflow(
    name: &str,
    working_dir: &Path,
) -> Result<(Scope, PathBuf), WorkflowError> {
    if !is_valid_id(name) {
        return Err(WorkflowError::InvalidName(name.to_owned()));
    }
    let file = format!("{name}.json");
    for (scope, dir) in search_dirs(working_dir) {
        let candidate = dir.join(&file);
        if !candidate.exists() {
            continue;
        }
        // Something of this name in the higher-priority folder wins, even if
        // it is not a usable file.
        if !candidate.is_file() {
            return Err(WorkflowError::Io {
                path: candidate,
                source: std::io::Error::other("not a regular file"),
            });
        }
        return Ok((scope, candidate));
    }
    Err(WorkflowError::NotFound(name.to_owned()))
}

/// Load, parse and check the workflow called `name`.
///
/// The project file is used when it exists, otherwise the user's. The name is
/// checked before any path is built from it.
///
/// # Errors
///
/// [`WorkflowError::InvalidName`], [`WorkflowError::NotFound`],
/// [`WorkflowError::Io`], [`WorkflowError::Parse`], or
/// [`WorkflowError::Invalid`] when [`check`] finds errors.
pub fn load_workflow(
    name: &str,
    working_dir: &Path,
    config: &Config,
) -> Result<LoadedWorkflow, WorkflowError> {
    let (_, path) = find_workflow(name, working_dir)?;
    let source = std::fs::read_to_string(&path).map_err(|source| WorkflowError::Io {
        path: path.clone(),
        source,
    })?;
    parse_and_check(name, &path, source, working_dir, config)
}

/// Parse and check `source`, the text of the file `path` of the workflow `name`.
pub(super) fn parse_and_check(
    name: &str,
    path: &Path,
    source: String,
    working_dir: &Path,
    config: &Config,
) -> Result<LoadedWorkflow, WorkflowError> {
    let workflow = Workflow::parse(&source).map_err(|source| WorkflowError::Parse {
        path: path.to_path_buf(),
        source,
    })?;
    let is_agent = |agent: &str| crate::agent::agent_exists(agent, config, working_dir);
    let is_error = |issue: &Issue| issue.severity == Severity::Error;
    let mut issues = check(&workflow, name, is_agent);
    let has_error = |step: &str| {
        let mut errors = issues.iter().filter(|issue| is_error(issue));
        errors.any(|issue| issue.step.as_deref() == Some(step))
    };
    let (blueprints, more) = load_blueprints(&workflow, has_error, working_dir, is_agent);
    issues.extend(more);
    let (errors, warnings): (Vec<Issue>, Vec<Issue>) = issues.into_iter().partition(is_error);
    if !errors.is_empty() {
        return Err(WorkflowError::Invalid(errors));
    }
    Ok(LoadedWorkflow {
        workflow: Arc::new(workflow),
        source,
        warnings,
        blueprints,
    })
}

/// The checks of [`load_workflow`] on a parsed workflow, without I/O.
///
/// # Arguments
///
/// * `workflow` - the workflow to check.
/// * `file_name` - the name of its file without `.json`.
/// * `is_agent` - whether an agent of this name exists.
///
/// # Returns
///
/// What [`validate()`] finds, then an error when the workflow is not named like
/// its file, and one for each role whose agent does not exist.
pub fn check(workflow: &Workflow, file_name: &str, is_agent: impl Fn(&str) -> bool) -> Vec<Issue> {
    let mut issues = validate(workflow);
    if workflow.name != file_name {
        issues.push(Issue {
            step: None,
            severity: Severity::Error,
            message: format!(
                "file name `{file_name}.json` does not match the workflow name `{}`",
                workflow.name
            ),
        });
    }
    if !codemason_config::desk::is_on() {
        let desktop = workflow.steps.iter();
        let desktop =
            desktop.filter(|(_, step)| matches!(step, codemason_workflow::Step::Desktop { .. }));
        issues.extend(desktop.map(|(id, _)| Issue {
            step: Some(id.clone()),
            severity: Severity::Error,
            message: super::desktop_run::DESK_OFF.to_string(),
        }));
    }
    for (role, def) in &workflow.roles {
        if !is_agent(&def.agent) {
            issues.push(Issue {
                step: None,
                severity: Severity::Error,
                message: format!("role `{role}` uses unknown agent `{}`", def.agent),
            });
        }
    }
    issues
}

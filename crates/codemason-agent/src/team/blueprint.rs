//! Team blueprints: where they are and what they hold.
//!
//! A blueprint is a folder with `spawn-prompts.json` (the teammates),
//! `task-seed.json` (the tasks) and `README.md`, each of them optional. It is
//! content of a project or a plugin, so nothing in it is trusted.
//!
//! `team_create` reads the files forgivingly and leaves out what it cannot use.
//! [`read`] is strict: a workflow shows a person what will run, so an entry that
//! would do nothing, or something else, is an error.
//!
//! Depends on `codemason-config` for the folders of the user.

use std::collections::HashSet;
use std::io;
use std::path::{Component, Path, PathBuf};

use serde::{Deserialize, Serialize};
use serde_json::{Map, Value};

use super::config::TeamSettings;

/// The file with the teammates.
pub(crate) const SPAWNS_FILE: &str = "spawn-prompts.json";
/// The file with the tasks.
pub(crate) const TASKS_FILE: &str = "task-seed.json";
/// The file that describes the blueprint.
pub(crate) const README_FILE: &str = "README.md";

/// The tool of an entry that starts a teammate.
const SPAWN_TOOL: &str = "team_spawn";
/// The tool of an entry that adds a task.
const TASK_TOOL: &str = "team_task_create";

/// Most bytes of the three files together. A run stores them.
const MAX_BYTES: u64 = 1024 * 1024;

/// Where a blueprint was found.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct BlueprintPlace {
    /// Its name, which is that of its folder.
    pub name: String,
    /// Its folder.
    pub path: PathBuf,
    /// `project`, `config` (the user's config folder) or `global` (`~/.codemason`).
    pub scope: &'static str,
}

/// What a blueprint holds, read at one moment.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Blueprint {
    /// Its name.
    pub name: String,
    /// The folder it was read from, as text for a person.
    pub found_in: String,
    /// Its description.
    #[serde(default)]
    pub readme: Option<String>,
    /// The entries of `task-seed.json`.
    pub tasks: Vec<Value>,
    /// The entries of `spawn-prompts.json`.
    pub spawns: Vec<Value>,
}

/// A teammate that a blueprint starts.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ListedTeammate {
    /// Its name in the team.
    pub name: String,
    /// The agent it runs as.
    pub agent: String,
    /// Its own model, as `provider/model`.
    pub model: Option<String>,
    /// What it is told, without the context of the work.
    pub prompt: String,
}

/// Why a blueprint cannot be used.
#[derive(Debug, thiserror::Error)]
pub enum BlueprintError {
    /// A file could not be read.
    #[error("cannot read {}: {source}", path.display())]
    Io {
        /// The file.
        path: PathBuf,
        /// The underlying error.
        source: io::Error,
    },
    /// A file does not hold what it should.
    #[error("{}: {message}", path.display())]
    Invalid {
        /// The file, or the folder when it is about all of them.
        path: PathBuf,
        /// What is wrong.
        message: String,
    },
}

impl Blueprint {
    /// The teammates it starts, in its order.
    #[must_use]
    pub fn teammates(&self) -> Vec<ListedTeammate> {
        let entries = self.spawns.iter().enumerate();
        let spawns = entries.filter_map(|(i, entry)| {
            let entry = entry.as_object()?;
            (tool_of(entry)? == SPAWN_TOOL).then(|| {
                let args = spawn_args(entry, i, "", None);
                let text = |key: &str| {
                    let value = args.get(key).and_then(Value::as_str).map(str::trim);
                    value.filter(|text| !text.is_empty()).map(str::to_string)
                };
                ListedTeammate {
                    name: text("teammate_name").unwrap_or_default(),
                    agent: text("agent_type").unwrap_or_else(|| "general".to_string()),
                    model: text("model"),
                    prompt: text("prompt").unwrap_or_default(),
                }
            })
        });
        spawns.collect()
    }

    /// The tools it calls beside those for its teammates and tasks, sorted.
    #[must_use]
    pub fn other_tools(&self) -> Vec<String> {
        let entries = self.tasks.iter().chain(&self.spawns);
        let mut tools: Vec<String> = entries
            .filter_map(|entry| tool_of(entry.as_object()?))
            .filter(|tool| !is_team_tool(tool))
            .map(str::to_string)
            .collect();
        tools.sort();
        tools.dedup();
        tools
    }
}

/// Whether `tool` starts a teammate or adds a task, which is what a blueprint is for.
pub(crate) fn is_team_tool(tool: &str) -> bool {
    tool == SPAWN_TOOL || tool == TASK_TOOL
}

/// The tool that an entry of either file names.
pub(crate) fn tool_of(entry: &Map<String, Value>) -> Option<&str> {
    let named = |key: &str| entry.get(key).and_then(Value::as_str);
    named("tool").or_else(|| named("tool_name"))
}

/// Every blueprint that `working_dir` can use, by name.
///
/// A folder above `working_dir` counts as one of the project. Of several with one
/// name the nearest is listed: the project from the inside out, then the user's
/// config folder, then `~/.codemason`.
#[must_use]
pub fn list(working_dir: &Path) -> Vec<BlueprintPlace> {
    let mut seen = HashSet::new();
    let mut found = Vec::new();
    for (root, scope) in roots(working_dir) {
        // Most of these folders do not exist.
        let Ok(entries) = std::fs::read_dir(&root) else {
            continue;
        };
        for path in entries.flatten().map(|entry| entry.path()) {
            let Some(name) = path.file_name().map(|name| name.to_string_lossy()) else {
                continue;
            };
            let name = name.into_owned();
            if path.is_dir() && seen.insert(name.clone()) {
                found.push(BlueprintPlace { name, path, scope });
            }
        }
    }
    found.sort_by(|a, b| a.name.cmp(&b.name));
    found
}

/// The blueprint `name` that `working_dir` uses, by the order of [`list`].
///
/// `None` as well when `name` is a path and not a name.
#[must_use]
pub fn find(working_dir: &Path, name: &str) -> Option<BlueprintPlace> {
    let mut parts = Path::new(name).components();
    let is_name = matches!(parts.next(), Some(Component::Normal(part)) if part == name);
    if !is_name || parts.next().is_some() {
        return None;
    }
    roots(working_dir).into_iter().find_map(|(root, scope)| {
        let path = root.join(name);
        path.is_dir().then(|| BlueprintPlace {
            name: name.to_string(),
            path,
            scope,
        })
    })
}

/// Where a blueprint can be put for `working_dir`, nearest first. The folders above
/// `working_dir` are left out: there are many, and few of them are meant.
#[must_use]
pub fn searched(working_dir: &Path) -> Vec<PathBuf> {
    let project = project_root(working_dir);
    let user = user_roots().into_iter().map(|(root, _)| root);
    std::iter::once(project).chain(user).collect()
}

/// Read the blueprint at `place`, or say what is wrong with it.
///
/// # Errors
///
/// [`BlueprintError`] when a file cannot be read, is not a list of entries that
/// each do something, or when a team could not have its teammates.
pub fn read(place: &BlueprintPlace) -> Result<Blueprint, BlueprintError> {
    let invalid = |file: &str, message: String| BlueprintError::Invalid {
        path: place.path.join(file),
        message,
    };
    let mut left = MAX_BYTES;
    let mut text = |file: &str| -> Result<Option<String>, BlueprintError> {
        let path = place.path.join(file);
        let io = |source| BlueprintError::Io {
            path: path.clone(),
            source,
        };
        let size = match std::fs::metadata(&path) {
            Ok(meta) => meta.len(),
            Err(e) if e.kind() == io::ErrorKind::NotFound => return Ok(None),
            Err(e) => return Err(io(e)),
        };
        left = left.checked_sub(size).ok_or_else(|| {
            invalid(
                file,
                "the files of the blueprint are larger than 1 MiB".into(),
            )
        })?;
        std::fs::read_to_string(&path).map(Some).map_err(io)
    };
    let readme = text(README_FILE)?;
    let mut entries = |file: &str| -> Result<Vec<Value>, BlueprintError> {
        let Some(text) = text(file)? else {
            return Ok(Vec::new());
        };
        let entries: Vec<Map<String, Value>> = serde_json::from_str(&text)
            .map_err(|e| invalid(file, format!("not a list of entries: {e}")))?;
        for (number, entry) in (1..).zip(&entries) {
            let tool = tool_of(entry);
            let problem = if file == SPAWNS_FILE {
                tool.is_none().then_some("names no tool")
            } else if entry.get("tool").and_then(Value::as_str) == Some(SPAWN_TOOL) {
                Some("starts a teammate, which belongs in spawn-prompts.json")
            } else if entry.get("tool").and_then(Value::as_str).is_none()
                && entry.get("title").and_then(Value::as_str).is_none()
            {
                Some("has neither a title nor a tool")
            } else {
                None
            };
            if let Some(problem) = problem {
                return Err(invalid(file, format!("entry {number} {problem}")));
            }
        }
        Ok(entries.into_iter().map(Value::Object).collect())
    };
    let blueprint = Blueprint {
        name: place.name.clone(),
        found_in: place.path.display().to_string(),
        readme,
        tasks: entries(TASKS_FILE)?,
        spawns: entries(SPAWNS_FILE)?,
    };
    let teammates = blueprint.teammates();
    let most = TeamSettings::default().max_teammates;
    if teammates.len() > most {
        let count = teammates.len();
        let message = format!("{count} teammates, a team can have {most}");
        return Err(invalid(SPAWNS_FILE, message));
    }
    let mut names = HashSet::new();
    if let Some(twice) = teammates.iter().find(|it| !names.insert(&it.name)) {
        let message = format!("two teammates are named `{}`", twice.name);
        return Err(invalid(SPAWNS_FILE, message));
    }
    Ok(blueprint)
}

/// The folders of blueprints of `working_dir`, of the folders above it and of the
/// user, nearest first.
fn roots(working_dir: &Path) -> Vec<(PathBuf, &'static str)> {
    let project = working_dir
        .ancestors()
        .map(|dir| (project_root(dir), "project"));
    project.chain(user_roots()).collect()
}

fn project_root(dir: &Path) -> PathBuf {
    dir.join(".codemason").join("blueprints").join("teams")
}

fn user_roots() -> Vec<(PathBuf, &'static str)> {
    let config = codemason_config::user_dirs::global_blueprints_dir();
    let legacy = codemason_config::user_dirs::legacy_home_dir().map(|dir| dir.join("blueprints"));
    let roots = [(config, "config"), (legacy, "global")];
    roots
        .into_iter()
        .filter_map(|(root, scope)| Some((root?.join("teams"), scope)))
        .collect()
}

/// Build the spawn-tool arguments for spawn-prompts entry `i`: the entry's
/// `args` object plus any flattened keys, `profile` as an `agent_type` alias,
/// a default `team_name` and `teammate_name`, and the work context prepended
/// to the prompt.
pub(crate) fn spawn_args(
    obj: &Map<String, Value>,
    i: usize,
    name: &str,
    work_context: Option<&str>,
) -> Value {
    // Extract args if present, else build from flattened fields
    let mut args = obj.get("args").cloned().unwrap_or(serde_json::json!({}));
    if !args.is_object() {
        args = serde_json::json!({});
    }

    // If spawn-prompts.json uses flattened keys, copy them into args
    // common flattened keys: team_name, teammate_name, prompt, agent_type, model, memory
    for key in &[
        "team_name",
        "teammate_name",
        "prompt",
        "agent_type",
        "model",
        "memory",
    ] {
        if args.get(*key).is_none()
            && let Some(v) = obj.get(*key)
        {
            args.as_object_mut()
                .map(|m| m.insert((*key).to_string(), v.clone()));
        }
    }

    // Allow "profile" as an alias for "agent_type" so
    // blueprints can reference declarative agent profiles.
    if args.get("agent_type").is_none()
        && let Some(v) = obj.get("profile")
    {
        args.as_object_mut()
            .map(|m| m.insert("agent_type".to_string(), v.clone()));
    }

    // Ensure team_name is present
    if args.get("team_name").is_none() {
        args.as_object_mut()
            .map(|m| m.insert("team_name".to_string(), Value::String(name.to_string())));
    }
    // Ensure teammate_name is present, otherwise auto-generate
    if args.get("teammate_name").is_none() {
        let teammate_name = format!("auto-{}", i + 1);
        args.as_object_mut()
            .map(|m| m.insert("teammate_name".to_string(), Value::String(teammate_name)));
    }

    // Prepend work context to the spawn prompt so
    // teammates know which code to target.
    if let Some(ctx_text) = work_context {
        let original_prompt = args
            .get("prompt")
            .and_then(|v| v.as_str())
            .unwrap_or("")
            .to_string();
        let combined = format!("## Work Context\n{ctx_text}\n\n## Your Role\n{original_prompt}");
        args.as_object_mut()
            .map(|m| m.insert("prompt".to_string(), Value::String(combined)));
    }
    args
}
